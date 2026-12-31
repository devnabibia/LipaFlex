//! Save-to-buy: the customer pays towards an item and collects it once fully paid. No credit involved.

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
};
use rand::{rngs::OsRng, Rng};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::postgres::PgQueryResult;

use crate::{http::*, security::*};

const MAX_CODE_TRIES: i32 = 5;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Input {
    phone: String,
    item: String,
    price: i64,
    r#ref: String,
    amount: i64,
    code: String,
}

fn conflict(message: &str) -> Error {
    fail(StatusCode::CONFLICT, message)
}

fn not_found(message: &str) -> Error {
    fail(StatusCode::NOT_FOUND, message)
}

/// Reports a status change that must have touched exactly one plan.
fn changed(done: PgQueryResult, status: &str) -> Reply {
    if done.rows_affected() != 1 {
        return Err(conflict("this plan cannot be changed"));
    }
    ok(json!({ "status": status }))
}

pub async fn create(Merchant(merchant): Merchant, State(app): State<AppState>, body: Bytes) -> Reply {
    let message = "a 254 phone number, item and price are required";
    let v: Input = parse(&body, message)?;
    let item = v.item.trim();
    if !valid_phone(&v.phone) || item.is_empty() || item.len() > 120 || !(1..=1_000_000_000).contains(&v.price) {
        return Err(fail(StatusCode::BAD_REQUEST, message));
    }
    let code = format!("{:06}", OsRng.gen_range(0..1_000_000));
    let token = random_hex(32);
    let id: String = sqlx::query_scalar(
        "INSERT INTO goals (merchant_id, token_hash, phone, item, price, code)
         VALUES ($1,$2,$3,$4,$5,$6) RETURNING id",
    )
    .bind(merchant)
    .bind(hash(&token))
    .bind(&v.phone)
    .bind(item)
    .bind(v.price)
    .bind(code)
    .fetch_one(&app.db)
    .await?;
    reply(StatusCode::CREATED, json!({ "id": id, "url": format!("/save?token={token}") }))
}

/// The customer's view. The collection code appears only once fully paid.
pub async fn get(State(app): State<AppState>, Path(token): Path<String>) -> Reply {
    let (id, shop, item, status, code, price, saved): (String, String, String, String, String, i64, i64) =
        sqlx::query_as(
            "SELECT g.id, m.name, g.item, g.status, g.code, g.price, g.saved FROM goals g
             JOIN merchants m ON m.id = g.merchant_id WHERE g.token_hash = $1",
        )
        .bind(hash(&token))
        .fetch_optional(&app.db)
        .await?
        .ok_or_else(|| not_found("savings plan not found"))?;
    let code = if status == "ready" { code } else { String::new() };
    let pay: bool = sqlx::query_scalar("SELECT merchant_id = $2 FROM goals WHERE id = $1")
        .bind(&id)
        .bind(app.mpesa.as_ref().map_or(0, |m| m.merchant))
        .fetch_one(&app.db)
        .await?;
    ok(json!({ "pay": pay, "id": id, "merchant": shop, "item": item, "status": status,
               "price": price, "saved": saved, "code": code }))
}

pub async fn accept(_: SameOrigin, State(app): State<AppState>, Path(token): Path<String>) -> Reply {
    let done = sqlx::query(
        "UPDATE goals g SET status = 'saving' FROM merchants m
         WHERE m.id = g.merchant_id AND m.status = 'active' AND g.token_hash = $1 AND g.status = 'invited'",
    )
    .bind(hash(&token))
    .execute(&app.db)
    .await?;
    changed(done, "saving")
}

/// Stops the plan. Whatever was saved is then due back.
pub async fn cancel_by_customer(_: SameOrigin, State(app): State<AppState>, Path(token): Path<String>) -> Reply {
    let done = sqlx::query(
        "UPDATE goals SET status = 'cancelled' WHERE token_hash = $1 AND status IN ('invited','saving','ready')",
    )
    .bind(hash(&token))
    .execute(&app.db)
    .await?;
    changed(done, "cancelled")
}

pub async fn cancel(Merchant(merchant): Merchant, State(app): State<AppState>, Path(id): Path<String>) -> Reply {
    let done = sqlx::query(
        "UPDATE goals SET status = 'cancelled'
         WHERE id = $1 AND merchant_id = $2 AND status IN ('invited','saving','ready')",
    )
    .bind(id)
    .bind(merchant)
    .execute(&app.db)
    .await?;
    changed(done, "cancelled")
}

/// Reported by the payment partner after it confirms the money.
pub async fn deposit(_: Partner, State(app): State<AppState>, Path(id): Path<String>, body: Bytes) -> Reply {
    let message = "ref and amount required";
    let v: Input = parse(&body, message)?;
    if v.r#ref.is_empty() || v.amount <= 0 {
        return Err(fail(StatusCode::BAD_REQUEST, message));
    }
    let direct: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM goals WHERE id = $1 AND merchant_id = $2)")
        .bind(&id)
        .bind(app.mpesa.as_ref().map_or(0, |m| m.merchant))
        .fetch_one(&app.db)
        .await?;
    if direct {
        return Err(conflict("this shop collects its own payments"));
    }
    let mut tx = app.db.begin().await?;
    // The row lock serialises deposits on one plan.
    let (price, saved, status): (i64, i64, String) =
        sqlx::query_as("SELECT price, saved, status FROM goals WHERE id = $1 FOR UPDATE")
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| not_found("no such plan"))?;
    let old: Option<(String, i64)> = sqlx::query_as("SELECT goal_id, amount FROM goal_deposits WHERE ref = $1")
        .bind(&v.r#ref)
        .fetch_optional(&mut *tx)
        .await?;
    if let Some((goal, amount)) = old {
        return if goal == id && amount == v.amount {
            ok(json!({ "remaining": price - saved }))
        } else {
            Err(conflict("ref already used"))
        };
    }
    if status != "saving" || v.amount > price - saved {
        return Err(conflict("plan not open or overpayment"));
    }
    sqlx::query("INSERT INTO goal_deposits (ref, goal_id, amount) VALUES ($1,$2,$3)")
        .bind(&v.r#ref)
        .bind(&id)
        .bind(v.amount)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE goals SET saved = saved + $2,
         status = CASE WHEN saved + $2 = price THEN 'ready' ELSE status END WHERE id = $1",
    )
    .bind(&id)
    .bind(v.amount)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    ok(json!({ "remaining": price - saved - v.amount }))
}

/// Releases the item when the customer's code matches. Five wrong codes lock it.
pub async fn collect(
    Merchant(merchant): Merchant,
    State(app): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> Reply {
    let v: Input = parse(&body, "code required")?;
    // Counting the attempt first stops parallel guessing.
    let code: String = sqlx::query_scalar(
        "UPDATE goals SET tries = tries + 1
         WHERE id = $1 AND merchant_id = $2 AND status = 'ready' AND tries < $3 RETURNING code",
    )
    .bind(&id)
    .bind(merchant)
    .bind(MAX_CODE_TRIES)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(|| conflict("plan is not ready, or is locked after too many wrong codes"))?;
    if !same(&code, &v.code) {
        return Err(fail(StatusCode::FORBIDDEN, "wrong collection code"));
    }
    let done = sqlx::query("UPDATE goals SET status = 'collected' WHERE id = $1 AND status = 'ready'")
        .bind(id)
        .execute(&app.db)
        .await?;
    changed(done, "collected")
}

#[derive(Serialize, sqlx::FromRow)]
struct Summary {
    id: String,
    phone: String,
    item: String,
    status: String,
    price: i64,
    saved: i64,
    refund_due: bool,
}

pub async fn for_merchant(Merchant(merchant): Merchant, State(app): State<AppState>) -> Reply {
    let rows: Vec<Summary> = sqlx::query_as(
        "SELECT id, phone, item, status, price, saved,
         status = 'cancelled' AND saved > 0 AND refund_ref IS NULL AND merchant_id = $2 AS refund_due FROM goals
         WHERE merchant_id = $1 ORDER BY created_at DESC LIMIT 100",
    )
    .bind(merchant)
    .bind(app.mpesa.as_ref().map_or(0, |m| m.merchant))
    .fetch_all(&app.db)
    .await?;
    ok(rows)
}

/// Cancelled plans with money to return.
pub async fn refunds(_: Partner, State(app): State<AppState>) -> Reply {
    let rows: Vec<Summary> = sqlx::query_as(
        "SELECT id, phone, item, status, price, saved, true AS refund_due FROM goals
         WHERE status = 'cancelled' AND saved > 0 AND refund_ref IS NULL AND merchant_id <> $1
         ORDER BY created_at LIMIT 200",
    )
    .bind(app.mpesa.as_ref().map_or(0, |m| m.merchant))
    .fetch_all(&app.db)
    .await?;
    ok(rows)
}

/// Replaces a lost customer link. The old one stops working.
pub async fn reissue_link(Merchant(merchant): Merchant, State(app): State<AppState>, Path(id): Path<String>) -> Reply {
    let token = random_hex(32);
    let done = sqlx::query("UPDATE goals SET token_hash = $3 WHERE id = $1 AND merchant_id = $2 AND status <> 'collected'")
        .bind(id)
        .bind(merchant)
        .bind(hash(&token))
        .execute(&app.db)
        .await?;
    if done.rows_affected() != 1 {
        return Err(conflict("no open plan"));
    }
    ok(json!({ "url": format!("/save?token={token}") }))
}

/// Reported by the payment partner after it returns the money.
pub async fn mark_refunded(_: Partner, State(app): State<AppState>, Path(id): Path<String>, body: Bytes) -> Reply {
    let v: Input = parse(&body, "ref required")?;
    if v.r#ref.is_empty() {
        return Err(fail(StatusCode::BAD_REQUEST, "ref required"));
    }
    let done = sqlx::query(
        "UPDATE goals SET refund_ref = $2 WHERE id = $1 AND status = 'cancelled' AND saved > 0
         AND (refund_ref IS NULL OR refund_ref = $2)",
    )
    .bind(id)
    .bind(v.r#ref)
    .execute(&app.db)
    .await
    .map_err(|_| conflict("ref already used"))?;
    changed(done, "refunded")
}

/// Shows the customer each confirmed payment.
pub async fn history(State(app): State<AppState>, Path(token): Path<String>) -> Reply {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT to_char(d.at, 'YYYY-MM-DD'), d.amount FROM goal_deposits d JOIN goals g ON g.id = d.goal_id
         WHERE g.token_hash = $1 ORDER BY d.at",
    )
    .bind(hash(&token))
    .fetch_all(&app.db)
    .await?;
    let list: Vec<_> = rows.into_iter().map(|(date, amount)| json!({ "date": date, "amount": amount })).collect();
    ok(list)
}

/// The pilot shop records the reference of a refund it has sent itself.
pub async fn mark_returned(
    Merchant(merchant): Merchant,
    State(app): State<AppState>,
    Path(id): Path<String>,
    body: Bytes,
) -> Reply {
    let v: Input = parse(&body, "ref required")?;
    if v.r#ref.trim().is_empty() || app.mpesa.as_ref().map(|m| m.merchant) != Some(merchant) {
        return Err(fail(StatusCode::BAD_REQUEST, "ref required"));
    }
    let done = sqlx::query(
        "UPDATE goals SET refund_ref = $3 WHERE id = $1 AND merchant_id = $2
         AND status = 'cancelled' AND saved > 0 AND refund_ref IS NULL",
    )
    .bind(id)
    .bind(merchant)
    .bind(v.r#ref.trim())
    .execute(&app.db)
    .await
    .map_err(|_| conflict("ref already used"))?;
    changed(done, "refunded")
}
