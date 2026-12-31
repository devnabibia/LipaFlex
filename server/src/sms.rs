//! Text messages through Africa's Talking.

use std::time::Duration;

use reqwest::Client;
use serde_json::Value;

#[derive(Clone)]
pub struct Config {
    pub username: String,
    pub key: String,
    pub sender: Option<String>,
    pub url: String,
}

impl Config {
    /// `None` until both AT_USERNAME and AT_API_KEY are set.
    pub fn from_env() -> Option<Self> {
        let var = |name| std::env::var(name).ok().filter(|v: &String| !v.is_empty());
        let username = var("AT_USERNAME")?;
        let host = if username == "sandbox" { "api.sandbox.africastalking.com" } else { "api.africastalking.com" };
        Some(Self {
            key: var("AT_API_KEY")?,
            sender: var("AT_SENDER_ID"),
            url: var("AT_URL").unwrap_or_else(|| format!("https://{host}/version1/messaging")),
            username,
        })
    }
}

/// `phone` is in the stored 254XXXXXXXXX form.
pub async fn send(client: &Client, config: &Config, phone: &str, text: &str) -> Result<(), String> {
    let to = format!("+{phone}");
    let mut form = vec![("username", config.username.as_str()), ("to", &to), ("message", text)];
    if let Some(sender) = &config.sender {
        form.push(("from", sender));
    }
    let reply: Value = client
        .post(&config.url)
        .timeout(Duration::from_secs(10))
        .header("apiKey", &config.key)
        .header("accept", "application/json")
        .form(&form)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    // A successful HTTP reply can still reject the number: check the recipient.
    let code = reply["SMSMessageData"]["Recipients"][0]["statusCode"].as_i64();
    match code {
        Some(100..=102) => Ok(()),
        _ => Err(format!("message not accepted, status {code:?}")),
    }
}

pub fn kes(cents: i64) -> String {
    format!("KES {}.{:02}", cents / 100, cents % 100)
}
