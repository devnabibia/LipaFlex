import { post } from "../api";
import { $, message } from "../dom";

const token = new URLSearchParams(location.search).get("token");
const go = $<HTMLButtonElement>("go");

go.onclick = async () => {
  go.disabled = true;
  try {
    await post("/auth/verify", { token });
    $("msg").textContent = "Email verified. Your shop still needs admin approval before sign-in.";
    go.hidden = true;
  } catch (e) {
    $("msg").textContent = message(e);
    go.disabled = false;
  }
};
