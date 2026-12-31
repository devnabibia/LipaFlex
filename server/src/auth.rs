//! Shop registration, sign-in, account recovery and administration.

use std::time::Duration;

use axum::{
    body::Bytes,
    extract::{ConnectInfo, Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{AppendHeaders, IntoResponse},
    Json,
};
use serde::Deserialize;
use serde_json::json;
use std::net::SocketAddr;

use crate::{email, http::*, security::*};

const SESSION_SECONDS: i64 = 12 * 60 * 60;
const MAX_SIGNUPS: u32 = 5; // per address per hour
const MAX_EMAILS: u32 = 5; // verification and reset requests per address per hour

#[derive(Default, Deserialize)]
#[serde(default)]
struct Input {
    name: String,
    email: String,
    password: String,
    token: String,
    current_password: String,
    new_password: String,
}

fn input(body: &Bytes, message: &str) -> Result<Input, Error> {
    let mut v: Input = parse(body, message)?;
    v.email = v.email.trim().to_lowercase();
    v.name = v.name.trim().to_owned();
    Ok(v)
}

fn bad(message: &str) -> Error {
    fail(StatusCode::BAD_REQUEST, message)
}

/// Stops the public email endpoints being used to flood someone's inbox.
fn limit_emails(app: &App, headers: &HeaderMap, peer: SocketAddr) -> Result<(), Error> {
    let ip = client_ip(headers, Some(peer));
    if app.emails.count(&ip, Duration::from_secs(3600), 1) > MAX_EMAILS {
        return Err(fail(StatusCode::TOO_MANY_REQUESTS, "too many email requests, try again later"));
    }
    Ok(())
}

/// Returns the API key once; only its hash is stored.
pub async fn create_merchant(_: Admin, State(app): State<AppState>, body: Bytes) -> Reply {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct New {
        name: String,
    }
    let name = parse::<New>(&body, "name required")?.name;
    if name.is_empty() {
        return Err(bad("name required"));
    }
    let key = random_hex(24);
    sqlx::query("INSERT INTO merchants (name, key_hash) VALUES ($1, $2)")
        .bind(&name)
        .bind(hash(&key))
        .execute(&app.db)
        .await?;
    reply(StatusCode::CREATED, json!({ "name": name, "api_key": key }))
}

/// Creates a shop that stays pending until an admin approves it.
pub async fn register(
    _: SameOrigin,
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Reply {
    let ip = client_ip(&headers, Some(peer));
    if app.signups.count(&ip, Duration::from_secs(3600), 1) > MAX_SIGNUPS {
        return Err(fail(StatusCode::TOO_MANY_REQUESTS, "too many sign-ups, try again later"));
    }
    let message = "shop name, valid email and a password of 10 to 128 characters are required";
    let v = input(&body, message)?;
    if v.name.is_empty() || v.name.len() > 100 || !valid_email(&v.email) || !valid_password(&v.password) {
        return Err(bad(message));
    }
    // Fail before creating an account when email delivery is not configured.
    if email::Config::from_env().is_none() {
        return Err(fail(StatusCode::SERVICE_UNAVAILABLE, "merchant email is temporarily unavailable; try again later"));
    }
    // The API key stays unknown until the merchant generates one.
    let done = sqlx::query(
        "INSERT INTO merchants (name, key_hash, email, password_hash, status, email_verified)
         VALUES ($1,$2,$3,$4,'pending',false) ON CONFLICT DO NOTHING",
    )
    .bind(&v.name)
    .bind(hash(&random_hex(24)))
    .bind(&v.email)
    .bind(hash_password(v.password).await)
    .execute(&app.db)
    .await?;
    if done.rows_affected() != 1 {
        return Err(fail(StatusCode::CONFLICT, "that email is already registered"));
    }
    if let Err(e) = email::send_token(&app, &v.email, email::Purpose::Verify).await {
        eprintln!("email: {e}");
        return Err(fail(
            StatusCode::SERVICE_UNAVAILABLE,
            "account created, but verification email could not be sent; contact support",
        ));
    }
    reply(StatusCode::CREATED, json!({ "status": "verification_sent" }))
}

fn session_cookie(headers: &HeaderMap, value: &str, max_age: i64) -> String {
    let secure = if header_str(headers, "x-forwarded-proto") == "https" { "; Secure" } else { "" };
    format!("{SESSION_COOKIE}={value}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Strict{secure}")
}

/// Stores a new session and returns its Set-Cookie value.
async fn start_session(app: &App, headers: &HeaderMap, merchant: i64) -> Result<String, Error> {
    let token = random_hex(32);
    sqlx::query(
        "INSERT INTO merchant_sessions (token_hash, merchant_id, expires_at)
         VALUES ($1, $2, now() + make_interval(secs => $3))",
    )
    .bind(hash(&token))
    .bind(merchant)
    .bind(SESSION_SECONDS as f64)
    .execute(&app.db)
    .await?;
    Ok(session_cookie(headers, &token, SESSION_SECONDS))
}

fn with_cookie(cookie: String, status: &str) -> Reply {
    Ok((AppendHeaders([(header::SET_COOKIE, cookie)]), Json(json!({ "status": status }))).into_response())
}

// Keeps the response time the same when an email is unknown.
static DUMMY_HASH: tokio::sync::OnceCell<String> = tokio::sync::OnceCell::const_new();

pub async fn login(_: SameOrigin, State(app): State<AppState>, headers: HeaderMap, body: Bytes) -> Reply {
    let v = input(&body, "email and password required")?;
    if v.password.len() > 128 {
        return Err(bad("email and password required"));
    }
    let found: Option<(i64, Option<String>, String, bool)> =
        sqlx::query_as("SELECT id, password_hash, status, email_verified FROM merchants WHERE email = $1")
            .bind(&v.email)
            .fetch_optional(&app.db)
            .await?;
    let stored = match &found {
        Some((_, Some(stored), _, _)) => stored.clone(),
        _ => DUMMY_HASH.get_or_init(|| hash_password(random_hex(16))).await.clone(),
    };
    let matches = check_password(stored, v.password).await;
    let Some((id, _, status, verified)) = found.filter(|_| matches) else {
        return Err(fail(StatusCode::UNAUTHORIZED, "wrong email or password"));
    };
    if !verified {
        return Err(fail(StatusCode::FORBIDDEN, "verify your email before signing in"));
    }
    if status != "active" {
        return Err(fail(StatusCode::FORBIDDEN, format!("this account is {status}")));
    }
    with_cookie(start_session(&app, &headers, id).await?, "signed_in")
}

pub async fn logout(_: SameOrigin, State(app): State<AppState>, headers: HeaderMap) -> Reply {
    if let Some(token) = cookie(&headers, SESSION_COOKIE) {
        sqlx::query("DELETE FROM merchant_sessions WHERE token_hash = $1")
            .bind(hash(token))
            .execute(&app.db)
            .await?;
    }
    with_cookie(session_cookie(&headers, "", 0), "signed_out")
}

pub async fn me(Merchant(id): Merchant, State(app): State<AppState>) -> Reply {
    let (name, email): (String, String) =
        sqlx::query_as("SELECT name, coalesce(email,'') FROM merchants WHERE id = $1")
            .bind(id)
            .fetch_one(&app.db)
            .await?;
    ok(json!({ "name": name, "email": email }))
}

/// Gives a merchant that only has an API key an email sign-in.
pub async fn add_credentials(Merchant(id): Merchant, State(app): State<AppState>, body: Bytes) -> Reply {
    let message = "valid email and a password of 10 to 128 characters are required";
    let v = input(&body, message)?;
    if !valid_email(&v.email) || !valid_password(&v.password) {
        return Err(bad(message));
    }
    let done = sqlx::query("UPDATE merchants SET email = $2, password_hash = $3 WHERE id = $1 AND email IS NULL")
        .bind(id)
        .bind(&v.email)
        .bind(hash_password(v.password).await)
        .execute(&app.db)
        .await
        .map_err(|_| fail(StatusCode::CONFLICT, "that email cannot be used"))?;
    if done.rows_affected() != 1 {
        return Err(fail(StatusCode::CONFLICT, "this shop already has an email sign-in"));
    }
    ok(json!({ "status": "saved" }))
}

async fn password_matches(app: &App, merchant: i64, password: String) -> bool {
    if password.len() > 128 {
        return false;
    }
    let stored: Result<Option<String>, _> = sqlx::query_scalar("SELECT password_hash FROM merchants WHERE id = $1")
        .bind(merchant)
        .fetch_one(&app.db)
        .await;
    match stored {
        Ok(Some(stored)) => check_password(stored, password).await,
        _ => false,
    }
}

/// Sets a new password and signs out every session.
async fn replace_password(app: &App, merchant: i64, password: String) -> Result<(), Error> {
    let new_hash = hash_password(password).await;
    let mut tx = app.db.begin().await?;
    sqlx::query("UPDATE merchants SET password_hash = $2 WHERE id = $1")
        .bind(merchant)
        .bind(new_hash)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM merchant_sessions WHERE merchant_id = $1")
        .bind(merchant)
        .execute(&mut *tx)
        .await?;
    // Any other reset link still in an inbox stops working too.
    sqlx::query("DELETE FROM account_tokens WHERE merchant_id = $1 AND purpose = 'reset'")
        .bind(merchant)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn change_password(
    Merchant(id): Merchant,
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Reply {
    let message = "the new password needs 10 to 128 characters";
    let v = input(&body, message)?;
    if !valid_password(&v.new_password) {
        return Err(bad(message));
    }
    // 403, not 401: the caller is signed in.
    if !password_matches(&app, id, v.current_password).await {
        return Err(fail(StatusCode::FORBIDDEN, "current password is wrong"));
    }
    replace_password(&app, id, v.new_password).await?;
    with_cookie(start_session(&app, &headers, id).await?, "changed")
}

/// Replaces the API key. The old key stops working at once.
pub async fn rotate_key(Merchant(id): Merchant, State(app): State<AppState>, body: Bytes) -> Reply {
    let wrong = || fail(StatusCode::FORBIDDEN, "password is wrong");
    let v = input(&body, "password is wrong").map_err(|_| wrong())?;
    if !password_matches(&app, id, v.password).await {
        return Err(wrong());
    }
    let key = random_hex(24);
    sqlx::query("UPDATE merchants SET key_hash = $2 WHERE id = $1")
        .bind(id)
        .bind(hash(&key))
        .execute(&app.db)
        .await?;
    ok(json!({ "api_key": key }))
}

pub async fn list_merchants(_: Admin, State(app): State<AppState>) -> Reply {
    #[derive(serde::Serialize, sqlx::FromRow)]
    struct Row {
        id: i64,
        name: String,
        email: String,
        status: String,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, name, coalesce(email,'') AS email, status FROM merchants ORDER BY id DESC LIMIT 200",
    )
    .fetch_all(&app.db)
    .await?;
    ok(rows)
}

/// Approves or suspends a shop. Suspending also ends its sessions.
async fn set_status(app: &App, id: &str, status: &str) -> Reply {
    let missing = || fail(StatusCode::NOT_FOUND, "no such merchant");
    let id: i64 = id.parse().map_err(|_| missing())?;
    let done = sqlx::query("UPDATE merchants SET status = $2 WHERE id = $1")
        .bind(id)
        .bind(status)
        .execute(&app.db)
        .await?;
    if done.rows_affected() != 1 {
        return Err(missing());
    }
    if status != "active" {
        sqlx::query("DELETE FROM merchant_sessions WHERE merchant_id = $1")
            .bind(id)
            .execute(&app.db)
            .await?;
    }
    ok(json!({ "status": status }))
}

pub async fn approve(_: Admin, State(app): State<AppState>, Path(id): Path<String>) -> Reply {
    set_status(&app, &id, "active").await
}

pub async fn suspend(_: Admin, State(app): State<AppState>, Path(id): Path<String>) -> Reply {
    set_status(&app, &id, "suspended").await
}

pub async fn verify_email(_: SameOrigin, State(app): State<AppState>, body: Bytes) -> Reply {
    let v = input(&body, "token required")?;
    let id = email::consume_token(&app, &v.token, email::Purpose::Verify)
        .await
        .ok_or_else(|| bad("verification link is invalid or expired"))?;
    sqlx::query("UPDATE merchants SET email_verified = true WHERE id = $1")
        .bind(id)
        .execute(&app.db)
        .await?;
    ok(json!({ "status": "verified" }))
}

pub async fn resend_verification(
    _: SameOrigin,
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Reply {
    limit_emails(&app, &headers, peer)?;
    let v = input(&body, "email required")?;
    let verified: Result<Option<bool>, _> = sqlx::query_scalar("SELECT email_verified FROM merchants WHERE email = $1")
        .bind(&v.email)
        .fetch_optional(&app.db)
        .await;
    if let Ok(Some(false)) = verified {
        if let Err(e) = email::send_token(&app, &v.email, email::Purpose::Verify).await {
            eprintln!("email: {e}");
        }
    }
    ok(json!({ "status": "if verification is required, a link has been sent" }))
}

pub async fn forgot_password(
    _: SameOrigin,
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Reply {
    limit_emails(&app, &headers, peer)?;
    let v = input(&body, "email required")?;
    // Return the same response whether or not the account exists.
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM merchants WHERE email = $1 AND email_verified = true)")
            .bind(&v.email)
            .fetch_one(&app.db)
            .await?;
    if exists {
        if let Err(e) = email::send_token(&app, &v.email, email::Purpose::Reset).await {
            eprintln!("email: {e}");
        }
    }
    ok(json!({ "status": "if the account exists, a reset link has been sent" }))
}

pub async fn reset_password(_: SameOrigin, State(app): State<AppState>, body: Bytes) -> Reply {
    let message = "token and a password of 10 to 128 characters are required";
    let v = input(&body, message)?;
    if !valid_password(&v.password) {
        return Err(bad(message));
    }
    let id = email::consume_token(&app, &v.token, email::Purpose::Reset)
        .await
        .ok_or_else(|| bad("reset link is invalid or expired"))?;
    replace_password(&app, id, v.password).await?;
    ok(json!({ "status": "password_reset" }))
}
