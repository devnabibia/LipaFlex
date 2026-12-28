# LipaFlex (MVP)
- engine/ (Rust): affordability and instalment schedules, port 8081
- api/ (Go): checkout, partner callbacks, reminders, settlements, port 8080
- checkout/ (TypeScript): merchant client demo (Node 22+)

Run, in three terminals:

    cd engine && cargo run
    cd api && DATABASE_URL=postgres://... ADMIN_KEY=a PARTNER_KEY=p go run .
    # create a merchant: POST /merchants with X-API-Key: a and {"name":"Shop"}
    MERCHANT_KEY=<api_key> node --experimental-strip-types checkout/checkout.ts

Before real use: a real partner integration, SMS, TLS, legal review.

Shop checkout screen: http://localhost:8080

## One-command start (Docker)
    bash start.sh
Create a shop key (ADMIN_KEY is in .env):

    curl -H "X-API-Key: <ADMIN_KEY>" -d '{"name":"Shop"}' http://localhost:8080/merchants
Merchant dashboard: http://localhost:8080/dashboard
