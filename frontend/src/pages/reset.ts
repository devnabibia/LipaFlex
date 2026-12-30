import { post } from "../api";
import { $, message } from "../dom";

const form = $<HTMLFormElement>("f");

form.onsubmit = async (event) => {
  event.preventDefault();
  try {
    await post("/auth/reset-password", {
      token: new URLSearchParams(location.search).get("token"),
      password: $<HTMLInputElement>("pw").value,
    });
    $("msg").textContent = "Password updated. Sign in with your new password.";
    form.hidden = true;
  } catch (e) {
    $("msg").textContent = message(e);
  }
};
