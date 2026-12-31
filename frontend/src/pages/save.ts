import { post, request } from "../api";
import { $, el, kes, message } from "../dom";
import type { CustomerGoal, GoalStatus } from "../types";

const base = `/saving/${encodeURIComponent(new URLSearchParams(location.search).get("token") ?? "")}`;
const accept = $<HTMLButtonElement>("accept");
const cancel = $<HTMLButtonElement>("cancel");
const money = (cents: number) => kes(cents, 0);

const text: Record<GoalStatus, string> = {
  invited: "Review the terms to start.",
  saving: "Keep going. Your payments show here once confirmed.",
  ready: "Fully paid. Show this code at the shop to collect.",
  collected: "Collected. Enjoy!",
  cancelled: "This plan is cancelled. Any money saved is refunded within 7 days.",
};

const show = (e: unknown) => {
  $("state").textContent = message(e);
};

async function load(): Promise<void> {
  const g = await request<CustomerGoal>(base);
  $("item").textContent = g.item;
  $("shop").textContent = `From ${g.merchant}. Payment reference: ${g.id}`;
  const bar = $<HTMLProgressElement>("bar");
  bar.max = g.price;
  bar.value = g.saved;
  $("amounts").textContent = `${money(g.saved)} saved of ${money(g.price)}. ${money(g.price - g.saved)} to go.`;
  $("state").textContent = text[g.status];
  $("code").textContent = g.code;
  $("pay").hidden = !(g.pay && g.status === "saving");
  $<HTMLInputElement>("amount").max = String(Math.floor((g.price - g.saved) / 100));
  $("terms").hidden = accept.hidden = g.status !== "invited";
  cancel.hidden = !["invited", "saving", "ready"].includes(g.status);
  const paid = await request<{ date: string; amount: number }[]>(`${base}/payments`);
  $("history").replaceChildren(...paid.map((p) => el("li", `${p.date}: ${money(p.amount)}`)));
}

accept.onclick = () => post(`${base}/accept`).then(load).catch(show);

$<HTMLFormElement>("pay").onsubmit = (event) => {
  event.preventDefault();
  const amount = Number($<HTMLInputElement>("amount").value) * 100;
  post(`${base}/pay`, { amount })
    .then(() => {
      $("state").textContent = "Enter your PIN on your phone, then reload this page in a minute.";
    })
    .catch(show);
};

let armed = false;
cancel.onclick = () => {
  if (!armed) {
    armed = true;
    cancel.textContent = "Tap again to cancel";
    return;
  }
  void post(`${base}/cancel`).then(load).catch(show);
};

load().catch((e) => {
  $("item").textContent = "Plan unavailable";
  show(e);
});
