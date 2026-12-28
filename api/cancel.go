package main

import (
	"database/sql"
	"net/http"
)

// cancelPending lets a merchant withdraw its own application before the lender decides.
func cancelPending(w http.ResponseWriter, r *http.Request, merchantID int64) {
	res, err := db.Exec(`UPDATE plans SET status = 'cancelled' WHERE id = $1 AND merchant_id = $2 AND status = 'pending_partner'`, r.PathValue("id"), merchantID)
	if err != nil {
		fail(w, 500, "database error")
		return
	}
	if n, _ := res.RowsAffected(); n != 1 {
		fail(w, 409, "no pending plan")
		return
	}
	reply(w, 200, map[string]string{"status": "cancelled"})
}

// cancelActive is for the lender, after goods are returned. The lender refunds the money.
func cancelActive(w http.ResponseWriter, r *http.Request) {
	var paid int64
	err := db.QueryRow(`UPDATE plans SET status = 'cancelled' WHERE id = $1 AND status IN ('active','completed') RETURNING paid`, r.PathValue("id")).Scan(&paid)
	switch {
	case err == sql.ErrNoRows:
		fail(w, 409, "no approved plan")
	case err != nil:
		fail(w, 500, "database error")
	default:
		reply(w, 200, map[string]any{"status": "cancelled", "refund_due": paid})
	}
}
