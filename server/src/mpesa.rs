//! M-Pesa Express (STK Push) for one pilot shop's savings plans. Sandbox only.
//! The money goes to the shop's shortcode. Callbacks are unsigned, so nothing is
//! credited until Safaricom's status query agrees.

use std::time::{Duration, Instant};

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{TimeDelta, Utc};
use reqwest::Client;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::sync::Mutex;

use crate::{
    http::*,
    security::{hash, same},
};

pub struct Config {
    pub merchant: i64,
    base: String,
    key: String,
    secret: String,
    shortcode: String,
    passkey: String,
    callback_url: String,
    callback_token: String,
    access: Mutex<Option<(String, Instant)>>,
}

impl Config {
    /// `None` when M-Pesa is not set up; an error when it is only half set up.
    pub fn from_env() -> Result<Option<Self>, String> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        if var("MPESA_CONSUMER_KEY").is_none() {
            return Ok(None);
        }
        if var("MPESA_ENV").is_some_and(|e| e != "sandbox") {
            return Err("only MPESA_ENV=sandbox is supported until the collection model is approved".into());
        }
        let need = |name: &str| var(name).ok_or_else(|| format!("set {name}"));
        Ok(Some(Self {
            merchant: need("MPESA_MERCHANT_ID")?.parse().map_err(|_| "MPESA_MERCHANT_ID must be a number")?,
            base: "https://sandbox.safaricom.co.ke".into(),
            key: need("MPESA_CONSUMER_KEY")?,
            secret: need("MPESA_CONSUMER_SECRET")?,
            shortcode: need("MPESA_SHORTCODE")?,
            passkey: need("MPESA_PASSKEY")?,
            callback_url: need("MPESA_CALLBACK_URL")?.trim_end_matches('/').to_owned(),
            callback_token: need("MPESA_CALLBACK_TOKEN")?,
            access: Mutex::new(None),
        }))
    }

    /// OAuth token, reused until shortly before it expires.
    async fn access(&self, client: &Client) -> Result<String, String> {
        let mut cached = self.access.lock().await;
        if let Some((token, until)) = cached.as_ref() {
            if Instant::now() < *until {
                return Ok(token.clone());
            }
        }
        let reply: Value = client
            .get(format!("{}/oauth/v1/generate?grant_type=client_credentials", self.base))
            .basic_auth(&self.key, Some(&self.secret))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        let token = reply["access_token"].as_str().ok_or("no access token")?.to_owned();
        *cached = Some((token.clone(), Instant::now() + Duration::from_secs(50 * 60)));
        Ok(token)
    }

    async fn call(&self, client: &Client, path: &str, mut body: Value) -> Result<Value, String> {
        let time = (Utc::now() + TimeDelta::hours(3)).format("%Y%m%d%H%M%S").to_string();
        body["BusinessShortCode"] = json!(self.shortcode);
        body["Password"] = json!(base64(format!("{}{}{time}", self.shortcode, self.passkey).as_bytes()));
        body["Timestamp"] = json!(time);
        client
            .post(format!("{}{path}", self.base))
            .bearer_auth(self.access(client).await?)
            .json(&body)
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())
    }

    /// `Some(true)` paid, `Some(false)` failed, `None` not known yet.
    async fn status(&self, client: &Client, checkout: &str) -> Option<bool> {
        let reply = self
            .call(client, "/mpesa/stkpushquery/v1/query", json!({ "CheckoutRequestID": checkout }))
            .await
            .ok()?;
        match &reply["ResultCode"] {
            Value::String(code) => Some(code == "0"),
            Value::Number(code) => Some(code.as_i64() == Some(0)),
            _ => None,
        }
    }
}

fn base64(data: &[u8]) -> String {
    const SET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { SET[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// The customer asks for a prompt on the phone number the shop recorded.
pub async fn pay(_: SameOrigin, State(app): State<AppState>, Path(token): Path<String>, body: Bytes) -> Reply {
    let message = "enter a whole number of shillings, up to what is left to pay";
    let amount = parse::<Value>(&body, message)?["amount"].as_i64().unwrap_or(0);
    let config = app.mpesa.as_ref();
    let found: Option<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT g.id, g.phone, g.price - g.saved, g.merchant_id FROM goals g JOIN merchants m ON m.id = g.merchant_id
         WHERE g.token_hash = $1 AND g.status = 'saving' AND m.status = 'active'",
    )
    .bind(hash(&token))
    .fetch_optional(&app.db)
    .await?;
    let (Some(config), Some((goal, phone, left, _))) = (config, found.filter(|f| Some(f.3) == config.map(|c| c.merchant)))
    else {
        return Err(fail(StatusCode::CONFLICT, "M-Pesa payment is not available for this plan"));
    };
    if amount < 100 || amount % 100 != 0 || amount > left {
        return Err(fail(StatusCode::BAD_REQUEST, message));
    }
    // The unique index allows one open prompt per plan.
    let row: i64 = sqlx::query_scalar(
        "INSERT INTO mpesa_requests (goal_id, amount) VALUES ($1,$2) ON CONFLICT DO NOTHING RETURNING id",
    )
    .bind(&goal)
    .bind(amount)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| fail(StatusCode::CONFLICT, "a payment is already waiting; try again in a few minutes"))?;
    let reply = config
        .call(&app.client, "/mpesa/stkpush/v1/processrequest", json!({
            "TransactionType": "CustomerPayBillOnline",
            "Amount": amount / 100,
            "PartyA": phone, "PartyB": config.shortcode, "PhoneNumber": phone,
            "CallBackURL": format!("{}/{}/{row}", config.callback_url, config.callback_token),
            "AccountReference": goal.chars().take(12).collect::<String>(),
            "TransactionDesc": "Savings",
        }))
        .await;
    // A timeout may still have reached the phone, so such a row stays open for the callback.
    let reply = reply.map_err(|e| {
        eprintln!("mpesa request={row}: {e}");
        fail(StatusCode::BAD_GATEWAY, "M-Pesa did not answer; check your phone before trying again")
    })?;
    let Some(checkout) = reply["CheckoutRequestID"].as_str().filter(|_| reply["ResponseCode"] == "0") else {
        sqlx::query("UPDATE mpesa_requests SET status = 'failed' WHERE id = $1").bind(row).execute(&app.db).await?;
        return Err(fail(StatusCode::BAD_GATEWAY, "M-Pesa refused the request"));
    };
    sqlx::query("UPDATE mpesa_requests SET checkout_id = $2 WHERE id = $1")
        .bind(row)
        .bind(checkout)
        .execute(&app.db)
        .await?;
    ok(json!({ "status": "prompt_sent" }))
}

/// Applies a confirmed payment exactly once.
async fn credit(db: &PgPool, row: i64, checkout: &str, receipt: Option<&str>) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    let found: Option<(String, i64)> =
        sqlx::query_as("SELECT goal_id, amount FROM mpesa_requests WHERE id = $1 AND status IN ('pending','review') FOR UPDATE")
            .bind(row)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((goal, amount)) = found else { return Ok(()) };
    // A plan cancelled meanwhile still records the money, so that it gets refunded.
    let applied = sqlx::query(
        "UPDATE goals SET saved = saved + $2,
         status = CASE WHEN status = 'saving' AND saved + $2 = price THEN 'ready' ELSE status END
         WHERE id = $1 AND status IN ('saving','cancelled') AND refund_ref IS NULL AND saved + $2 <= price",
    )
    .bind(&goal)
    .bind(amount)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if applied {
        sqlx::query("INSERT INTO goal_deposits (ref, goal_id, amount) VALUES ($1,$2,$3)")
            .bind(checkout)
            .bind(&goal)
            .bind(amount)
            .execute(&mut *tx)
            .await?;
    } else {
        eprintln!("mpesa request={row}: money received but not applied, review by hand");
    }
    sqlx::query("UPDATE mpesa_requests SET status = $2, checkout_id = $3, receipt = $4 WHERE id = $1")
        .bind(row)
        .bind(if applied { "paid" } else { "review" })
        .bind(checkout)
        .bind(receipt)
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

async fn settle(db: &PgPool, row: i64, status: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE mpesa_requests SET status = $2 WHERE id = $1 AND status = 'pending'")
        .bind(row)
        .bind(status)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn callback(State(app): State<AppState>, Path((token, row)): Path<(String, i64)>, body: Bytes) -> Reply {
    let missing = || fail(StatusCode::NOT_FOUND, "not found");
    let config = app.mpesa.as_ref().ok_or_else(missing)?;
    // Compare digests so the token's length is not revealed either.
    if !same(&hex::encode(Sha256::digest(token)), &hash(&config.callback_token)) {
        return Err(missing());
    }
    let data: Value = parse(&body, "invalid callback")?;
    let result = &data["Body"]["stkCallback"];
    let checkout = result["CheckoutRequestID"].as_str().ok_or_else(missing)?;
    let (amount, known): (i64, Option<String>) =
        sqlx::query_as("SELECT amount, checkout_id FROM mpesa_requests WHERE id = $1 AND status IN ('pending','review')")
            .bind(row)
            .fetch_optional(&app.db)
            .await?
            .ok_or_else(missing)?;
    if known.as_deref().is_some_and(|k| k != checkout) {
        return Err(missing());
    }
    let item = |name: &str| {
        result["CallbackMetadata"]["Item"].as_array().and_then(|list| list.iter().find(|i| i["Name"] == name))
    };
    let paid = item("Amount").and_then(|i| i["Value"].as_f64());
    match config.status(&app.client, checkout).await {
        Some(true) if paid == Some(amount as f64 / 100.0) => {
            let receipt = item("MpesaReceiptNumber").and_then(|i| i["Value"].as_str());
            credit(&app.db, row, checkout, receipt).await?;
        }
        // An open prompt with no stored ID cannot be matched to this query, so leave it.
        Some(false) if known.is_some() && result["ResultCode"] != 0 => settle(&app.db, row, "failed").await?,
        _ => eprintln!("mpesa request={row}: callback not confirmed yet"),
    }
    ok(json!({ "ResultCode": 0, "ResultDesc": "Accepted" }))
}

/// Settles prompts whose callback never arrived.
pub async fn reconcile(db: &PgPool, client: &Client, config: &Config) -> sqlx::Result<()> {
    let open: Vec<(i64, Option<String>, bool)> = sqlx::query_as(
        "SELECT id, checkout_id, created_at < now() - interval '1 day' FROM mpesa_requests
         WHERE status = 'pending' AND created_at < now() - interval '2 minutes' ORDER BY id LIMIT 50",
    )
    .fetch_all(db)
    .await?;
    for (row, checkout, stale) in open {
        match checkout {
            Some(id) => match config.status(client, &id).await {
                Some(true) => credit(db, row, &id, None).await?,
                Some(false) => settle(db, row, "failed").await?,
                None if stale => settle(db, row, "review").await?,
                None => {}
            },
            // No ID came back, so there is nothing to ask Safaricom about.
            None => settle(db, row, "review").await?,
        }
    }
    Ok(())
}

#[derive(serde::Serialize, sqlx::FromRow)]
struct Exception {
    id: i64,
    goal_id: String,
    amount: i64,
    checkout_id: Option<String>,
    receipt: Option<String>,
    date: String,
}

/// Payments that could not be settled automatically.
pub async fn exceptions(_: Admin, State(app): State<AppState>) -> Reply {
    let rows: Vec<Exception> = sqlx::query_as(
        "SELECT id, goal_id, amount, checkout_id, receipt,
         to_char(created_at AT TIME ZONE 'Africa/Nairobi', 'YYYY-MM-DD HH24:MI') AS date
         FROM mpesa_requests WHERE status = 'review' ORDER BY id LIMIT 100",
    )
    .fetch_all(&app.db)
    .await?;
    ok(rows)
}

/// Asks Safaricom again, and credits the plan if the payment went through.
pub async fn recheck(_: Admin, State(app): State<AppState>, Path(row): Path<i64>) -> Reply {
    let unavailable = || fail(StatusCode::CONFLICT, "this request cannot be checked with Safaricom");
    let config = app.mpesa.as_ref().ok_or_else(unavailable)?;
    let checkout: Option<String> =
        sqlx::query_scalar("SELECT checkout_id FROM mpesa_requests WHERE id = $1 AND status = 'review'")
            .bind(row)
            .fetch_optional(&app.db)
            .await?
            .ok_or_else(unavailable)?;
    let checkout = checkout.ok_or_else(unavailable)?;
    match config.status(&app.client, &checkout).await {
        Some(true) => credit(&app.db, row, &checkout, None).await?,
        Some(false) => {
            sqlx::query("UPDATE mpesa_requests SET status = 'failed' WHERE id = $1 AND status = 'review'")
                .bind(row)
                .execute(&app.db)
                .await?;
        }
        None => return Err(fail(StatusCode::BAD_GATEWAY, "Safaricom has no answer yet")),
    }
    let status: String = sqlx::query_scalar("SELECT status FROM mpesa_requests WHERE id = $1")
        .bind(row)
        .fetch_one(&app.db)
        .await?;
    ok(json!({ "status": status }))
}

/// Closes an exception that was dealt with by hand, keeping a note of how.
pub async fn close(_: Admin, State(app): State<AppState>, Path(row): Path<i64>, body: Bytes) -> Reply {
    let data: Value = parse(&body, "a note is required")?;
    let note = data["note"].as_str().unwrap_or("").trim();
    if note.is_empty() || note.len() > 200 {
        return Err(fail(StatusCode::BAD_REQUEST, "a note of up to 200 characters is required"));
    }
    let done = sqlx::query("UPDATE mpesa_requests SET status = 'resolved', note = $2 WHERE id = $1 AND status = 'review'")
        .bind(row)
        .bind(note)
        .execute(&app.db)
        .await?;
    if done.rows_affected() != 1 {
        return Err(fail(StatusCode::CONFLICT, "no such exception"));
    }
    ok(json!({ "status": "resolved" }))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::routing::{get, post};

    use super::*;

    #[test]
    fn base64_known() {
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
        assert_eq!(base64(b"abcd"), "YWJjZA==");
    }

    #[tokio::test]
    #[ignore = "needs TEST_DATABASE_URL"]
    async fn prompt_then_callback_credits_once() {
        let url = std::env::var("TEST_DATABASE_URL").unwrap();
        let admin = PgPool::connect(&url).await.unwrap();
        sqlx::raw_sql("DROP SCHEMA IF EXISTS mpesa_test CASCADE; CREATE SCHEMA mpesa_test")
            .execute(&admin)
            .await
            .unwrap();
        let options: sqlx::postgres::PgConnectOptions = url.parse().unwrap();
        let db = PgPool::connect_with(options.options([("search_path", "mpesa_test")])).await.unwrap();
        sqlx::raw_sql(include_str!("../schema.sql")).execute(&db).await.unwrap();
        sqlx::query(
            "INSERT INTO merchants (name, key_hash) VALUES ('Shop','h')",
        )
        .execute(&db)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO goals (id, merchant_id, token_hash, phone, item, price, status, code)
             VALUES ('g', 1, $1, '254700000000', 'Fridge', 50000, 'saving', '123456')",
        )
        .bind(hash("t"))
        .execute(&db)
        .await
        .unwrap();

        // A stand-in for Daraja.
        let fake = axum::Router::new()
            .route("/oauth/v1/generate", get(|| async { axum::Json(json!({ "access_token": "a" })) }))
            .route(
                "/mpesa/stkpush/v1/processrequest",
                post(|| async { axum::Json(json!({ "ResponseCode": "0", "CheckoutRequestID": "ws_1" })) }),
            )
            .route("/mpesa/stkpushquery/v1/query", post(|| async { axum::Json(json!({ "ResultCode": "0" })) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, fake).await });

        let app: AppState = Arc::new(App {
            db: db.clone(),
            client: Client::new(),
            sms: None,
            mpesa: Some(Arc::new(Config {
                merchant: 1,
                base,
                key: "k".into(),
                secret: "s".into(),
                shortcode: "174379".into(),
                passkey: "p".into(),
                callback_url: "https://example.test/mpesa/callback".into(),
                callback_token: "right".into(),
                access: Mutex::new(None),
            })),
            admin_key: String::new(),
            partner_key: String::new(),
            failures: Default::default(),
            signups: Default::default(),
            emails: Default::default(),
        });
        let ask = |body: &'static str| pay(SameOrigin, State(app.clone()), Path("t".into()), Bytes::from(body));
        assert!(ask(r#"{"amount":150}"#).await.is_err(), "not whole shillings");
        assert!(ask(r#"{"amount":20000}"#).await.is_ok());
        assert!(ask(r#"{"amount":20000}"#).await.is_err(), "second prompt while one is open");

        let body = r#"{"Body":{"stkCallback":{"CheckoutRequestID":"ws_1","ResultCode":0,"CallbackMetadata":{"Item":[
            {"Name":"Amount","Value":200},{"Name":"MpesaReceiptNumber","Value":"ABC123"}]}}}}"#;
        let send = |token: &str| callback(State(app.clone()), Path((token.into(), 1)), Bytes::from(body));
        assert!(send("wrong").await.is_err());
        assert!(send("right").await.is_ok());
        assert!(send("right").await.is_err(), "replay");
        let saved: i64 = sqlx::query_scalar("SELECT saved FROM goals").fetch_one(&db).await.unwrap();
        assert_eq!(saved, 20000);

        // A lost callback left for review is credited once Safaricom confirms it.
        let row: i64 = sqlx::query_scalar(
            "INSERT INTO mpesa_requests (goal_id, amount, checkout_id, status) VALUES ('g', 10000, 'ws_2', 'review') RETURNING id",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        assert!(recheck(Admin, State(app.clone()), Path(row)).await.is_ok());
        assert!(recheck(Admin, State(app.clone()), Path(row)).await.is_err(), "already paid");
        let saved: i64 = sqlx::query_scalar("SELECT saved FROM goals").fetch_one(&db).await.unwrap();
        assert_eq!(saved, 30000);
    }
}
