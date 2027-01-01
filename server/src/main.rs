mod auth;
mod email;
mod goals;
mod http;
mod jobs;
mod mpesa;
mod plans;
mod quote;
mod security;
mod sms;

use std::{net::SocketAddr, path::Path, sync::Arc, time::Duration};

use axum::{
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
    middleware,
    routing::{get, post},
    Router,
};
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use tower_http::services::{ServeDir, ServeFile};

use crate::http::{fail, ok, App, AppState, Limiter, Reply};

const SCHEMA: &str = include_str!("../schema.sql");

/// URL path and the built frontend file that serves it.
const PAGES: [(&str, &str); 9] = [
    ("/", "home.html"),
    ("/checkout", "checkout.html"),
    ("/help", "help.html"),
    ("/contact", "contact.html"),
    ("/dashboard", "dashboard.html"),
    ("/admin", "admin.html"),
    ("/save", "save.html"),
    ("/verify-email", "verify.html"),
    ("/reset-password", "reset.html"),
];

async fn health(State(app): State<AppState>) -> Reply {
    sqlx::query("SELECT 1")
        .execute(&app.db)
        .await
        .map_err(|_| fail(StatusCode::SERVICE_UNAVAILABLE, "database unavailable"))?;
    ok(json!({ "status": "ok" }))
}

fn router(app: AppState, web: &Path) -> Router {
    let mut router = Router::new()
        .route("/health", get(health))
        .route("/merchants", post(auth::create_merchant))
        .route("/auth/register", post(auth::register))
        .route("/auth/verify", post(auth::verify_email))
        .route("/auth/resend-verification", post(auth::resend_verification))
        .route("/auth/forgot-password", post(auth::forgot_password))
        .route("/auth/reset-password", post(auth::reset_password))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/me", get(auth::me))
        .route("/auth/credentials", post(auth::add_credentials))
        .route("/auth/password", post(auth::change_password))
        .route("/auth/api-key", post(auth::rotate_key))
        .route("/admin/merchants", get(auth::list_merchants))
        .route("/admin/merchants/{id}/approve", post(auth::approve))
        .route("/admin/merchants/{id}/suspend", post(auth::suspend))
        .route("/saving/{token}", get(goals::get))
        .route("/saving/{token}/accept", post(goals::accept))
        .route("/saving/{token}/cancel", post(goals::cancel_by_customer))
        .route("/saving/{token}/payments", get(goals::history))
        .route("/saving/{token}/pay", post(mpesa::pay))
        .route("/mpesa/callback/{token}/{id}", post(mpesa::callback))
        .route("/admin/mpesa", get(mpesa::exceptions))
        .route("/admin/mpesa/{id}/check", post(mpesa::recheck))
        .route("/admin/mpesa/{id}/close", post(mpesa::close))
        .route("/goals/{id}/returned", post(goals::mark_returned))
        .route("/goals", get(goals::for_merchant).post(goals::create))
        .route("/goals/refunds", get(goals::refunds))
        .route("/goals/{id}/link", post(goals::reissue_link))
        .route("/goals/{id}/refunded", post(goals::mark_refunded))
        .route("/goals/{id}/collect", post(goals::collect))
        .route("/goals/{id}/cancel", post(goals::cancel))
        .route("/goals/{id}/deposits", post(goals::deposit))
        .route("/checkout-links", post(plans::create_link))
        .route("/checkout-sessions/{token}", get(plans::get_session))
        .route("/checkout-sessions/{token}/quotes", post(plans::session_quote))
        .route("/checkout-sessions/{token}/applications", post(plans::session_apply))
        .route("/quotes", post(plans::quote))
        .route("/checkouts", post(plans::checkout))
        .route("/settlements", get(plans::settlements))
        .route("/plans", get(plans::merchant_plans))
        .route("/plans/pending", get(plans::pending))
        .route("/plans/{id}/cancel", post(plans::cancel_pending))
        .route("/plans/{id}/refund", post(plans::cancel_active))
        .route("/plans/{id}/decline", post(plans::decline))
        .route("/plans/{id}/activate", post(plans::activate))
        .route("/plans/{id}/payments", post(plans::payment))
        .nest_service("/assets", ServeDir::new(web.join("assets")));
    for (path, file) in PAGES {
        router = router.route_service(path, get_service_file(web.join(file)));
    }
    router
        .layer(DefaultBodyLimit::max(4096))
        .layer(middleware::from_fn_with_state(app.clone(), http::guard))
        .with_state(app)
}

fn get_service_file(path: std::path::PathBuf) -> axum::routing::MethodRouter {
    axum::routing::get_service(ServeFile::new(path))
}

fn required(name: &str) -> Result<String, String> {
    std::env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("set {name}"))
}

async fn shutdown() {
    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut s) => drop(s.recv().await),
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate => {}
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let database_url = required("DATABASE_URL")?;
    let admin_key = required("ADMIN_KEY")?;
    let partner_key = required("PARTNER_KEY")?;
    let web = std::env::var("STATIC_DIR").unwrap_or_else(|_| "../frontend/dist".into());
    let web = Path::new(&web);
    if !web.join("home.html").is_file() {
        return Err("frontend not built: run `npm run build` in frontend/ or set STATIC_DIR".into());
    }

    // Keep the pool small for managed PostgreSQL services and serverless poolers.
    let db = PgPoolOptions::new()
        .max_connections(5)
        .acquire_timeout(Duration::from_secs(15))
        .max_lifetime(Duration::from_secs(30 * 60))
        .idle_timeout(Duration::from_secs(5 * 60))
        .connect(&database_url)
        .await?;
    sqlx::raw_sql(SCHEMA).execute(&db).await?;
    let client = reqwest::Client::new();
    let sms = sms::Config::from_env();
    let mpesa = mpesa::Config::from_env()?.map(Arc::new);
    if let Some(config) = mpesa.clone() {
        let (db, client) = (db.clone(), client.clone());
        tokio::spawn(async move {
            let mut every = tokio::time::interval(Duration::from_secs(60));
            loop {
                every.tick().await;
                if let Err(e) = mpesa::reconcile(&db, &client, &config).await {
                    eprintln!("mpesa reconcile: {e}");
                }
            }
        });
    }
    tokio::spawn(jobs::run(db.clone(), client.clone(), sms.clone()));

    let app = Arc::new(App {
        db,
        client,
        sms,
        mpesa,
        admin_key,
        partner_key,
        failures: Limiter::default(),
        signups: Limiter::default(),
        emails: Limiter::default(),
    });
    let address = std::env::var("LISTEN_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&address).await?;
    println!("listening on {address}");
    axum::serve(listener, router(app, web).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::PAGES;

    /// A served page that Vite does not build is a 404 in production, and the
    /// content security policy silently blocks inline scripts.
    #[test]
    fn every_page_is_built_and_has_no_inline_script() {
        let frontend = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../frontend"));
        let vite = std::fs::read_to_string(frontend.join("vite.config.ts")).unwrap();
        for (_, file) in PAGES {
            let name = file.trim_end_matches(".html");
            assert!(vite.contains(&format!("\"{name}\"")), "{file} is not a Vite input");
            let html = std::fs::read_to_string(frontend.join(file)).unwrap();
            for tag in html.split("<script").skip(1) {
                let tag = tag.split('>').next().unwrap();
                assert!(tag.contains("src="), "inline script in {file}");
            }
        }
    }
}
