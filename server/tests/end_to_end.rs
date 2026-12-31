//! Runs the real server against PostgreSQL. Needs TEST_DATABASE_URL (a throwaway database)
//! and a built frontend:  TEST_DATABASE_URL=postgres://... cargo test -- --ignored

use std::{
    process::{Child, Command},
    time::Duration,
};

use reqwest::{Client, Method};
use serde_json::{json, Value};

const BASE: &str = "http://127.0.0.1:18080";

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn call(c: &Client, method: Method, path: &str, key: &str, body: Value) -> (u16, Value) {
    let mut req = c.request(method, format!("{BASE}{path}"));
    if !key.is_empty() {
        req = req.header("X-API-Key", key);
    }
    if !body.is_null() {
        req = req.json(&body);
    }
    let res = req.send().await.expect("request");
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
#[ignore = "needs TEST_DATABASE_URL"]
async fn full_lifecycle() {
    let _server = Server(
        Command::new(env!("CARGO_BIN_EXE_lipaflex"))
            .env("DATABASE_URL", std::env::var("TEST_DATABASE_URL").expect("TEST_DATABASE_URL"))
            .env("ADMIN_KEY", "a")
            .env("PARTNER_KEY", "p")
            .env("LISTEN_ADDR", "127.0.0.1:18080")
            .spawn()
            .expect("start server"),
    );
    let c = Client::new();
    for _ in 0..100 {
        if c.get(format!("{BASE}/health")).send().await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (get, post) = (Method::GET, Method::POST);
    let none = Value::Null;
    let unique = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos().to_string();

    for page in ["/", "/checkout", "/help", "/dashboard", "/admin", "/save", "/verify-email", "/reset-password"] {
        let res = c.get(format!("{BASE}{page}")).send().await.unwrap();
        assert_eq!(res.status(), 200, "{page}");
        assert_eq!(res.headers()["x-frame-options"], "DENY");
    }

    let (s, shop) = call(&c, post.clone(), "/merchants", "a", json!({"name": "Shop"})).await;
    assert_eq!(s, 201);
    let key = shop["api_key"].as_str().unwrap();

    // Instalment plan: apply, approve, pay twice with one reference, refund.
    let mut application = json!({"phone": "254700000000", "price": 3000000, "months": 3,
        "income": 6000000, "consent": true, "accepted_total": 1});
    assert_eq!(call(&c, post.clone(), "/checkouts", key, application.clone()).await.0, 409);
    application["accepted_total"] = json!(3150000);
    let (s, plan) = call(&c, post.clone(), "/checkouts", key, application.clone()).await;
    assert_eq!(s, 201, "{plan}");
    let plan_path = format!("/plans/{}", plan["id"].as_str().unwrap());
    let (s, list) = call(&c, get.clone(), "/plans/pending", "p", none.clone()).await;
    assert_eq!(s, 200, "{list}");
    // Simulate a lender that takes months: approval must restart the schedule.
    let db = sqlx::PgPool::connect(&std::env::var("TEST_DATABASE_URL").unwrap()).await.unwrap();
    let id = plan["id"].as_str().unwrap();
    sqlx::query("UPDATE instalments SET due = due - 90 WHERE plan_id = $1").bind(id).execute(&db).await.unwrap();
    assert_eq!(call(&c, post.clone(), &format!("{plan_path}/activate"), "p", none.clone()).await.0, 200);
    let wrong: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM instalments WHERE plan_id = $1
         AND due <> ((now() AT TIME ZONE 'Africa/Nairobi')::date + make_interval(months => number))::date",
    )
    .bind(id)
    .fetch_one(&db)
    .await
    .unwrap();
    assert_eq!(wrong, 0);
    let pay = json!({"ref": format!("R-{unique}"), "amount": 1000});
    for _ in 0..2 {
        let (s, v) = call(&c, post.clone(), &format!("{plan_path}/payments"), "p", pay.clone()).await;
        assert_eq!((s, v["balance"].as_i64()), (200, Some(3149000)), "{v}");
    }
    let (s, totals) = call(&c, get.clone(), "/settlements", key, none.clone()).await;
    assert_eq!((s, totals["net"].as_i64()), (200, Some(2910000)), "{totals}");
    let (s, plans) = call(&c, get.clone(), "/plans", key, none.clone()).await;
    assert_eq!((s, plans[0]["balance"].as_i64()), (200, Some(3149000)), "{plans}");
    let (s, v) = call(&c, post.clone(), &format!("{plan_path}/refund"), "p", none.clone()).await;
    assert_eq!((s, v["refund_due"].as_i64()), (200, Some(1000)));
    let (s, v) = call(&c, post.clone(), &format!("{plan_path}/refund"), "p", none.clone()).await;
    assert_eq!((s, v["refund_due"].as_i64()), (200, Some(1000)), "repeat");

    // Public checkout link: the link fixes the price, whatever the customer sends.
    let (s, link) = call(&c, post.clone(), "/checkout-links", key, json!({"price": 3000000, "months": 3})).await;
    assert_eq!(s, 201);
    let token = link["url"].as_str().unwrap().split_once('=').unwrap().1.to_owned();
    let session = format!("/checkout-sessions/{token}");
    assert_eq!(call(&c, get.clone(), &session, "", none.clone()).await.1["merchant"], "Shop");
    assert_eq!(call(&c, post.clone(), &format!("{session}/quotes"), "", json!({})).await.1["total"], 3150000);
    application["price"] = json!(1);
    let (s, v) = call(&c, post.clone(), &format!("{session}/applications"), "", application.clone()).await;
    assert_eq!((s, v["price"].as_i64()), (201, Some(3000000)), "{v}");
    // The link is now used up.
    let again = call(&c, post.clone(), &format!("{session}/applications"), "", application).await.0;
    assert_eq!(again, 404);

    // Savings plan: accept, pay, collect with the code.
    let (s, goal) = call(&c, post.clone(), "/goals", key, json!({"phone": "254700000000", "item": "Fridge", "price": 5000})).await;
    assert_eq!(s, 201, "{goal}");
    let id = goal["id"].as_str().unwrap();
    let saving = format!("/saving/{}", goal["url"].as_str().unwrap().split_once('=').unwrap().1);
    assert_eq!(call(&c, post.clone(), &format!("{saving}/accept"), "", none.clone()).await.0, 200);
    let deposit = json!({"ref": format!("D-{unique}"), "amount": 5000});
    assert_eq!(call(&c, post.clone(), &format!("/goals/{id}/deposits"), "p", deposit).await.1["remaining"], 0);
    let (_, view) = call(&c, get.clone(), &saving, "", none.clone()).await;
    assert_eq!(view["status"], "ready");
    assert_eq!(call(&c, get.clone(), &format!("{saving}/payments"), "", none.clone()).await.1[0]["amount"], 5000);
    let code = json!({"code": view["code"]});
    assert_eq!(call(&c, post.clone(), &format!("/goals/{id}/collect"), key, code).await.0, 200);
    assert_eq!(call(&c, get.clone(), "/goals", key, none.clone()).await.0, 200);
    assert_eq!(call(&c, get.clone(), "/goals/refunds", "p", none.clone()).await.0, 200);

    // Email sign-in by cookie, cross-site refusal, password change, admin suspend.
    let email = format!("shop{unique}@example.com");
    let creds = json!({"email": email, "password": "correct horse battery"});
    assert_eq!(call(&c, post.clone(), "/auth/credentials", key, creds.clone()).await.0, 200);
    let res = c.post(format!("{BASE}/auth/login")).json(&creds).send().await.unwrap();
    assert_eq!(res.status(), 200);
    let cookie = res.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
    let res = c.get(format!("{BASE}/auth/me")).header("cookie", &cookie).send().await.unwrap();
    assert_eq!(res.status(), 200);
    let res = c.post(format!("{BASE}/checkout-links")).header("cookie", &cookie)
        .header("origin", "https://evil.test").json(&json!({})).send().await.unwrap();
    assert_eq!(res.status(), 403);
    let res = c.post(format!("{BASE}/auth/password")).header("cookie", &cookie)
        .json(&json!({"current_password": "correct horse battery", "new_password": "another long one"}))
        .send().await.unwrap();
    assert_eq!(res.status(), 200);
    let (s, shops) = call(&c, get.clone(), "/admin/merchants", "a", none.clone()).await;
    assert_eq!(s, 200);
    let merchant = shops.as_array().unwrap().iter().find(|m| m["email"] == email.as_str()).unwrap()["id"].as_i64().unwrap();
    assert_eq!(call(&c, post.clone(), &format!("/admin/merchants/{merchant}/suspend"), "a", none.clone()).await.0, 200);
    assert_eq!(call(&c, get.clone(), "/plans", key, none.clone()).await.0, 401);

    // Email requests are capped per address.
    let ask = json!({"email": "nobody@example.com"});
    for _ in 0..5 {
        assert_eq!(call(&c, post.clone(), "/auth/forgot-password", "", ask.clone()).await.0, 200);
    }
    assert_eq!(call(&c, post.clone(), "/auth/resend-verification", "", ask).await.0, 429);

    // Loading the dashboard signed out is not a failed sign-in.
    for _ in 0..15 {
        assert_eq!(call(&c, get.clone(), "/auth/me", "", none.clone()).await.0, 401);
    }

    // Ten failures from one address are followed by a block.
    for _ in 0..10 {
        call(&c, get.clone(), "/plans", "wrong", none.clone()).await;
    }
    assert_eq!(call(&c, get, "/plans", "wrong", none).await.0, 429);
}
