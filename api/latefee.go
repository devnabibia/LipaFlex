package main

import "log"

const lateFeeBps = 1000 // 10% of the overdue instalment, charged once

// applyLateFees adds the fee to each unpaid instalment whose due date has passed in Kenya.
// One statement keeps the instalment amounts and plan totals in step.
func applyLateFees() {
	_, err := db.Exec(`WITH due AS (
		SELECT n.plan_id, n.number, p.paid, p.late_fee_bps,
			sum(n.amount) OVER (PARTITION BY n.plan_id ORDER BY n.number) AS covered
		FROM instalments n JOIN plans p ON p.id = n.plan_id WHERE p.status = 'active' AND p.late_fee_bps > 0),
	charged AS (
		UPDATE instalments i SET late_fee = i.amount * d.late_fee_bps / 10000, amount = i.amount + i.amount * d.late_fee_bps / 10000
		FROM due d WHERE i.plan_id = d.plan_id AND i.number = d.number AND i.late_fee = 0 AND d.paid < d.covered
			AND i.due < (now() AT TIME ZONE 'Africa/Nairobi')::date
		RETURNING i.plan_id, i.late_fee)
	UPDATE plans p SET total = p.total + c.fee
	FROM (SELECT plan_id, sum(late_fee) AS fee FROM charged GROUP BY plan_id) c WHERE p.id = c.plan_id`)
	if err != nil {
		log.Print("late fees: ", err)
	}
}
