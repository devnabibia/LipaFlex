//! Shared state, errors, authentication and the request guard.

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    body::{Body, Bytes},
    extract::{ConnectInfo, FromRequestParts, State},
    http::{header, request::Parts, HeaderMap, HeaderValue, Method, Request, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
    Json,
};
use serde::de::DeserializeOwned;
use serde_json::json;
use sqlx::PgPool;

use crate::security::{hash, same};

pub const SESSION_COOKIE: &str = "lipaflex_session";
const MAX_FAILURES: u32 = 10; // wrong keys per address per minute

/// Counts events per client address within a fixed window.
#[derive(Default)]
pub struct Limiter(Mutex<(Option<Instant>, HashMap<String, u32>)>);

impl Limiter {
    /// Adds `add` to the address's count and returns the new count.
    pub fn count(&self, ip: &str, window: Duration, add: u32) -> u32 {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if guard.0.is_none_or(|start| start.elapsed() > window) {
            *guard = (Some(Instant::now()), HashMap::new());
        }
        let n = guard.1.entry(ip.to_owned()).or_insert(0);
        *n += add;
        *n
    }
}

pub struct App {
    pub db: PgPool,
    pub client: reqwest::Client,
    pub sms: Option<crate::sms::Config>,
    pub mpesa: Option<Arc<crate::mpesa::Config>>,
    pub admin_key: String,
    pub partner_key: String,
    pub failures: Limiter,
    pub signups: Limiter,
    pub emails: Limiter,
}

pub type AppState = Arc<App>;

#[derive(Debug)]
pub struct Error(pub StatusCode, pub String);

pub fn fail(code: StatusCode, message: impl Into<String>) -> Error {
    Error(code, message.into())
}

pub fn db_error() -> Error {
    fail(StatusCode::INTERNAL_SERVER_ERROR, "database error")
}

impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        eprintln!("database: {e}");
        db_error()
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

pub type Reply = Result<Response, Error>;

pub fn reply(code: StatusCode, body: impl serde::Serialize) -> Reply {
    Ok((code, Json(body)).into_response())
}

pub fn ok(body: impl serde::Serialize) -> Reply {
    reply(StatusCode::OK, body)
}

/// Parses a JSON body whatever its Content-Type says.
pub fn parse<T: DeserializeOwned>(body: &Bytes, message: &str) -> Result<T, Error> {
    serde_json::from_slice(body).map_err(|_| fail(StatusCode::BAD_REQUEST, message))
}

pub fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or("")
}

pub fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
}

/// Rejects browser requests sent from another site.
fn same_origin(headers: &HeaderMap) -> bool {
    let origin = header_str(headers, "origin");
    origin.is_empty()
        || origin
            .split_once("://")
            .is_some_and(|(_, host)| host == header_str(headers, "host"))
}

fn cross_site() -> Error {
    fail(StatusCode::FORBIDDEN, "cross-site request refused")
}

fn unauthorised() -> Error {
    fail(StatusCode::UNAUTHORIZED, "unauthorised")
}

/// Trusts only the last forwarded address, which our own proxy sets.
pub fn client_ip(headers: &HeaderMap, peer: Option<SocketAddr>) -> String {
    match header_str(headers, "x-forwarded-for") {
        "" => peer.map(|p| p.ip().to_string()).unwrap_or_default(),
        list => list.rsplit(',').next().unwrap_or("").trim().to_owned(),
    }
}

/// Extractor for endpoints that need no sign-in but must be same-origin.
pub struct SameOrigin;

impl<S: Send + Sync> FromRequestParts<S> for SameOrigin {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Error> {
        same_origin(&parts.headers).then_some(Self).ok_or_else(cross_site)
    }
}

pub struct Admin;
pub struct Partner;

fn check_key(parts: &Parts, want: &str) -> Result<(), Error> {
    same(header_str(&parts.headers, "x-api-key"), want)
        .then_some(())
        .ok_or_else(unauthorised)
}

impl FromRequestParts<AppState> for Admin {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &AppState) -> Result<Self, Error> {
        check_key(parts, &app.admin_key).map(|()| Self)
    }
}

impl FromRequestParts<AppState> for Partner {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &AppState) -> Result<Self, Error> {
        check_key(parts, &app.partner_key).map(|()| Self)
    }
}

/// A signed-in shop, by API key or by session cookie.
pub struct Merchant(pub i64);

impl FromRequestParts<AppState> for Merchant {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, app: &AppState) -> Result<Self, Error> {
        let key = header_str(&parts.headers, "x-api-key");
        let (sql, secret) = if !key.is_empty() {
            ("SELECT id FROM merchants WHERE key_hash = $1 AND status = 'active'", key)
        } else {
            let token = cookie(&parts.headers, SESSION_COOKIE).ok_or_else(unauthorised)?;
            if parts.method != Method::GET && parts.method != Method::HEAD && !same_origin(&parts.headers) {
                return Err(cross_site());
            }
            (
                "SELECT m.id FROM merchant_sessions s JOIN merchants m ON m.id = s.merchant_id
                 WHERE s.token_hash = $1 AND s.expires_at > now() AND m.status = 'active'",
                token,
            )
        };
        match sqlx::query_scalar(sql).bind(hash(secret)).fetch_optional(&app.db).await {
            Ok(Some(id)) => Ok(Self(id)),
            _ => Err(unauthorised()),
        }
    }
}

const SECURITY_HEADERS: [(&str, &str); 5] = [
    ("x-content-type-options", "nosniff"),
    ("x-frame-options", "DENY"),
    ("referrer-policy", "no-referrer"),
    ("permissions-policy", "camera=(), microphone=(), geolocation=()"),
    (
        "content-security-policy",
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'self'; frame-ancestors 'none'",
    ),
];

fn secure(mut res: Response) -> Response {
    for (name, value) in SECURITY_HEADERS {
        res.headers_mut().insert(name, HeaderValue::from_static(value));
    }
    res
}

/// Rate limits failed logins and records every change attempt.
pub async fn guard(State(app): State<AppState>, request: Request<Body>, next: Next) -> Response {
    let headers = request.headers();
    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0);
    let ip = client_ip(headers, peer);
    let minute = Duration::from_secs(60);
    if app.failures.count(&ip, minute, 0) >= MAX_FAILURES {
        return secure(fail(StatusCode::TOO_MANY_REQUESTS, "too many failed attempts, wait a minute").into_response());
    }
    // Fingerprint of the credential, never the credential itself.
    let secret = Some(header_str(headers, "x-api-key"))
        .filter(|k| !k.is_empty())
        .or_else(|| cookie(headers, SESSION_COOKIE));
    let actor = secret.map(|s| hash(s)[..12].to_owned()).unwrap_or_default();
    // A 401 is a failed guess only if something was guessed. The dashboard
    // asks who is signed in on every load, and many users can share an address.
    let guessing = secret.is_some() || request.uri().path() == "/auth/login";
    let audit = (request.method() == Method::POST).then(|| {
        let path = request.uri().path();
        // The callback path contains a secret.
        if path.starts_with("/mpesa/") { "/mpesa/callback".to_owned() } else { path.to_owned() }
    });

    let response = next.run(request).await;
    let status = response.status();
    if status == StatusCode::UNAUTHORIZED && guessing {
        app.failures.count(&ip, minute, 1);
    }
    if let Some(path) = audit {
        let result = sqlx::query("INSERT INTO audit (ip, actor, path, status) VALUES ($1,$2,$3,$4)")
            .bind(&ip)
            .bind(actor)
            .bind(path)
            .bind(i32::from(status.as_u16()))
            .execute(&app.db)
            .await;
        if let Err(e) = result {
            eprintln!("audit: {e}");
        }
    }
    secure(response)
}
