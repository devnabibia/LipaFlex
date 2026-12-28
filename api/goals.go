package main

// Save-to-buy: the customer pays towards an item and collects it once fully paid. No credit involved.

import (
	"crypto/rand"
	"crypto/subtle"
	"database/sql"
	_ "embed"
	"encoding/json"
	"fmt"
	"math/big"
	"net/http"
	"strings"
)

//go:embed save.html
var savePage []byte

const maxCodeTries = 5

func createGoal(w http.ResponseWriter, r *http.Request, merchantID int64) {
	var in struct {
		Phone string `json:"phone"`
		Item  string `json:"item"`
		Price int64  `json:"price"`
	}
	ok := json.NewDecoder(r.Body).Decode(&in) == nil
	in.Item = strings.TrimSpace(in.Item)
	if !ok || !phoneRe.MatchString(in.Phone) || in.Item == "" || len(in.Item) > 120 || in.Price <= 0 || in.Price > 1_000_000_000 {
		fail(w, 400, "a 254 phone number, item and price are required")
		return
	}
	n, err := rand.Int(rand.Reader, big.NewInt(1_000_000))
	if err != nil {
		fail(w, 500, "could not create plan")
		return
	}
	token := randomHex(32)
	var id string
	if db.QueryRow(`INSERT INTO goals (merchant_id, token_hash, phone, item, price, code)
		VALUES ($1,$2,$3,$4,$5,$6) RETURNING id`, merchantID, hash(token), in.Phone, in.Item, in.Price, fmt.Sprintf("%06d", n)).Scan(&id) != nil {
		fail(w, 500, "database error")
		return
	}
	reply(w, 201, map[string]string{"id": id, "url": "/save?token=" + token})
}

// getGoal is the customer's view. The collection code appears only once fully paid.
func getGoal(w http.ResponseWriter, r *http.Request) {
	var id, shop, item, status, code string
	var price, saved int64
	if db.QueryRow(`SELECT g.id, m.name, g.item, g.status, g.code, g.price, g.saved FROM goals g
		JOIN merchants m ON m.id = g.merchant_id WHERE g.token_hash = $1`, hash(r.PathValue("token"))).
		Scan(&id, &shop, &item, &status, &code, &price, &saved) != nil {
		fail(w, 404, "savings plan not found")
		return
	}
	if status != "ready" {
		code = ""
	}
	reply(w, 200, map[string]any{"id": id, "merchant": shop, "item": item, "status": status, "price": price, "saved": saved, "code": code})
}

func acceptGoal(w http.ResponseWriter, r *http.Request) {
	res, err := db.Exec(`UPDATE goals g SET status = 'saving' FROM merchants m WHERE m.id = g.merchant_id AND m.status = 'active'
		AND g.token_hash = $1 AND g.status = 'invited'`, hash(r.PathValue("token")))
	changed(w, res, err, "saving")
}

// cancelGoalByCustomer stops the plan. Whatever was saved is then due back.
func cancelGoalByCustomer(w http.ResponseWriter, r *http.Request) {
	res, err := db.Exec(`UPDATE goals SET status = 'cancelled' WHERE token_hash = $1 AND status IN ('invited','saving','ready')`, hash(r.PathValue("token")))
	changed(w, res, err, "cancelled")
}

func cancelGoal(w http.ResponseWriter, r *http.Request, merchantID int64) {
	res, err := db.Exec(`UPDATE goals SET status = 'cancelled' WHERE id = $1 AND merchant_id = $2 AND status IN ('invited','saving','ready')`,
		r.PathValue("id"), merchantID)
	changed(w, res, err, "cancelled")
}

func changed(w http.ResponseWriter, res sql.Result, err error, status string) {
	if err != nil {
		fail(w, 500, "database error")
		return
	}
	if n, _ := res.RowsAffected(); n != 1 {
		fail(w, 409, "this plan cannot be changed")
		return
	}
	reply(w, 200, map[string]string{"status": status})
}

// deposit is reported by the payment partner after it confirms the money.
func deposit(w http.ResponseWriter, r *http.Request) {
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
	var price, saved, oldAmount int64
	var status, oldGoal string
	// The row lock serialises deposits on one plan.
	if tx.QueryRow(`SELECT price, saved, status FROM goals WHERE id = $1 FOR UPDATE`, id).Scan(&price, &saved, &status) != nil {
		fail(w, 404, "no such plan")
		return
	}
	err = tx.QueryRow(`SELECT goal_id, amount FROM goal_deposits WHERE ref = $1`, in.Ref).Scan(&oldGoal, &oldAmount)
	switch {
	case err == nil && oldGoal == id && oldAmount == in.Amount:
		reply(w, 200, map[string]int64{"remaining": price - saved})
		return
	case err == nil:
		fail(w, 409, "ref already used")
		return
	case err != sql.ErrNoRows:
		fail(w, 500, "database error")
		return
	case status != "saving" || in.Amount > price-saved:
		fail(w, 409, "plan not open or overpayment")
		return
	}
	_, err = tx.Exec(`INSERT INTO goal_deposits (ref, goal_id, amount) VALUES ($1,$2,$3)`, in.Ref, id, in.Amount)
	if err == nil {
		_, err = tx.Exec(`UPDATE goals SET saved = saved + $2, status = CASE WHEN saved + $2 = price THEN 'ready' ELSE status END WHERE id = $1`, id, in.Amount)
	}
	if err != nil || tx.Commit() != nil {
		fail(w, 500, "database error")
		return
	}
	reply(w, 200, map[string]int64{"remaining": price - saved - in.Amount})
}

// collectGoal releases the item when the customer's code matches. Five wrong codes lock it.
func collectGoal(w http.ResponseWriter, r *http.Request, merchantID int64) {
	var in struct {
		Code string `json:"code"`
	}
	if json.NewDecoder(r.Body).Decode(&in) != nil {
		fail(w, 400, "code required")
		return
	}
	id := r.PathValue("id")
	var code string
	// Counting the attempt first stops parallel guessing.
	if db.QueryRow(`UPDATE goals SET tries = tries + 1 WHERE id = $1 AND merchant_id = $2 AND status = 'ready' AND tries < $3 RETURNING code`,
		id, merchantID, maxCodeTries).Scan(&code) != nil {
		fail(w, 409, "plan is not ready, or is locked after too many wrong codes")
		return
	}
	if subtle.ConstantTimeCompare([]byte(code), []byte(in.Code)) != 1 {
		fail(w, 403, "wrong collection code")
		return
	}
	res, err := db.Exec(`UPDATE goals SET status = 'collected' WHERE id = $1 AND status = 'ready'`, id)
	changed(w, res, err, "collected")
}

func listGoals(w http.ResponseWriter, query string, args ...any) {
	rows, err := db.Query(query, args...)
	if err != nil {
		fail(w, 500, "database error")
		return
	}
	defer rows.Close()
	list := []map[string]any{}
	for rows.Next() {
		var id, phone, item, status string
		var price, saved int64
		if rows.Scan(&id, &phone, &item, &status, &price, &saved) != nil {
			fail(w, 500, "database error")
			return
		}
		list = append(list, map[string]any{"id": id, "phone": phone, "item": item, "status": status, "price": price, "saved": saved})
	}
	if rows.Err() != nil {
		fail(w, 500, "database error")
		return
	}
	reply(w, 200, list)
}

func merchantGoals(w http.ResponseWriter, _ *http.Request, merchantID int64) {
	listGoals(w, `SELECT id, phone, item, status, price, saved FROM goals WHERE merchant_id = $1 ORDER BY created_at DESC LIMIT 100`, merchantID)
}

// refunds lists cancelled plans with money to return.
func refunds(w http.ResponseWriter, _ *http.Request) {
	listGoals(w, `SELECT id, phone, item, status, price, saved FROM goals WHERE status = 'cancelled' AND saved > 0 AND refund_ref IS NULL ORDER BY created_at LIMIT 200`)
}
