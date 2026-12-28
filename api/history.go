package main

import (
	"encoding/json"
	"net/http"
)

// reissueLink replaces a lost customer link. The old one stops working.
func reissueLink(w http.ResponseWriter, r *http.Request, merchantID int64) {
	token := randomHex(32)
	res, err := db.Exec(`UPDATE goals SET token_hash = $3 WHERE id = $1 AND merchant_id = $2 AND status <> 'collected'`,
		r.PathValue("id"), merchantID, hash(token))
	if err != nil {
		fail(w, 500, "database error")
		return
	}
	if n, _ := res.RowsAffected(); n != 1 {
		fail(w, 409, "no open plan")
		return
	}
	reply(w, 200, map[string]string{"url": "/save?token=" + token})
}

// markRefunded is reported by the payment partner after it returns the money.
func markRefunded(w http.ResponseWriter, r *http.Request) {
	var in struct {
		Ref string `json:"ref"`
	}
	if json.NewDecoder(r.Body).Decode(&in) != nil || in.Ref == "" {
		fail(w, 400, "ref required")
		return
	}
	id := r.PathValue("id")
	res, err := db.Exec(`UPDATE goals SET refund_ref = $2 WHERE id = $1 AND status = 'cancelled' AND saved > 0
		AND (refund_ref IS NULL OR refund_ref = $2)`, id, in.Ref)
	if err != nil {
		fail(w, 409, "ref already used")
		return
	}
	changed(w, res, nil, "refunded")
}

// goalHistory shows the customer each confirmed payment.
func goalHistory(w http.ResponseWriter, r *http.Request) {
	rows, err := db.Query(`SELECT to_char(d.at, 'YYYY-MM-DD'), d.amount FROM goal_deposits d JOIN goals g ON g.id = d.goal_id
		WHERE g.token_hash = $1 ORDER BY d.at`, hash(r.PathValue("token")))
	if err != nil {
		fail(w, 500, "database error")
		return
	}
	defer rows.Close()
	list := []map[string]any{}
	for rows.Next() {
		var date string
		var amount int64
		if rows.Scan(&date, &amount) != nil {
			fail(w, 500, "database error")
			return
		}
		list = append(list, map[string]any{"date": date, "amount": amount})
	}
	if rows.Err() != nil {
		fail(w, 500, "database error")
		return
	}
	reply(w, 200, list)
}
