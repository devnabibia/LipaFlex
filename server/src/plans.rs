//! Instalment plans: quotes, checkout links, lender callbacks and settlements.

use axum::{
    body::Bytes,
    extract::{Path, State},
    http::StatusCode,
};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    http::*,
    jobs::LATE_FEE_BPS,
    quote::{quote as calculate, Quote, FEE_BPS},
    security::{hash, random_hex, valid_phone},
};

pub const COMMISSION_BPS: i64 = 300; // 3% merchant commission

#[derive(Default, Deserialize)]
#[serde(default)]
struct Application {
    phone: String,
    price: i64,
    months: i64,
    income: i64,
    obligations: i64,
    consent: bool,
    accepted_total: i64,
}

fn today() -> NaiveDate {
    Utc::now().date_naive()
}

fn show_quote(price: i64, months: i64) -> Reply {
    let q = calculate(price, months, FEE_BPS, 0, 0, today())
        .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "check the price and months"))?;
    ok(json!({ "price": price, "fee": q.total - price, "total": q.total, "instalments": q.instalments }))
}

/// Shows the cost before the customer applies. Nothing is saved.
pub async fn quote(_: Merchant, body: Bytes) -> Reply {
    let v: Application = parse(&body, "price and months required")?;
    show_quote(v.price, v.months)
}

async fn apply(app: &App, merchant: i64, v: Application) -> Reply {
    if !valid_phone(&v.phone) || !v.consent {
        return Err(fail(StatusCode::BAD_REQUEST, "a 254 phone number and customer consent are required"));
    }
    let Quote { approved, total, instalments } =
        calculate(v.price, v.months, FEE_BPS, v.income, v.obligations, today())
            .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "quote rejected"))?;
    if v.accepted_total != total {
        return Err(fail(StatusCode::CONFLICT, "show the customer the total cost and get acceptance first"));
    }
    if !approved {
        return Err(fail(StatusCode::UNPROCESSABLE_ENTITY, "not affordable"));
    }
    let mut tx = app.db.begin().await?;
    let id: String = sqlx::query_scalar(
        "INSERT INTO plans (merchant_id, phone, price, total, late_fee_bps) VALUES ($1,$2,$3,$4,$5) RETURNING id",
    )
    .bind(merchant)
    .bind(&v.phone)
    .bind(v.price)
    .bind(total)
    .bind(LATE_FEE_BPS)
    .fetch_one(&mut *tx)
    .await?;
    for i in &instalments {
        sqlx::query("INSERT INTO instalments (plan_id, number, due, amount) VALUES ($1,$2,$3,$4)")
            .bind(&id)
            .bind(i.number)
            .bind(i.due)
            .bind(i.amount)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    reply(
        StatusCode::CREATED,
        json!({ "id": id, "phone": v.phone, "price": v.price, "status": "pending_partner",
                "paid": 0, "total": total, "instalments": instalments }),
    )
}

pub async fn checkout(Merchant(merchant): Merchant, State(app): State<AppState>, body: Bytes) -> Reply {
    apply(&app, merchant, parse(&body, "invalid application")?).await
}

/// Issues a short-lived, opaque public checkout URL for one purchase.
pub async fn create_link(Merchant(merchant): Merchant, State(app): State<AppState>, body: Bytes) -> Reply {
    let message = "valid purchase amount and repayment period are required";
    let v: Application = parse(&body, message)?;
    if !(1..=1_000_000_000).contains(&v.price) || !(1..=12).contains(&v.months) {
        return Err(fail(StatusCode::BAD_REQUEST, message));
    }
    let token = random_hex(32);
    sqlx::query(
        "INSERT INTO checkout_sessions (merchant_id, token_hash, price, months, expires_at)
         VALUES ($1,$2,$3,$4,now() + interval '24 hours')",
    )
    .bind(merchant)
    .bind(hash(&token))
    .bind(v.price)
    .bind(v.months as i32)
    .execute(&app.db)
    .await?;
    reply(StatusCode::CREATED, json!({ "url": format!("/checkout?token={token}"), "expires_in_hours": 24 }))
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Session {
    #[serde(skip)]
    merchant_id: i64,
    merchant: String,
    price: i64,
    months: i32,
    expires_at: DateTime<Utc>,
}

/// Authenticates a public checkout link without exposing a merchant API key.
async fn session(app: &App, token: &str) -> Result<Session, Error> {
    sqlx::query_as(
        "SELECT s.merchant_id, m.name AS merchant, s.price, s.months, s.expires_at
         FROM checkout_sessions s JOIN merchants m ON m.id = s.merchant_id
         WHERE s.token_hash = $1 AND s.expires_at > now() AND m.status = 'active'",
    )
    .bind(hash(token))
    .fetch_optional(&app.db)
    .await
    .ok()
    .flatten()
    .ok_or_else(|| fail(StatusCode::NOT_FOUND, "checkout link not found or expired"))
}

pub async fn get_session(State(app): State<AppState>, Path(token): Path<String>) -> Reply {
    ok(session(&app, &token).await?)
}

pub async fn session_quote(State(app): State<AppState>, Path(token): Path<String>) -> Reply {
    let s = session(&app, &token).await?;
    show_quote(s.price, s.months.into())
}

pub async fn session_apply(State(app): State<AppState>, Path(token): Path<String>, body: Bytes) -> Reply {
    let s = session(&app, &token).await?;
    let mut v: Application = parse(&body, "invalid application")?;
    // The link fixes the terms; the customer cannot change them.
    (v.price, v.months) = (s.price, s.months.into());
    apply(&app, s.merchant_id, v).await
}

async fn decide(app: &App, id: &str, status: &str) -> Reply {
    let done = sqlx::query("UPDATE plans SET status = $2 WHERE id = $1 AND status = 'pending_partner'")
        .bind(id)
        .bind(status)
        .execute(&app.db)
        .await?;
    if done.rows_affected() != 1 {
        return Err(fail(StatusCode::CONFLICT, "no pending plan"));
    }
    ok(json!({ "status": status }))
}

/// Called by the credit partner once it approves the loan.
pub async fn activate(_: Partner, State(app): State<AppState>, Path(id): Path<String>) -> Reply {
    decide(&app, &id, "active").await
}

/// Called by the credit partner when it rejects an application.
pub async fn decline(_: Partner, State(app): State<AppState>, Path(id): Path<String>) -> Reply {
    decide(&app, &id, "declined").await
}

/// Lets a merchant withdraw its own application before the lender decides.
pub async fn cancel_pending(Merchant(merchant): Merchant, State(app): State<AppState>, Path(id): Path<String>) -> Reply {
    let done = sqlx::query(
        "UPDATE plans SET status = 'cancelled' WHERE id = $1 AND merchant_id = $2 AND status = 'pending_partner'",
    )
    .bind(id)
    .bind(merchant)
    .execute(&app.db)
    .await?;
    if done.rows_affected() != 1 {
        return Err(fail(StatusCode::CONFLICT, "no pending plan"));
    }
    ok(json!({ "status": "cancelled" }))
}

/// For the lender, after goods are returned. The lender refunds the money.
pub async fn cancel_active(_: Partner, State(app): State<AppState>, Path(id): Path<String>) -> Reply {
    let paid: Option<i64> = sqlx::query_scalar(
        "UPDATE plans SET status = 'cancelled' WHERE id = $1 AND status IN ('active','completed') RETURNING paid",
    )
    .bind(id)
    .fetch_optional(&app.db)
    .await?;
    let paid = paid.ok_or_else(|| fail(StatusCode::CONFLICT, "no approved plan"))?;
    ok(json!({ "status": "cancelled", "refund_due": paid }))
}

/// Applications waiting for the partner's decision.
pub async fn pending(_: Partner, State(app): State<AppState>) -> Reply {
    #[derive(Serialize, sqlx::FromRow)]
    struct Row {
        id: String,
        phone: String,
        price: i64,
        total: i64,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, phone, price, total FROM plans WHERE status = 'pending_partner' ORDER BY id LIMIT 100",
    )
    .fetch_all(&app.db)
    .await?;
    ok(rows)
}

/// What the customer still has to pay. Declined and cancelled plans owe nothing.
fn owed(status: &str, total: i64, paid: i64) -> i64 {
    match status {
        "declined" | "cancelled" => 0,
        _ => total - paid,
    }
}

pub async fn merchant_plans(Merchant(merchant): Merchant, State(app): State<AppState>) -> Reply {
    let rows: Vec<(String, String, i64, i64, i64, String, String, bool)> = sqlx::query_as(
        "SELECT id, phone, price, paid, total, status, to_char(consented_at, 'YYYY-MM-DD'),
         status = 'active' AND paid < (SELECT coalesce(sum(amount),0) FROM instalments i
                                       WHERE i.plan_id = plans.id AND i.due < current_date)
         FROM plans WHERE merchant_id = $1 ORDER BY consented_at DESC LIMIT 100",
    )
    .bind(merchant)
    .fetch_all(&app.db)
    .await?;
    let list: Vec<_> = rows
        .into_iter()
        .map(|(id, phone, price, paid, total, status, date, overdue)| {
            json!({ "id": id, "phone": phone, "price": price, "balance": owed(&status, total, paid),
                    "status": status, "date": date, "overdue": overdue })
        })
        .collect();
    ok(list)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Money {
    r#ref: String,
    amount: i64,
}

/// Reported by the credit partner after it confirms the money.
pub async fn payment(_: Partner, State(app): State<AppState>, Path(id): Path<String>, body: Bytes) -> Reply {
    let message = "ref and amount required";
    let v: Money = parse(&body, message)?;
    if v.r#ref.is_empty() || v.amount <= 0 {
        return Err(fail(StatusCode::BAD_REQUEST, message));
    }
    let mut tx = app.db.begin().await?;
    // The row lock serialises payments on one plan.
    let (total, paid, status): (i64, i64, String) =
        sqlx::query_as("SELECT total, paid, status FROM plans WHERE id = $1 FOR UPDATE")
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| fail(StatusCode::NOT_FOUND, "no such plan"))?;
    let old: Option<(String, i64)> = sqlx::query_as("SELECT plan_id, amount FROM payments WHERE ref = $1")
        .bind(&v.r#ref)
        .fetch_optional(&mut *tx)
        .await?;
    if let Some((plan, amount)) = old {
        // A repeated callback is answered, not applied twice.
        return if plan == id && amount == v.amount {
            ok(json!({ "balance": total - paid }))
        } else {
            Err(fail(StatusCode::CONFLICT, "ref already used"))
        };
    }
    if status != "active" || v.amount > total - paid {
        return Err(fail(StatusCode::CONFLICT, "plan not active or overpayment"));
    }
    sqlx::query("INSERT INTO payments VALUES ($1,$2,$3)")
        .bind(&v.r#ref)
        .bind(&id)
        .bind(v.amount)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE plans SET paid = paid + $2,
         status = CASE WHEN paid + $2 = total THEN 'completed' ELSE status END WHERE id = $1",
    )
    .bind(&id)
    .bind(v.amount)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    ok(json!({ "balance": total - paid - v.amount }))
}

/// What the partner owes this merchant.
pub async fn settlements(Merchant(merchant): Merchant, State(app): State<AppState>) -> Reply {
    let (count, gross, fee): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), coalesce(sum(price),0)::bigint, coalesce(sum(price*$2/10000),0)::bigint
         FROM plans WHERE merchant_id = $1 AND status IN ('active','completed')",
    )
    .bind(merchant)
    .bind(COMMISSION_BPS)
    .fetch_one(&app.db)
    .await?;
    let (s_gross, s_fee): (i64, i64) = sqlx::query_as(
        "SELECT coalesce(sum(price),0)::bigint, coalesce(sum(price*$2/10000),0)::bigint
         FROM goals WHERE merchant_id = $1 AND status = 'collected'",
    )
    .bind(merchant)
    .bind(COMMISSION_BPS)
    .fetch_one(&app.db)
    .await?;
    ok(json!({ "plans": count, "gross": gross, "commission": fee, "net": gross - fee,
               "savings_gross": s_gross, "savings_commission": s_fee, "savings_net": s_gross - s_fee }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn owed_balance() {
        assert_eq!(super::owed("declined", 100, 0), 0);
        assert_eq!(super::owed("cancelled", 100, 10), 0);
        assert_eq!(super::owed("active", 100, 10), 90);
    }
}
