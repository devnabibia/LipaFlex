import { ApiError, post, request } from "../api";
import { $, button, el, kes, message, toCents } from "../dom";
import type { Goal, Plan, PlanStatus, Settlements } from "../types";

type Mode = "login" | "register" | "link";

const input = (id: string) => $<HTMLInputElement>(id);
const err = $("err");
const results = $("results");
const rows = $("rows");
const authButton = $<HTMLButtonElement>("authButton");
let mode: Mode = "login";

const labels: Record<PlanStatus, string> = {
  pending_partner: "Awaiting lender",
  active: "Active",
  completed: "Paid off",
  declined: "Declined",
  cancelled: "Cancelled",
};

function signedOut(): void {
  results.hidden = true;
  $("authPanel").hidden = false;
  rows.replaceChildren();
  $("goals").replaceChildren();
  $("goalMsg").textContent = "";
  $("accountMsg").textContent = "";
  $("linkResult").textContent = "";
}

/** Returns to the sign-in panel when the session has ended. */
function watch<T>(call: Promise<T>): Promise<T> {
  return call.catch((e) => {
    if (e instanceof ApiError && e.status === 401) signedOut();
    throw e;
  });
}
const get = <T>(url: string) => watch(request<T>(url));
const send = <T>(url: string, body?: unknown) => watch(post<T>(url, body));

/** Runs a form's action and shows any failure in `output`. */
function onSubmit(formId: string, outputId: string, action: (form: HTMLFormElement) => Promise<void>): void {
  const form = $<HTMLFormElement>(formId);
  form.onsubmit = async (event) => {
    event.preventDefault();
    try {
      await action(form);
    } catch (e) {
      $(outputId).textContent = message(e);
    }
  };
}

function planRow(p: Plan): HTMLTableRowElement {
  const tr = el("tr");
  const phone = `${p.phone.slice(0, 6)}•••${p.phone.slice(-3)}`;
  for (const value of [p.id.slice(0, 8).toUpperCase(), p.date, phone, kes(p.price), kes(p.balance)]) {
    tr.append(el("td", value));
  }
  const status = el("td");
  status.append(el("span", labels[p.status] ?? p.status, `status ${p.status}`));
  const action = el("td");
  if (p.status === "pending_partner") {
    action.className = "actions";
    action.append(
      button(
        "Cancel",
        async (b) => {
          if (!confirm("Cancel this pending application?")) return;
          b.disabled = true;
          try {
            await send(`/plans/${encodeURIComponent(p.id)}/cancel`);
            await refresh();
          } catch (e) {
            err.textContent = message(e);
            b.disabled = false;
          }
        },
        "cancel",
      ),
    );
  }
  tr.append(status, action);
  return tr;
}

async function refresh(): Promise<void> {
  err.textContent = "";
  try {
    const [s, plans] = await Promise.all([get<Settlements>("/settlements"), get<Plan[]>("/plans")]);
    $("gross").textContent = kes(s.gross);
    $("fee").textContent = kes(s.commission);
    $("net").textContent = kes(s.net);
    $("count").textContent = String(plans.length);
    $("empty").hidden = plans.length !== 0;
    rows.replaceChildren(...plans.map(planRow));
    results.hidden = false;
  } catch (e) {
    err.textContent = message(e);
  }
}

const goalError = (e: unknown) => {
  $("goalMsg").textContent = message(e);
};

function goalRow(g: Goal): HTMLTableRowElement {
  const tr = el("tr");
  for (const value of [g.item, g.phone, `${kes(g.saved)} of ${kes(g.price)}`, g.status]) tr.append(el("td", value));
  const cell = el("td");
  const path = `/goals/${encodeURIComponent(g.id)}`;
  const act = (action: string, body?: unknown) =>
    send(path + action, body)
      .then(() => {
        $("goalMsg").textContent = "Saved.";
        return loadGoals();
      })
      .catch(goalError);

  if (g.status === "ready") {
    const code = el("input");
    code.placeholder = "Code";
    code.size = 6;
    code.inputMode = "numeric";
    code.setAttribute("aria-label", "Collection code");
    cell.append(code, button("Hand over", () => act("/collect", { code: code.value })));
  }
  if (["invited", "saving", "ready"].includes(g.status)) {
    let armed = false;
    cell.append(
      button("Cancel", (b) => {
        if (!armed) {
          armed = true;
          b.textContent = "Confirm cancel";
          return;
        }
        void act("/cancel");
      }),
    );
  }
  if (g.refund_due) {
    const ref = el("input");
    ref.placeholder = "Refund M-Pesa code";
    ref.setAttribute("aria-label", "Refund M-Pesa code");
    cell.append(ref, button("Mark refunded", () => act("/returned", { ref: ref.value })));
  }
  if (g.status !== "collected") {
    cell.append(
      button("New link", () =>
        send<{ url: string }>(`${path}/link`)
          .then((d) => {
            $("goalMsg").textContent = `New private link (the old one no longer works): ${location.origin}${d.url}`;
          })
          .catch(goalError),
      ),
    );
  }
  tr.append(cell);
  return tr;
}

async function loadGoals(): Promise<void> {
  const [list, s] = await Promise.all([get<Goal[]>("/goals"), get<Settlements>("/settlements")]);
  $("savingsNet").textContent = s.savings_direct
    ? `You collect directly. Commission due to LipaFlex: ${kes(s.savings_commission)}`
    : `Due to you: ${kes(s.savings_net)}`;
  $("goals").replaceChildren(...list.map(goalRow));
}

async function enter(): Promise<void> {
  const m = await get<{ name: string; email: string }>("/auth/me");
  $("who").textContent = `${m.name} · ${m.email}`;
  $("authPanel").hidden = true;
  results.hidden = false;
  await refresh();
  await loadGoals();
}

function setMode(next: Mode): void {
  mode = next;
  const shop = input("shop");
  const key = input("apiKey");
  const password = input("password");
  shop.hidden = !(shop.required = next === "register");
  key.hidden = !(key.required = next === "link");
  password.minLength = next === "login" ? 0 : 10;
  password.autocomplete = next === "login" ? "current-password" : "new-password";
  $("authTitle").textContent = {
    login: "Sign in to your shop",
    register: "Create a shop account",
    link: "Add email sign-in to your shop",
  }[next];
  authButton.textContent = { login: "Sign in", register: "Create account", link: "Save and sign in" }[next];
  $("authMsg").textContent = "";
}

for (const link of document.querySelectorAll<HTMLAnchorElement>("[data-mode]")) {
  link.onclick = (event) => {
    event.preventDefault();
    setMode(link.dataset.mode as Mode);
  };
}

function onAuthLink(id: string, action: () => Promise<string | void>): void {
  $(id).onclick = async (event) => {
    event.preventDefault();
    try {
      const done = await action();
      if (done) $("authMsg").textContent = done;
    } catch (e) {
      $("authMsg").textContent = message(e);
    }
  };
}

onAuthLink("forgotLink", async () => {
  const email = prompt("Enter your merchant account email");
  if (!email) return;
  await post("/auth/forgot-password", { email });
  return "If the account exists, a reset link has been sent.";
});

onAuthLink("resendLink", async () => {
  await post("/auth/resend-verification", { email: input("email").value });
  return "If verification is required, a link has been sent.";
});

onSubmit("authForm", "authMsg", async (form) => {
  const msg = $("authMsg");
  msg.textContent = "Please wait…";
  authButton.disabled = true;
  const body = { name: input("shop").value, email: input("email").value, password: input("password").value };
  try {
    if (mode === "register") {
      await post("/auth/register", body);
      form.reset();
      setMode("login");
      msg.textContent = "Account created. Check your email to verify it. Admin approval is also required.";
    } else {
      if (mode === "link") await post("/auth/credentials", body, { "X-API-Key": input("apiKey").value });
      await post("/auth/login", body);
      form.reset();
      setMode("login");
      await enter();
    }
  } finally {
    authButton.disabled = false;
  }
});

onSubmit("linkForm", "linkResult", async () => {
  const out = $("linkResult");
  const make = $<HTMLButtonElement>("makeLink");
  out.textContent = "Creating secure link…";
  make.disabled = true;
  try {
    const d = await send<{ url: string }>("/checkout-links", {
      price: toCents(input("linkPrice")),
      months: Number($<HTMLSelectElement>("linkMonths").value),
    });
    const a = el("a", location.origin + d.url);
    a.href = d.url;
    a.target = "_blank";
    a.rel = "noopener";
    out.replaceChildren("Share this link (expires in 24 hours): ", a);
  } finally {
    make.disabled = false;
  }
});

onSubmit("goalForm", "goalMsg", async (form) => {
  const d = await send<{ url: string }>("/goals", {
    item: input("gItem").value,
    phone: input("gPhone").value,
    price: toCents(input("gPrice")),
  });
  form.reset();
  $("goalMsg").textContent = `Send this private link to your customer: ${location.origin}${d.url}`;
  await loadGoals();
});

onSubmit("pwForm", "accountMsg", async (form) => {
  await send("/auth/password", { current_password: input("curPw").value, new_password: input("newPw").value });
  form.reset();
  $("accountMsg").textContent = "Password changed. Other devices have been signed out.";
});

onSubmit("keyForm", "accountMsg", async (form) => {
  const d = await send<{ api_key: string }>("/auth/api-key", { password: input("keyPw").value });
  form.reset();
  $("accountMsg").textContent = `Copy this key now, it is shown once: ${d.api_key}`;
});

$("signOut").onclick = async () => {
  try {
    await send("/auth/logout");
    signedOut();
  } catch (e) {
    err.textContent = message(e);
  }
};

$("refresh").onclick = () => {
  void refresh();
  loadGoals().catch(goalError);
};

enter().catch(() => {});
