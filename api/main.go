package main

import (
	"bytes"
	"context"
	"cmp"
	"crypto/rand"
	"crypto/sha256"
	"crypto/subtle"
	"database/sql"
	_ "embed"
	"encoding/hex"
	"encoding/json"
	"log"
	"net/http"
	"os"
	"regexp"
	"time"

	_ "github.com/lib/pq"
)

const commissionBps = 300 // 3% merchant commission

type Instalment struct {
	Number int    `json:"number"`
	Due    string `json:"due"`
	Amount int64  `json:"amount"`
}

type Plan struct {
	ID          string        `json:"id"`
	Phone       string        `json:"phone"`
	Price       int64         `json:"price"`
	Status      string        `json:"status"`
	Paid        int64         `json:"paid"`
	Total       int64         `json:"total"`
	Instalments []*Instalment `json:"instalments"`
}

//go:embed schema.sql
var schema string

var phoneRe = regexp.MustCompile(`^254[0-9]{9}$`)

//go:embed index.html
var page []byte

//go:embed home.html
var homePage []byte

//go:embed help.html
var helpPage []byte

//go:embed verify.html
var verifyPage []byte

//go:embed reset.html
var resetPage []byte

var db *sql.DB

func hash(key string) string {
	h := sha256.Sum256([]byte(key))
	return hex.EncodeToString(h[:])
}

func reply(w http.ResponseWriter, code int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(code)
	json.NewEncoder(w).Encode(v)
}

func fail(w http.ResponseWriter, code int, msg string) {
	reply(w, code, map[string]string{"error": msg})
}

func auth(env string, next http.HandlerFunc) http.HandlerFunc {
	key := os.Getenv(env)
	if key == "" {
		log.Fatalf("set %s", env)
	}
	return func(w http.ResponseWriter, r *http.Request) {
		if subtle.ConstantTimeCompare([]byte(r.Header.Get("X-API-Key")), []byte(key)) != 1 {
			fail(w, 401, "unauthorised")
			return
		}
		r.Body = http.MaxBytesReader(w, r.Body, 4096)
		next(w, r)
	}
}

// createMerchant returns the API key once; only its hash is stored.
func createMerchant(w http.ResponseWriter, r *http.Request) {
	var in struct {
		Name string `json:"name"`
	}
	if json.NewDecoder(r.Body).Decode(&in) != nil || in.Name == "" {
		fail(w, 400, "name required")
		return
	}
	b := make([]byte, 24)
	rand.Read(b)
	key := hex.EncodeToString(b)
	if _, err := db.Exec(`INSERT INTO merchants (name, key_hash) VALUES ($1, $2)`, in.Name, hash(key)); err != nil {
		fail(w, 500, "database error")
		return
	}
	reply(w, 201, map[string]string{"name": in.Name, "api_key": key})
}

func merchant(next func(http.ResponseWriter, *http.Request, int64)) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		var id int64
		var err error
		if key := r.Header.Get("X-API-Key"); key != "" {
			err = db.QueryRow(`SELECT id FROM merchants WHERE key_hash = $1 AND status = 'active'`, hash(key)).Scan(&id)
		} else if c, cerr := r.Cookie(sessionCookie); cerr == nil {
			if r.Method != http.MethodGet && !sameOrigin(r) {
				fail(w, 403, "cross-site request refused")
				return
			}
			err = db.QueryRow(`SELECT m.id FROM merchant_sessions s JOIN merchants m ON m.id = s.merchant_id
				WHERE s.token_hash = $1 AND s.expires_at > now() AND m.status = 'active'`, hash(c.Value)).Scan(&id)
		} else {
			err = sql.ErrNoRows
		}
		if err != nil {
			fail(w, 401, "unauthorised")
			return
		}
		r.Body = http.MaxBytesReader(w, r.Body, 4096)
		next(w, r, id)
	}
}

func checkout(w http.ResponseWriter, r *http.Request, merchantID int64) {
	var in struct {
		Phone       string `json:"phone"`
		Price       int64  `json:"price"`
		Months      int    `json:"months"`
		Income      int64  `json:"income"`
		Obligations int64  `json:"obligations"`
		Consent     bool   `json:"consent"`
		Accepted    int64  `json:"accepted_total"`
	}
	if json.NewDecoder(r.Body).Decode(&in) != nil {
		fail(w, 400, "invalid application")
		return
	}
	if session, ok := checkoutSessionFromRequest(r); ok {
		in.Price, in.Months = session.Price, session.Months
	}
	if !phoneRe.MatchString(in.Phone) || !in.Consent {
		fail(w, 400, "a 254 phone number and customer consent are required")
		return
	}
	body, _ := json.Marshal(map[string]any{"price": in.Price, "months": in.Months, "fee_bps": 500,
		"income": in.Income, "obligations": in.Obligations, "start": time.Now().Format(time.DateOnly)})
	client := http.Client{Timeout: 5 * time.Second}
	res, err := client.Post("http://127.0.0.1:8081/quote", "application/json", bytes.NewReader(body))
	if err != nil {
		fail(w, 502, "engine unavailable")
		return
	}
	defer res.Body.Close()
	var q struct {
		Approved    bool          `json:"approved"`
		Total       int64         `json:"total"`
		Instalments []*Instalment `json:"instalments"`
	}
	if res.StatusCode != 200 || json.NewDecoder(res.Body).Decode(&q) != nil {
		fail(w, 400, "quote rejected")
		return
	}
	if in.Accepted != q.Total {
		fail(w, 409, "show the customer the total cost and get acceptance first")
		return
	}
	if !q.Approved {
		fail(w, 422, "not affordable")
		return
	}
	p := &Plan{Phone: in.Phone, Price: in.Price, Status: "pending_partner", Total: q.Total, Instalments: q.Instalments}
	tx, err := db.Begin()
	if err != nil {
		fail(w, 500, "database error")
		return
	}
	defer tx.Rollback()
	err = tx.QueryRow(`INSERT INTO plans (merchant_id, phone, price, total, late_fee_bps) VALUES ($1,$2,$3,$4,$5) RETURNING id`,
		merchantID, p.Phone, p.Price, p.Total, lateFeeBps).Scan(&p.ID)
	for _, i := range p.Instalments {
		if err == nil {
			_, err = tx.Exec(`INSERT INTO instalments (plan_id, number, due, amount) VALUES ($1,$2,$3,$4)`, p.ID, i.Number, i.Due, i.Amount)
		}
	}
	if err != nil || tx.Commit() != nil {
		fail(w, 500, "database error")
		return
	}
	reply(w, 201, p)
}

// quote shows the cost before the customer applies. Nothing is saved.
func quote(w http.ResponseWriter, r *http.Request, _ int64) {
	var in struct {
		Price  int64 `json:"price"`
		Months int   `json:"months"`
	}
	if json.NewDecoder(r.Body).Decode(&in) != nil {
		fail(w, 400, "price and months required")
		return
	}
	body, _ := json.Marshal(map[string]any{"price": in.Price, "months": in.Months, "fee_bps": 500,
		"income": 0, "obligations": 0, "start": time.Now().Format(time.DateOnly)})
	client := http.Client{Timeout: 5 * time.Second}
	res, err := client.Post("http://127.0.0.1:8081/quote", "application/json", bytes.NewReader(body))
	if err != nil {
		fail(w, 502, "engine unavailable")
		return
	}
	defer res.Body.Close()
	var q struct {
		Total       int64         `json:"total"`
		Instalments []*Instalment `json:"instalments"`
	}
	if res.StatusCode != 200 || json.NewDecoder(res.Body).Decode(&q) != nil {
		fail(w, 400, "check the price and months")
		return
	}
	reply(w, 200, map[string]any{"price": in.Price, "fee": q.Total - in.Price, "total": q.Total, "instalments": q.Instalments})
}

// activate is called by the credit partner once it approves the loan.
func activate(w http.ResponseWriter, r *http.Request) {
	res, err := db.Exec(`UPDATE plans SET status = 'active' WHERE id = $1 AND status = 'pending_partner'`, r.PathValue("id"))
	if err != nil {
		fail(w, 500, "database error")
		return
	}
	if n, _ := res.RowsAffected(); n != 1 {
		fail(w, 409, "no pending plan")
		return
	}
	reply(w, 200, map[string]string{"status": "active"})
}

// decline is called by the credit partner when it rejects an application.
func decline(w http.ResponseWriter, r *http.Request) {
	res, err := db.Exec(`UPDATE plans SET status = 'declined' WHERE id = $1 AND status = 'pending_partner'`, r.PathValue("id"))
	if err != nil {
		fail(w, 500, "database error")
		return
	}
	if n, _ := res.RowsAffected(); n != 1 {
		fail(w, 409, "no pending plan")
		return
	}
	reply(w, 200, map[string]string{"status": "declined"})
}

// pending lists the applications waiting for the partner's decision.
func pending(w http.ResponseWriter, _ *http.Request) {
	rows, err := db.Query(`SELECT id, phone, price, total FROM plans WHERE status = 'pending_partner' ORDER BY id LIMIT 100`)
	if err != nil {
		fail(w, 500, "database error")
		return
	}
	defer rows.Close()
	list := []map[string]any{}
	for rows.Next() {
		var id, phone string
		var price, total int64
		if err := rows.Scan(&id, &phone, &price, &total); err != nil {
			fail(w, 500, "database error")
			return
		}
		list = append(list, map[string]any{"id": id, "phone": phone, "price": price, "total": total})
	}
	if rows.Err() != nil {
		fail(w, 500, "database error")
		return
	}
	reply(w, 200, list)
}

// payment is reported by the credit partner after it confirms the money.
func payment(w http.ResponseWriter, r *http.Request) {
	var in struct {
		Ref    string `json:"ref"`
		Amount int64  `json:"amount"`
	}
	if json.NewDecoder(r.Body).Decode(&in) != nil || in.Ref == "" || in.Amount <= 0 {
		fail(w, 400, "ref and amount required")
		return
	}
	id := r.PathValue("id")
	tx, err := db.Begin()
	if err != nil {
		fail(w, 500, "database error")
		return
	}
	defer tx.Rollback()
	var total, paid int64
	var status, oldPlan string
	var oldAmount int64
	// The row lock serialises payments on one plan.
	if tx.QueryRow(`SELECT total, paid, status FROM plans WHERE id = $1 FOR UPDATE`, id).Scan(&total, &paid, &status) != nil {
		fail(w, 404, "no such plan")
		return
	}
	err = tx.QueryRow(`SELECT plan_id, amount FROM payments WHERE ref = $1`, in.Ref).Scan(&oldPlan, &oldAmount)
	switch {
	case err == nil && oldPlan == id && oldAmount == in.Amount:
		reply(w, 200, map[string]int64{"balance": total - paid})
		return
	case err == nil:
		fail(w, 409, "ref already used")
		return
	case err != sql.ErrNoRows:
		fail(w, 500, "database error")
		return
	case status != "active" || in.Amount > total-paid:
		fail(w, 409, "plan not active or overpayment")
		return
	}
	_, err = tx.Exec(`INSERT INTO payments VALUES ($1,$2,$3)`, in.Ref, id, in.Amount)
	if err == nil {
		_, err = tx.Exec(`UPDATE plans SET paid = paid + $2, status = CASE WHEN paid + $2 = total THEN 'completed' ELSE status END WHERE id = $1`, id, in.Amount)
	}
	if err != nil || tx.Commit() != nil {
		fail(w, 500, "database error")
		return
	}
	reply(w, 200, map[string]int64{"balance": total - paid - in.Amount})
}

// settlements reports what the partner owes this merchant.
func settlements(w http.ResponseWriter, _ *http.Request, merchantID int64) {
	var count, gross, fee int64
	err := db.QueryRow(`SELECT count(*), coalesce(sum(price),0), coalesce(sum(price*$2/10000),0)
		FROM plans WHERE merchant_id = $1 AND status IN ('active','completed')`, merchantID, commissionBps).Scan(&count, &gross, &fee)
	if err != nil {
		fail(w, 500, "database error")
		return
	}
	var sGross, sFee int64
	if db.QueryRow(`SELECT coalesce(sum(price),0), coalesce(sum(price*$2/10000),0) FROM goals
		WHERE merchant_id = $1 AND status = 'collected'`, merchantID, commissionBps).Scan(&sGross, &sFee) != nil {
		fail(w, 500, "database error")
		return
	}
	reply(w, 200, map[string]int64{"plans": count, "gross": gross, "commission": fee, "net": gross - fee,
		"savings_gross": sGross, "savings_commission": sFee, "savings_net": sGross - sFee})
}

func purgeSessions() {
	if _, err := db.Exec(`DELETE FROM merchant_sessions WHERE expires_at <= now()`); err != nil {
		log.Print("sessions: ", err)
	}
}

// remind logs reminders (at most once a day); plug an SMS provider in here.
func remind(now time.Time) {
	rows, err := db.Query(`UPDATE instalments i SET reminded = $1::date FROM (
		SELECT n.plan_id, n.number, p.paid, sum(n.amount) OVER (PARTITION BY n.plan_id ORDER BY n.number) AS covered
		FROM instalments n JOIN plans p ON p.id = n.plan_id WHERE p.status = 'active') x
		WHERE i.plan_id = x.plan_id AND i.number = x.number AND x.paid < x.covered
		AND i.due <= $1::date + 3 AND i.reminded IS DISTINCT FROM $1::date
		RETURNING i.plan_id, i.number`, now.Format(time.DateOnly))
	if err != nil {
		log.Print("reminders: ", err)
		return
	}
	defer rows.Close()
	for rows.Next() {
		var id string
		var n int
		if rows.Scan(&id, &n) == nil {
			log.Printf("REMINDER plan=%s instalment=%d", id, n)
		}
	}
}

func main() {
	databaseURL := os.Getenv("DATABASE_URL")
	if databaseURL == "" {
		log.Fatal("DATABASE_URL must be set")
	}

	var err error
	if db, err = sql.Open("postgres", databaseURL); err != nil {
		log.Fatal(err)
	}
	// Keep the pool small for managed PostgreSQL services and serverless
	// connection poolers such as Neon.
	db.SetMaxOpenConns(5)
	db.SetMaxIdleConns(2)
	db.SetConnMaxLifetime(30 * time.Minute)
	db.SetConnMaxIdleTime(5 * time.Minute)

	connectCtx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	if err = db.PingContext(connectCtx); err != nil {
		log.Fatalf("connect to PostgreSQL: %v", err)
	}
	if _, err = db.Exec(schema); err != nil {
		log.Fatalf("initialise PostgreSQL schema: %v", err)
	}
	go func() {
		purgeSessions()
		applyLateFees()
		remind(time.Now())
		for now := range time.Tick(time.Hour) {
			purgeSessions()
			applyLateFees()
			remind(now)
		}
	}()
	http.HandleFunc("GET /checkout", func(w http.ResponseWriter, _ *http.Request) {
		w.Header().Set("Content-Type", "text/html; charset=utf-8")
		w.Write(page)
	})
	http.HandleFunc("GET /{$}", func(w http.ResponseWriter, _ *http.Request) {
		w.Header().Set("Content-Type", "text/html; charset=utf-8")
		w.Write(homePage)
	})
	http.HandleFunc("GET /help", func(w http.ResponseWriter, _ *http.Request) {
		w.Header().Set("Content-Type", "text/html; charset=utf-8")
		w.Write(helpPage)
	})
	http.HandleFunc("GET /health", func(w http.ResponseWriter, _ *http.Request) {
		if db.Ping() != nil {
			fail(w, 503, "database unavailable")
			return
		}
		reply(w, 200, map[string]string{"status": "ok"})
	})
	http.HandleFunc("POST /merchants", auth("ADMIN_KEY", createMerchant))
	http.HandleFunc("POST /auth/register", public(register))
	http.HandleFunc("GET /verify-email", func(w http.ResponseWriter, _ *http.Request) { w.Header().Set("Content-Type","text/html; charset=utf-8"); w.Write(verifyPage) })
	http.HandleFunc("GET /reset-password", func(w http.ResponseWriter, _ *http.Request) { w.Header().Set("Content-Type","text/html; charset=utf-8"); w.Write(resetPage) })
	http.HandleFunc("POST /auth/verify", public(verifyEmail))
	http.HandleFunc("POST /auth/resend-verification", public(resendVerification))
	http.HandleFunc("POST /auth/forgot-password", public(forgotPassword))
	http.HandleFunc("POST /auth/reset-password", public(resetPassword))
	http.HandleFunc("POST /auth/login", public(login))
	http.HandleFunc("POST /auth/logout", public(logout))
	http.HandleFunc("GET /auth/me", merchant(me))
	http.HandleFunc("POST /auth/credentials", merchant(addCredentials))
	http.HandleFunc("POST /auth/password", merchant(changePassword))
	http.HandleFunc("POST /auth/api-key", merchant(rotateKey))
	http.HandleFunc("GET /admin/merchants", auth("ADMIN_KEY", listMerchants))
	http.HandleFunc("POST /admin/merchants/{id}/approve", auth("ADMIN_KEY", setStatus("active")))
	http.HandleFunc("POST /admin/merchants/{id}/suspend", auth("ADMIN_KEY", setStatus("suspended")))
	http.HandleFunc("GET /save", func(w http.ResponseWriter, _ *http.Request) {
		w.Header().Set("Content-Type", "text/html; charset=utf-8")
		w.Write(savePage)
	})
	http.HandleFunc("GET /saving/{token}", getGoal)
	http.HandleFunc("POST /saving/{token}/accept", public(acceptGoal))
	http.HandleFunc("POST /saving/{token}/cancel", public(cancelGoalByCustomer))
	http.HandleFunc("GET /saving/{token}/payments", goalHistory)
	http.HandleFunc("POST /goals/{id}/link", merchant(reissueLink))
	http.HandleFunc("POST /goals/{id}/refunded", auth("PARTNER_KEY", markRefunded))
	http.HandleFunc("GET /goals", merchant(merchantGoals))
	http.HandleFunc("POST /goals", merchant(createGoal))
	http.HandleFunc("POST /goals/{id}/collect", merchant(collectGoal))
	http.HandleFunc("POST /goals/{id}/cancel", merchant(cancelGoal))
	http.HandleFunc("POST /goals/{id}/deposits", auth("PARTNER_KEY", deposit))
	http.HandleFunc("GET /goals/refunds", auth("PARTNER_KEY", refunds))
	http.HandleFunc("POST /checkout-links", merchant(createCheckoutLink))
	http.HandleFunc("GET /checkout-sessions/{token}", getCheckoutSession)
	http.HandleFunc("POST /checkout-sessions/{token}/quotes", checkoutSession(quote))
	http.HandleFunc("POST /checkout-sessions/{token}/applications", checkoutSession(checkout))
	http.HandleFunc("GET /dashboard", dashboard)
	http.HandleFunc("GET /admin", adminDashboard)
	http.HandleFunc("GET /plans", merchant(merchantPlans))
	http.HandleFunc("POST /plans/{id}/cancel", merchant(cancelPending))
	http.HandleFunc("POST /plans/{id}/refund", auth("PARTNER_KEY", cancelActive))
	http.HandleFunc("POST /quotes", merchant(quote))
	http.HandleFunc("POST /checkouts", merchant(checkout))
	http.HandleFunc("GET /settlements", merchant(settlements))
	http.HandleFunc("GET /plans/pending", auth("PARTNER_KEY", pending))
	http.HandleFunc("POST /plans/{id}/decline", auth("PARTNER_KEY", decline))
	http.HandleFunc("POST /plans/{id}/activate", auth("PARTNER_KEY", activate))
	http.HandleFunc("POST /plans/{id}/payments", auth("PARTNER_KEY", payment))
	srv := &http.Server{Addr: cmp.Or(os.Getenv("LISTEN_ADDR"), "0.0.0.0:8080"),
		ReadTimeout: 10 * time.Second, WriteTimeout: 20 * time.Second, IdleTimeout: time.Minute}
	srv.Handler = guard(http.DefaultServeMux)
	log.Fatal(srv.ListenAndServe())
}
