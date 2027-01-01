# Deployment and launch checklist

## Current pilot stack

The supported deployment path is Docker Compose on a Linux host with persistent PostgreSQL storage. The Rust server is a single process that serves both the API and the built frontend.

1. Point a domain's A record at the host and allow inbound ports 22, 80 and 443.
2. Create a `.env` file with unique, randomly generated values for `DB_PASSWORD`, `ADMIN_KEY` and `PARTNER_KEY`. Do not commit this file.
3. Start the application with `bash start.sh`.
4. Enable HTTPS by setting `DOMAIN=your-domain.example` in `.env`, then run `docker compose --profile prod up -d`.
5. Verify `https://your-domain.example/health` and test a full application lifecycle using sandbox/test data.
6. Schedule `backup.sh` daily and copy encrypted backups off-host. Test each backup with `bash restore.sh backup-file.sql.gz`, which loads it into a temporary database and leaves live data alone. Add `--replace` to recover from it.

## Render container deployment

The repository root `Dockerfile` builds the TypeScript frontend and the Rust server into one web-service container. Configure the Render web service to use the repository root, Docker runtime, `master` branch, Singapore region and `/health` health check. Set:
- `DATABASE_URL` — a persistent PostgreSQL connection string (Supabase or paid managed Postgres).
- `ADMIN_KEY` — long random admin secret.
- `PARTNER_KEY` — separate long random lender callback secret.
- `LISTEN_ADDR` — `0.0.0.0:10000`.

Do not use a Render Free Postgres database for ongoing customer data: it expires after 30 days and has no managed backups. A Free web service also sleeps after inactivity, so this setup is for a development preview only.

## Required before real customers or money

- **Licensed credit partner:** Execute the required agreements, confirm the partner's regulatory status and implement its authenticated application decision and disbursement callbacks. The local affordability calculation is only a preliminary estimate, not a credit decision.
- **Payments:** Integrate a supported payment provider in sandbox first. Verify provider signatures, callback authenticity, idempotency, reconciliation and refund handling. Never trust a browser-submitted payment confirmation.
- **Merchant checkout security:** Replace the demo merchant-key checkout flow with short-lived, server-issued checkout sessions or signed checkout links. Never embed a merchant API key in a public storefront.
- **Customer protection:** Complete Kenyan legal review covering applicable credit, consumer-protection and data-protection requirements. Publish clear fees, repayment terms, complaints and dispute processes.
- **Data protection:** Minimise personal data, define retention/deletion schedules, restrict access, encrypt sensitive data in transit and at rest, and complete required privacy assessments.
- **Notifications:** Africa's Talking sending is built (see README). Still needed: a live account and approved sender ID, delivery reports, and opt-out/consent handling.
- **Security:** Add partner-specific credentials/signature verification, secret rotation, stronger admin authentication, rate limits at the edge, dependency scanning and an independent security review.
- **Operations:** Add structured logs, metrics, alerting, database connection limits, tested migrations, backup restoration drills and incident-response procedures.
- **Testing:** Run unit, integration, concurrency, abuse and end-to-end tests against a non-production environment before onboarding a pilot merchant.

## Environment variables

- `DATABASE_URL` — PostgreSQL connection string.
- `ADMIN_KEY` — protects merchant creation.
- `PARTNER_KEY` — protects lender/partner callbacks.
- `LISTEN_ADDR` — API bind address; defaults to `0.0.0.0:8080` for container hosting.

Do not place production secrets in GitHub, browser JavaScript, build logs or customer-facing pages.
