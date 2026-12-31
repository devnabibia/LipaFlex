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

-- Merchant sign-in. Existing merchants stay active.
ALTER TABLE merchants ADD COLUMN IF NOT EXISTS email text;
ALTER TABLE merchants ADD COLUMN IF NOT EXISTS password_hash text;
ALTER TABLE merchants ADD COLUMN IF NOT EXISTS status text NOT NULL DEFAULT 'active';
CREATE UNIQUE INDEX IF NOT EXISTS merchants_email_idx ON merchants (email);
CREATE TABLE IF NOT EXISTS merchant_sessions (
  token_hash text PRIMARY KEY,
  merchant_id bigint NOT NULL REFERENCES merchants,
  expires_at timestamptz NOT NULL
);
CREATE INDEX IF NOT EXISTS merchant_sessions_merchant_idx ON merchant_sessions (merchant_id);

-- Save-to-buy plans.
CREATE TABLE IF NOT EXISTS goals (
  id text PRIMARY KEY DEFAULT gen_random_uuid()::text,
  merchant_id bigint NOT NULL REFERENCES merchants,
  token_hash text UNIQUE NOT NULL,
  phone text NOT NULL, item text NOT NULL,
  price bigint NOT NULL CHECK (price > 0),
  saved bigint NOT NULL DEFAULT 0,
  status text NOT NULL DEFAULT 'invited',
  code text NOT NULL, tries int NOT NULL DEFAULT 0,
  created_at timestamptz NOT NULL DEFAULT now(),
  CHECK (saved BETWEEN 0 AND price)
);
CREATE INDEX IF NOT EXISTS goals_merchant_idx ON goals (merchant_id, created_at DESC);
CREATE TABLE IF NOT EXISTS goal_deposits (ref text PRIMARY KEY, goal_id text NOT NULL REFERENCES goals,
  amount bigint NOT NULL, at timestamptz NOT NULL DEFAULT now());
ALTER TABLE goals ADD COLUMN IF NOT EXISTS refund_ref text UNIQUE;
-- Late fees apply only to plans accepted after this change (existing rows keep 0).
ALTER TABLE plans ADD COLUMN IF NOT EXISTS late_fee_bps int NOT NULL DEFAULT 0;
ALTER TABLE instalments ADD COLUMN IF NOT EXISTS late_fee bigint NOT NULL DEFAULT 0;


-- Email verification and single-use password recovery tokens.
ALTER TABLE merchants ADD COLUMN IF NOT EXISTS email_verified boolean NOT NULL DEFAULT true;
CREATE TABLE IF NOT EXISTS account_tokens (
  token_hash text PRIMARY KEY,
  merchant_id bigint NOT NULL REFERENCES merchants ON DELETE CASCADE,
  purpose text NOT NULL CHECK (purpose IN ('verify','reset')),
  expires_at timestamptz NOT NULL,
  consumed_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS account_tokens_expiry_idx ON account_tokens (expires_at);

-- A checkout link is good for one application.
ALTER TABLE checkout_sessions ADD COLUMN IF NOT EXISTS plan_id text REFERENCES plans;

-- M-Pesa prompts for savings plans.
CREATE TABLE IF NOT EXISTS mpesa_requests (
  id bigserial PRIMARY KEY, goal_id text NOT NULL REFERENCES goals, amount bigint NOT NULL,
  checkout_id text UNIQUE, receipt text UNIQUE, status text NOT NULL DEFAULT 'pending',
  created_at timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX IF NOT EXISTS mpesa_open_idx ON mpesa_requests (goal_id) WHERE status = 'pending';

-- Failing numbers stop being retried, and handled M-Pesa exceptions keep a note.
ALTER TABLE instalments ADD COLUMN IF NOT EXISTS sms_failures int NOT NULL DEFAULT 0;
ALTER TABLE mpesa_requests ADD COLUMN IF NOT EXISTS note text;
