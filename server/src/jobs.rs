//! Hourly background work: expiry clean-up, late fees and reminders.

use std::time::Duration;

use chrono::{NaiveDate, TimeDelta, Timelike, Utc};
use reqwest::Client;
use sqlx::PgPool;

use crate::sms;

pub const SUPPORT: &str = "0742672485";
pub const LATE_FEE_BPS: i32 = 1000; // 10% of the overdue instalment, charged once

/// The date in Kenya, which is UTC+3 all year.
pub fn today() -> NaiveDate {
    (Utc::now() + TimeDelta::hours(3)).date_naive()
}

/// Deletes expired sign-ins, checkout links and account links.
async fn purge_expired(db: &PgPool) -> sqlx::Result<()> {
    for table in ["merchant_sessions", "checkout_sessions", "account_tokens"] {
        sqlx::query(&format!("DELETE FROM {table} WHERE expires_at <= now()")).execute(db).await?;
    }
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

/// Texts each instalment at most twice: within three days of the due date, and
/// once after it is missed. A failed send is retried hourly, at most 24 times.
async fn remind(db: &PgPool, client: &Client, config: &sms::Config) -> sqlx::Result<()> {
    let due: Vec<(String, i32, String, NaiveDate, i64)> = sqlx::query_as(
        "SELECT x.plan_id, x.number, x.phone, x.due, least(x.amount, x.covered - x.paid)::bigint FROM (
            SELECT n.*, p.phone, p.paid, sum(n.amount) OVER (PARTITION BY n.plan_id ORDER BY n.number) AS covered
            FROM instalments n JOIN plans p ON p.id = n.plan_id WHERE p.status = 'active') x
         WHERE x.paid < x.covered AND x.due <= $1::date + 3 AND x.sms_failures < 24
            AND (x.reminded IS NULL OR (x.reminded <= x.due AND x.due < $1::date))
         ORDER BY x.sms_failures, x.due LIMIT 200",
    )
    .bind(today())
    .fetch_all(db)
    .await?;
    for (plan, number, phone, date, amount) in due {
        let state = if date < today() { "was due" } else { "is due" };
        let text = format!(
            "LipaFlex: {} {state} on {date}. Already paid? Ignore this. Help: {SUPPORT}",
            sms::kes(amount)
        );
        // Logs name the plan, never the phone number.
        if let Err(e) = sms::send(client, config, &phone, &text).await {
            eprintln!("reminder plan={plan} instalment={number}: {e}");
            sqlx::query("UPDATE instalments SET sms_failures = sms_failures + 1 WHERE plan_id = $1 AND number = $2")
                .bind(&plan)
                .bind(number)
                .execute(db)
                .await?;
            continue;
        }
        sqlx::query("UPDATE instalments SET reminded = $3, sms_failures = 0 WHERE plan_id = $1 AND number = $2")
            .bind(plan)
            .bind(number)
            .bind(today())
            .execute(db)
            .await?;
    }
    Ok(())
}

/// No texts at night, Kenya time.
fn daytime() -> bool {
    (8..20).contains(&(Utc::now() + TimeDelta::hours(3)).hour())
}

pub async fn run(db: PgPool, client: Client, config: Option<sms::Config>) {
    if config.is_none() {
        println!("SMS is not configured: no reminders or approval messages will be sent");
    }
    let mut every = tokio::time::interval(Duration::from_secs(3600));
    loop {
        every.tick().await; // the first tick is immediate
        for (name, result) in [
            ("clean-up", purge_expired(&db).await),
            ("late fees", apply_late_fees(&db).await),
            (
                "reminders",
                match &config {
                    Some(config) if daytime() => remind(&db, &client, config).await,
                    _ => Ok(()),
                },
            ),
        ] {
            if let Err(e) = result {
                eprintln!("{name}: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Accepts texts like Africa's Talking and passes each request on.
    async fn fake_gateway(status: i32) -> (sms::Config, tokio::sync::mpsc::UnboundedReceiver<String>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = vec![0; 4096];
                let n = socket.read(&mut request).await.unwrap();
                let _ = tx.send(String::from_utf8_lossy(&request[..n]).into_owned());
                let body = format!(r#"{{"SMSMessageData":{{"Recipients":[{{"statusCode":{status}}}]}}}}"#);
                let reply = format!(
                    "HTTP/1.1 201 Created\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                );
                socket.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        let config = sms::Config { username: "sandbox".into(), key: "k".into(), sender: None, url };
        (config, rx)
    }

    #[tokio::test]
    #[ignore = "needs TEST_DATABASE_URL"]
    async fn reminders_retry_and_do_not_repeat() {
        let db = PgPool::connect(&std::env::var("TEST_DATABASE_URL").unwrap()).await.unwrap();
        // A private schema, so this cannot collide with the end-to-end test.
        sqlx::raw_sql("DROP SCHEMA IF EXISTS reminder_test CASCADE; CREATE SCHEMA reminder_test")
            .execute(&db)
            .await
            .unwrap();
        let options: sqlx::postgres::PgConnectOptions = std::env::var("TEST_DATABASE_URL").unwrap().parse().unwrap();
        let db = PgPool::connect_with(options.options([("search_path", "reminder_test")])).await.unwrap();
        sqlx::raw_sql(include_str!("../schema.sql")).execute(&db).await.unwrap();
        sqlx::raw_sql(
            "INSERT INTO merchants (name, key_hash) VALUES ('Shop','h');
             INSERT INTO plans (id, merchant_id, phone, price, total, status)
                VALUES ('p', 1, '254700000000', 1000, 1000, 'active');
             INSERT INTO instalments (plan_id, number, due, amount) VALUES ('p', 1, current_date + 1, 1000);",
        )
        .execute(&db)
        .await
        .unwrap();
        let client = Client::new();

        let (broken, mut seen) = fake_gateway(403).await;
        remind(&db, &client, &broken).await.unwrap();
        assert!(seen.try_recv().is_ok());

        let (working, mut seen) = fake_gateway(101).await;
        remind(&db, &client, &working).await.unwrap();
        let request = seen.try_recv().expect("retried after a failure");
        assert!(request.contains("to=%2B254700000000"), "{request}");
        remind(&db, &client, &working).await.unwrap();
        assert!(seen.try_recv().is_err(), "sent twice");

        // A number that always fails is eventually left alone.
        sqlx::query("UPDATE instalments SET reminded = NULL, sms_failures = 24").execute(&db).await.unwrap();
        remind(&db, &client, &working).await.unwrap();
        assert!(seen.try_recv().is_err(), "retried past the limit");
    }
}
