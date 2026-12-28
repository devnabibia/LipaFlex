type Plan = { id: string; status: string; total: number; instalments: { due: string; amount: number }[] };

export async function checkout(input: {
  phone: string; price: number; months: number; income: number; obligations: number; consent: boolean; accepted_total: number;
}): Promise<Plan> {
  const res = await fetch("http://127.0.0.1:8080/checkouts", {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-API-Key": process.env.MERCHANT_KEY ?? "" },
    body: JSON.stringify(input),
  });
  const data = await res.json();
  if (!res.ok) throw new Error(data.error);
  return data;
}

// Demo: a KES 30,000 fridge over 3 months (amounts in cents).
const plan = await checkout({ phone: "254700000000", price: 3_000_000, months: 3, income: 6_000_000, obligations: 0, consent: true, accepted_total: 3_150_000 });
console.log(plan.id, plan.status);
for (const i of plan.instalments) console.log(i.due, "KES", (i.amount / 100).toFixed(2));
