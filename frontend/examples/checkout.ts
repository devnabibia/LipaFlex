// Server-side demo of a merchant integration. Never ship MERCHANT_KEY to a browser.
// Run with: MERCHANT_KEY=... npx tsx examples/checkout.ts
import type { Application } from "../src/types";

const res = await fetch("http://127.0.0.1:8080/checkouts", {
  method: "POST",
  headers: { "Content-Type": "application/json", "X-API-Key": process.env.MERCHANT_KEY ?? "" },
  // A KES 30,000 fridge over 3 months (amounts in cents).
  body: JSON.stringify({ phone: "254700000000", price: 3_000_000, months: 3, income: 6_000_000, obligations: 0, consent: true, accepted_total: 3_150_000 }),
});
const data = await res.json();
if (!res.ok) throw new Error(data.error);
const plan = data as Application;
console.log(plan.id, plan.status);
for (const i of plan.instalments) console.log(i.due, "KES", (i.amount / 100).toFixed(2));
