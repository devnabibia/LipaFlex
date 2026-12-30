//! Hourly background work: session clean-up, late fees and reminders.

use std::time::Duration;

use chrono::Utc;
use sqlx::PgPool;

pub const LATE_FEE_BPS: i32 = 1000; // 10% of the overdue instalment, charged once

async fn purge_sessions(db: &PgPool) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM merchant_sessions WHERE expires_at <= now()").execute(db).await?;
    Ok(())
}

/// Adds the fee to each unpaid instalment whose due date has passed in Kenya.
/// One statement keeps the instalment amounts and plan totals in step.
async fn apply_late_fees(db: &PgPool) -> sqlx::Result<()> {
    sqlx::query(
        "WITH due AS (
            SELECT n.plan_id, n.number, p.paid, p.late_fee_bps,
                sum(n.amount) OVER (PARTITION BY n.plan_id ORDER BY n.number) AS covered
            FROM instalments n JOIN plans p ON p.id = n.plan_id WHERE p.status = 'active' AND p.late_fee_bps > 0),
        charged AS (
            UPDATE instalments i SET late_fee = i.amount * d.late_fee_bps / 10000,
                amount = i.amount + i.amount * d.late_fee_bps / 10000
            FROM due d WHERE i.plan_id = d.plan_id AND i.number = d.number AND i.late_fee = 0 AND d.paid < d.covered
                AND i.due < (now() AT TIME ZONE 'Africa/Nairobi')::date
            RETURNING i.plan_id, i.late_fee)
        UPDATE plans p SET total = p.total + c.fee
        FROM (SELECT plan_id, sum(late_fee) AS fee FROM charged GROUP BY plan_id) c WHERE p.id = c.plan_id",
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Logs reminders (at most once a day); plug an SMS provider in here.
async fn remind(db: &PgPool) -> sqlx::Result<()> {
    let due: Vec<(String, i32)> = sqlx::query_as(
        "UPDATE instalments i SET reminded = $1::date FROM (
            SELECT n.plan_id, n.number, p.paid, sum(n.amount) OVER (PARTITION BY n.plan_id ORDER BY n.number) AS covered
            FROM instalments n JOIN plans p ON p.id = n.plan_id WHERE p.status = 'active') x
         WHERE i.plan_id = x.plan_id AND i.number = x.number AND x.paid < x.covered
            AND i.due <= $1::date + 3 AND i.reminded IS DISTINCT FROM $1::date
         RETURNING i.plan_id, i.number",
    )
    .bind(Utc::now().date_naive())
    .fetch_all(db)
    .await?;
    for (plan, number) in due {
        println!("REMINDER plan={plan} instalment={number}");
    }
    Ok(())
}

pub async fn run(db: PgPool) {
    let mut every = tokio::time::interval(Duration::from_secs(3600));
    loop {
        every.tick().await; // the first tick is immediate
        for (name, result) in [
            ("sessions", purge_sessions(&db).await),
            ("late fees", apply_late_fees(&db).await),
            ("reminders", remind(&db).await),
        ] {
            if let Err(e) = result {
                eprintln!("{name}: {e}");
            }
        }
    }
}
