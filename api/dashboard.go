package main

import (
	_ "embed"
	"net/http"
)

//go:embed admin.html
var adminPage []byte

func adminDashboard(w http.ResponseWriter, _ *http.Request) {
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	w.Write(adminPage)
}

//go:embed dashboard.html
var dashboardPage []byte

// owed is what the customer still has to pay. Declined and cancelled plans owe nothing.
func owed(status string, total, paid int64) int64 {
	if status == "declined" || status == "cancelled" {
		return 0
	}
	return total - paid
}

// merchantPlans lists this merchant's latest plans.
func merchantPlans(w http.ResponseWriter, _ *http.Request, merchantID int64) {
	rows, err := db.Query(`SELECT id, phone, price, paid, total, status, to_char(consented_at, 'YYYY-MM-DD'),
		status = 'active' AND paid < (SELECT coalesce(sum(amount),0) FROM instalments i WHERE i.plan_id = plans.id AND i.due < current_date)
		FROM plans WHERE merchant_id = $1 ORDER BY consented_at DESC LIMIT 100`, merchantID)
	if err != nil {
		fail(w, 500, "database error")
		return
	}
	defer rows.Close()
	list := []map[string]any{}
	for rows.Next() {
		var id, phone, status, date string
		var price, paid, total int64
		var overdue bool
		if err := rows.Scan(&id, &phone, &price, &paid, &total, &status, &date, &overdue); err != nil {
			fail(w, 500, "database error")
			return
		}
		list = append(list, map[string]any{"id": id, "phone": phone, "price": price, "balance": owed(status, total, paid), "status": status, "date": date, "overdue": overdue})
	}
	if rows.Err() != nil {
		fail(w, 500, "database error")
		return
	}
	reply(w, 200, list)
}

func dashboard(w http.ResponseWriter, _ *http.Request) {
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	w.Write(dashboardPage)
}
