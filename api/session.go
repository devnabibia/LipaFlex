package main

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"net/http"
	"time"
)

type checkoutSessionData struct {
	Price  int64
	Months int
}

type checkoutSessionContextKey struct{}

func withCheckoutSession(r *http.Request, data checkoutSessionData) context.Context {
	return context.WithValue(r.Context(), checkoutSessionContextKey{}, data)
}

func checkoutSessionFromRequest(r *http.Request) (checkoutSessionData, bool) {
	value, ok := r.Context().Value(checkoutSessionContextKey{}).(checkoutSessionData)
	return value, ok
}

// createCheckoutLink issues a short-lived, opaque public checkout URL for one merchant purchase.
func createCheckoutLink(w http.ResponseWriter, r *http.Request, merchantID int64) {
	var in struct {
		Price  int64 `json:"price"`
		Months int   `json:"months"`
	}
	if json.NewDecoder(r.Body).Decode(&in) != nil || in.Price <= 0 || in.Price > 1_000_000_000 || in.Months < 1 || in.Months > 12 {
		fail(w, 400, "valid purchase amount and repayment period are required")
		return
	}
	raw := make([]byte, 32)
	if _, err := rand.Read(raw); err != nil {
		fail(w, 500, "could not create checkout link")
		return
	}
	token := hex.EncodeToString(raw)
	_, err := db.Exec(`INSERT INTO checkout_sessions (merchant_id, token_hash, price, months, expires_at)
		VALUES ($1,$2,$3,$4,now() + interval '24 hours')`, merchantID, hash(token), in.Price, in.Months)
	if err != nil {
		fail(w, 500, "could not create checkout link")
		return
	}
	reply(w, 201, map[string]any{
		"url": "/checkout?token=" + token,
		"expires_in_hours": 24,
	})
}

// getCheckoutSession exposes only the merchant name and fixed purchase terms.
func getCheckoutSession(w http.ResponseWriter, r *http.Request) {
	token := r.PathValue("token")
	var out struct {
		Merchant string    `json:"merchant"`
		Price    int64     `json:"price"`
		Months   int       `json:"months"`
		Expires  time.Time `json:"expires_at"`
	}
	err := db.QueryRow(`SELECT m.name, s.price, s.months, s.expires_at
		FROM checkout_sessions s JOIN merchants m ON m.id = s.merchant_id
		WHERE s.token_hash = $1 AND s.expires_at > now() AND m.status = 'active'`, hash(token)).
		Scan(&out.Merchant, &out.Price, &out.Months, &out.Expires)
	if err != nil {
		fail(w, 404, "checkout link not found or expired")
		return
	}
	reply(w, 200, out)
}

// checkoutSession authenticates a public checkout link without exposing a merchant API key.
func checkoutSession(next func(http.ResponseWriter, *http.Request, int64)) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		// Public checkout POSTs must have the same strict body cap as authenticated routes.
		r.Body = http.MaxBytesReader(w, r.Body, 4096)
		token := r.PathValue("token")
		var merchantID int64
		var price int64
		var months int
		err := db.QueryRow(`SELECT s.merchant_id, s.price, s.months FROM checkout_sessions s JOIN merchants m ON m.id = s.merchant_id
			WHERE s.token_hash = $1 AND s.expires_at > now() AND m.status = 'active'`, hash(token)).
			Scan(&merchantID, &price, &months)
		if err != nil {
			fail(w, 404, "checkout link not found or expired")
			return
		}
		data := checkoutSessionData{Price: price, Months: months}
		r = r.WithContext(withCheckoutSession(r, data))
		next(w, r, merchantID)
	}
}
