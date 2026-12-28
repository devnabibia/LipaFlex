CREATE TABLE IF NOT EXISTS merchants (id bigserial PRIMARY KEY, name text NOT NULL, key_hash text UNIQUE NOT NULL);
CREATE TABLE IF NOT EXISTS plans (id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
  merchant_id bigint NOT NULL REFERENCES merchants, phone text NOT NULL, price bigint NOT NULL,
  total bigint NOT NULL, paid bigint NOT NULL DEFAULT 0, status text NOT NULL DEFAULT 'pending_partner',
  CHECK (paid BETWEEN 0 AND total));
CREATE TABLE IF NOT EXISTS instalments (plan_id text REFERENCES plans, number int, due date NOT NULL,
  amount bigint NOT NULL, reminded date, PRIMARY KEY (plan_id, number));
CREATE TABLE IF NOT EXISTS payments (ref text PRIMARY KEY, plan_id text NOT NULL REFERENCES plans, amount bigint NOT NULL);
CREATE TABLE IF NOT EXISTS audit (id bigserial PRIMARY KEY, at timestamptz NOT NULL DEFAULT now(),
  ip text NOT NULL, actor text NOT NULL, path text NOT NULL, status int NOT NULL);
ALTER TABLE plans ADD COLUMN IF NOT EXISTS consented_at timestamptz NOT NULL DEFAULT now();

-- Query-path indexes for merchant reporting and scheduled reminders.
CREATE INDEX IF NOT EXISTS plans_merchant_recent_idx ON plans (merchant_id, consented_at DESC);
CREATE INDEX IF NOT EXISTS plans_status_idx ON plans (status);
CREATE INDEX IF NOT EXISTS instalments_due_idx ON instalments (due) WHERE reminded IS NULL;
CREATE INDEX IF NOT EXISTS payments_plan_idx ON payments (plan_id);

CREATE TABLE IF NOT EXISTS checkout_sessions (
  id bigserial PRIMARY KEY,
  merchant_id bigint NOT NULL REFERENCES merchants,
  token_hash text UNIQUE NOT NULL,
  price bigint NOT NULL CHECK (price > 0),
  months int NOT NULL CHECK (months BETWEEN 1 AND 12),
  expires_at timestamptz NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS checkout_sessions_expiry_idx ON checkout_sessions (expires_at);
