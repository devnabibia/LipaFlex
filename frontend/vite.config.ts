import { defineConfig } from "vite";

const pages = ["home", "checkout", "help", "dashboard", "admin", "save", "verify", "reset", "contact"];
const api = ["/auth", "/admin/", "/saving", "/goals", "/checkout-", "/plans", "/settlements", "/health"];

export default defineConfig({
  build: { rollupOptions: { input: Object.fromEntries(pages.map((p) => [p, `${p}.html`])) } },
  // `npm run dev` serves pages at /name.html and forwards API calls to the Rust server.
  server: { proxy: Object.fromEntries(api.map((path) => [path, "http://127.0.0.1:8080"])) },
});
