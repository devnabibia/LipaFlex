import { post, request } from "../api";
import { $, el, kes, message, toCents } from "../dom";
import type { Application, CheckoutSession, Quote } from "../types";

const token = new URLSearchParams(location.search).get("token");
const base = `/checkout-sessions/${encodeURIComponent(token ?? "")}`;
const err = $("err");
const slip = $("slip");
const form = $<HTMLFormElement>("apply");
const see = $<HTMLButtonElement>("see");
const submit = $<HTMLButtonElement>("submit");
let quoted: Quote | null = null;

$("year").textContent = String(new Date().getFullYear());

function row(label: string, value: string, total = false): void {
  const div = el("div", "", total ? "row total" : "row");
  div.append(el("span", label), el("strong", value));
  slip.append(div);
}

async function init(): Promise<void> {
  if (!token) {
    err.textContent = "Open the secure checkout link provided by the merchant.";
    $("merchant").textContent = "Checkout link required";
    return;
  }
  try {
    const s = await request<CheckoutSession>(base);
    $("merchant").textContent = s.merchant;
    $("price").textContent = kes(s.price);
    $("period").textContent = `${s.months} monthly instalments · Link expires ${new Date(s.expires_at).toLocaleString()}`;
    see.disabled = false;
  } catch (e) {
    err.textContent = message(e);
    $("merchant").textContent = "Checkout unavailable";
  }
}

see.onclick = async () => {
  err.textContent = "";
  see.disabled = true;
  see.textContent = "Calculating…";
  try {
    quoted = await post<Quote>(`${base}/quotes`);
    slip.replaceChildren();
    row("Purchase amount", kes(quoted.price));
    row("Service fee", kes(quoted.fee));
    row("Total repayment", kes(quoted.total), true);
    for (const i of quoted.instalments) row(`Instalment ${i.number} · ${i.number} month${i.number > 1 ? "s" : ""} after approval`, kes(i.amount));
    slip.hidden = false;
    form.hidden = false;
  } catch (e) {
    err.textContent = message(e);
  } finally {
    see.disabled = false;
    see.textContent = "View payment plan";
  }
};

form.onsubmit = async (event) => {
  event.preventDefault();
  err.textContent = "";
  if (!quoted) {
    err.textContent = "Calculate and review the plan first.";
    return;
  }
  if (!form.reportValidity()) return;
  const body = {
    phone: $<HTMLInputElement>("phone").value,
    income: toCents($<HTMLInputElement>("income")),
    obligations: toCents($<HTMLInputElement>("obligations")),
    consent: $<HTMLInputElement>("costConsent").checked && $<HTMLInputElement>("dataConsent").checked,
    accepted_total: quoted.total,
  };
  submit.disabled = true;
  submit.textContent = "Submitting…";
  try {
    const p = await post<Application>(`${base}/applications`, body);
    form.hidden = true;
    slip.replaceChildren();
    row("Application reference", p.id);
    row("Status", "Sent to credit partner", true);
    row("Purchase amount", kes(p.price));
    row("Total repayment", kes(p.total));
    slip.hidden = false;
    err.textContent = "Application submitted. The credit partner will review it and provide a decision.";
  } catch (e) {
    err.textContent = message(e);
  } finally {
    submit.disabled = false;
    submit.textContent = "Submit application";
  }
};

void init();
