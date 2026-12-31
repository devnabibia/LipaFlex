# LipaFlex

LipaFlex is a Kenyan instalment checkout and merchant settlement platform. The current repository is an early-stage MVP with a Rust server, a TypeScript frontend, PostgreSQL persistence, a customer checkout and a merchant dashboard.

## Current architecture

- **Rust server** (`server/`, Axum and SQLx) — one binary for onboarding, quotes and affordability pre-check, checkout applications, lender callbacks, payments, cancellations, settlements and background jobs. The pre-check is not a regulated credit decision.
- **TypeScript frontend** (`frontend/`, Vite, no UI framework) — public pages, customer checkout and savings pages, merchant and admin dashboards.
- **PostgreSQL** — schema in `server/schema.sql`, applied at start-up.

All monetary values crossing the API and engine are integer KES cents. The checkout displays the total and schedule before accepting the customer's explicit acceptance.

## Merchant checkout links

1. Create a merchant through the admin-protected endpoint.
2. Sign in to `/dashboard` with email and password. A merchant that only has an API key can add an email sign-in there.
3. Create a checkout link with a fixed purchase amount and repayment period.
4. Share the generated `/checkout?token=...` URL with the customer. The link expires after 24 hours and accepts one application.

Checkout tokens are random, opaque, stored as SHA-256 hashes, and scoped to a single merchant and fixed purchase amount/period. The public customer page never receives the merchant API key.

## Merchant accounts

- Shops can register at `/dashboard`. New accounts stay `pending` until approved with the admin key:

```bash
curl -H "X-API-Key: $ADMIN_KEY" http://localhost:8080/admin/merchants
curl -X POST -H "X-API-Key: $ADMIN_KEY" http://localhost:8080/admin/merchants/ID/approve
curl -X POST -H "X-API-Key: $ADMIN_KEY" http://localhost:8080/admin/merchants/ID/suspend
```

- The dashboard uses a 12-hour `HttpOnly` session cookie. Server integrations keep using `X-API-Key`.
- Passwords are stored as salted PBKDF2-SHA256 hashes.
- Merchant registration requires email verification before sign-in; admin approval is still required.
- Password reset links are single-use and expire after 30 minutes. Password resets revoke existing sessions.
- Configure `RESEND_API_KEY`, `RESEND_FROM_EMAIL`, and `APP_BASE_URL` in the API service to send verification and reset emails. `APP_BASE_URL` must be the public HTTPS origin, e.g. `https://lipaflex-api.onrender.com`.

## Late fees

An instalment not fully paid by its due date (Kenya time) is charged 10% once, checked hourly. Plans accepted before this change are not charged.

## Text messages

Set `AT_USERNAME` and `AT_API_KEY` from Africa's Talking (`sandbox` as the username uses their sandbox), and optionally `AT_SENDER_ID`. Customers get a text when the lender approves a plan, one up to three days before an instalment is due, and one if it is missed. Reminders go between 08:00 and 20:00 Kenya time and are retried if sending fails. Without these settings nothing is sent.

## M-Pesa sandbox (savings plans, one pilot shop)

Set `MPESA_ENV=sandbox`, `MPESA_MERCHANT_ID`, `MPESA_CONSUMER_KEY`, `MPESA_CONSUMER_SECRET`, `MPESA_SHORTCODE`, `MPESA_PASSKEY`, `MPESA_CALLBACK_URL` (`https://your-host/mpesa/callback`) and a long random `MPESA_CALLBACK_TOKEN`. That shop's customers can then pay from their savings page. The shop holds the money, sends refunds itself and owes LipaFlex the commission. Use a new shop, with no earlier partner-collected savings. Payments that need a person appear on the `/admin` page, where you can check them again with Safaricom or close them with a note.

## Who collects the money

Instalments are collected by the credit partner, which pays the shop and reports each repayment with `POST /plans/{id}/payments`. Shops never collect instalments. Savings may be collected by the payment partner, or by the pilot shop through M-Pesa.

## Save-to-buy

A shop creates a plan in the dashboard and sends the customer the private `/save?token=...` link. The customer accepts, then pays towards the item. The payment partner reports each confirmed payment with `POST /goals/{id}/deposits` (`X-API-Key: $PARTNER_KEY`, body `{"ref":"...","amount":5000}`, amounts in cents). When fully paid, the customer sees a collection code that the shop enters to hand over the item. `GET /goals/refunds` lists cancelled plans with money to return; after sending one, the partner records it with `POST /goals/{id}/refunded` (body `{"ref":"..."}`). A shop can replace a lost customer link from the dashboard.

## Run locally

Requirements: Docker Compose (recommended), or Rust 1.85+, Node.js 22+ and PostgreSQL 16.

1. Create a local `.env` file:

```env
DB_PASSWORD=change-this-local-password
ADMIN_KEY=replace-with-a-long-random-admin-secret
PARTNER_KEY=replace-with-a-long-random-partner-secret
```

2. Start the stack:

```bash
docker compose up --build
```

3. Open:
- Customer checkout: http://localhost:8080
- Merchant portal: http://localhost:8080/dashboard
- Health: http://localhost:8080/health

4. Create a merchant from a trusted terminal. The API key is returned once; store it securely:

```bash
curl -X POST http://localhost:8080/merchants \
  -H "X-API-Key: $ADMIN_KEY" \
  -H "Content-Type: application/json" \
  -d '{"name":"Demo Shop"}'
```

For local setup without Docker, start PostgreSQL, then:

```bash
(cd frontend && npm ci && npm run build)
cd server
DATABASE_URL=postgres://... ADMIN_KEY=... PARTNER_KEY=... cargo run
```

`STATIC_DIR` points the server at the built frontend (default `../frontend/dist`).

## Tests

```bash
(cd frontend && npm ci && npm run build)
cd server
cargo test                                                   # unit tests
TEST_DATABASE_URL=postgres://... cargo test -- --ignored     # end to end, use a throwaway database
```

## Important production boundary

This repository is **not ready to handle live customer lending or money**. Before a public launch, complete the items in [DEPLOY.md](DEPLOY.md), especially licensed lender contracting and integration, payment-provider verification, SMS delivery, customer-data protection, legal review, operational monitoring and security testing. See [MPESA_SANDBOX.md](MPESA_SANDBOX.md) for Daraja sandbox onboarding, callback safeguards and the merchant collection-model decision. Never collect or store customer M-Pesa PINs or OTPs.
