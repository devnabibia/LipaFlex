//! Single-use account links, delivered through Resend.

use std::time::Duration;

use serde_json::json;

use crate::{
    http::App,
    security::{hash, random_hex, valid_email},
};

#[derive(Clone, Copy)]
pub enum Purpose {
    Verify,
    Reset,
}

impl Purpose {
    fn name(self) -> &'static str {
        match self {
            Self::Verify => "verify",
            Self::Reset => "reset",
        }
    }

    /// Page path, subject and opening line.
    fn message(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Verify => (
                "/verify-email",
                "Verify your LipaFlex merchant email",
                "Confirm your email address to complete registration.",
            ),
            Self::Reset => (
                "/reset-password",
                "Reset your LipaFlex password",
                "A password reset was requested for your merchant account.",
            ),
        }
    }
}

pub struct Config {
    key: String,
    from: String,
    base: String,
}

impl Config {
    pub fn from_env() -> Option<Self> {
        let var = |name| std::env::var(name).ok().filter(|v: &String| !v.is_empty());
        Some(Self {
            key: var("RESEND_API_KEY")?,
            from: var("RESEND_FROM_EMAIL")?,
            base: var("APP_BASE_URL")?.trim_end_matches('/').to_owned(),
        })
    }
}

pub async fn send_token(app: &App, email: &str, purpose: Purpose) -> Result<(), String> {
    let config = Config::from_env().ok_or("email service is not configured")?;
    if !valid_email(&config.from) {
        return Err("invalid sender address".into());
    }
    let id: i64 = sqlx::query_scalar("SELECT id FROM merchants WHERE email = $1")
        .bind(email)
        .fetch_one(&app.db)
        .await
        .map_err(|e| e.to_string())?;
    let token = random_hex(32);
    sqlx::query(
        "INSERT INTO account_tokens (token_hash, merchant_id, purpose, expires_at)
         VALUES ($1, $2, $3, now() + interval '30 minutes')",
    )
    .bind(hash(&token))
    .bind(id)
    .bind(purpose.name())
    .execute(&app.db)
    .await
    .map_err(|e| e.to_string())?;
    let (path, subject, intro) = purpose.message();
    let link = format!("{}{path}?token={token}", config.base);
    let html = format!(
        "<p>{intro}</p><p><a href=\"{link}\">Continue to LipaFlex</a></p><p>This link expires in 30 minutes. If you did not request this, ignore this email.</p>"
    );
    app.client
        .post("https://api.resend.com/emails")
        .timeout(Duration::from_secs(8))
        .bearer_auth(&config.key)
        .json(&json!({ "from": config.from, "to": [email], "subject": subject, "html": html }))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Marks a live token as used and returns its merchant.
pub async fn consume_token(app: &App, token: &str, purpose: Purpose) -> Option<i64> {
    if token.len() != 64 {
        return None;
    }
    sqlx::query_scalar(
        "UPDATE account_tokens SET consumed_at = now()
         WHERE token_hash = $1 AND purpose = $2 AND consumed_at IS NULL AND expires_at > now()
         RETURNING merchant_id",
    )
    .bind(hash(token))
    .bind(purpose.name())
    .fetch_optional(&app.db)
    .await
    .ok()
    .flatten()
}
