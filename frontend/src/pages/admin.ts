import { post, request } from "../api";
import { $, button, el, message } from "../dom";
import type { Merchant } from "../types";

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
  } catch (e) {
    $("message").textContent = message(e);
    if (message(e) === "unauthorised") {
      $("accounts").hidden = true;
      $("login").hidden = false;
      adminKey = "";
    }
  }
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
