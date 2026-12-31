import { post, request } from "../api";
import { $, button, el, kes, message } from "../dom";
import type { Merchant, MpesaException } from "../types";

let adminKey = ""; // kept in memory only
const auth = () => ({ "X-API-Key": adminKey });

async function load(): Promise<void> {
  $("message").textContent = "Loading…";
  try {
    const list = await request<Merchant[]>("/admin/merchants", { headers: auth() });
    $("rows").replaceChildren(...list.map(merchantRow));
    $("login").hidden = true;
    $("accounts").hidden = false;
    $("message").textContent = `${list.length} shop(s)`;
    await loadExceptions();
  } catch (e) {
    $("message").textContent = message(e);
    if (message(e) === "unauthorised") {
      $("accounts").hidden = true;
      $("payments").hidden = true;
      $("login").hidden = false;
      adminKey = "";
    }
  }
}

async function loadExceptions(): Promise<void> {
  const list = await request<MpesaException[]>("/admin/mpesa", { headers: auth() });
  $("exceptions").replaceChildren(...list.map(exceptionRow));
  $("noExceptions").hidden = list.length !== 0;
  $("payments").hidden = false;
}

function exceptionRow(x: MpesaException): HTMLTableRowElement {
  const tr = el("tr");
  for (const value of [x.date, x.goal_id.slice(0, 8), kes(x.amount), x.receipt ?? x.checkout_id ?? "No reference"]) {
    tr.append(el("td", value));
  }
  const send = (action: string, body: unknown = {}) =>
    post(`/admin/mpesa/${x.id}/${action}`, body, auth())
      .then(load)
      .catch((e) => {
        $("message").textContent = message(e);
      });
  const note = el("input");
  note.placeholder = "How it was handled";
  note.setAttribute("aria-label", "How it was handled");
  const cell = el("td");
  if (x.checkout_id) cell.append(button("Check again", () => void send("check")));
  cell.append(note, button("Close", () => void send("close", { note: note.value })));
  tr.append(cell);
  return tr;
}

function merchantRow(m: Merchant): HTMLTableRowElement {
  const tr = el("tr");
  const wrap = el("div", "", "actions");
  if (m.status !== "active") wrap.append(button("Approve", (b) => change(m.id, "approve", b)));
  if (m.status !== "suspended") wrap.append(button("Suspend", (b) => change(m.id, "suspend", b), "danger"));
  const action = el("td");
  action.append(wrap);
  tr.append(el("td", m.name), el("td", m.email || "—"), el("td", m.status, `status ${m.status}`), action);
  return tr;
}

async function change(id: number, action: "approve" | "suspend", b: HTMLButtonElement): Promise<void> {
  if (!confirm(action === "approve" ? "Approve this shop?" : "Suspend this shop?")) return;
  b.disabled = true;
  try {
    await post(`/admin/merchants/${id}/${action}`, {}, auth());
    await load();
  } catch (e) {
    $("message").textContent = message(e);
    b.disabled = false;
  }
}

$<HTMLFormElement>("keyForm").onsubmit = async (event) => {
  event.preventDefault();
  const key = $<HTMLInputElement>("key");
  adminKey = key.value;
  key.value = "";
  await load();
};
$("reload").onclick = () => void load();
