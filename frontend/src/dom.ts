export function $<T extends HTMLElement = HTMLElement>(id: string): T {
  const found = document.getElementById(id);
  if (!found) throw new Error(`missing element #${id}`);
  return found as T;
}

/** Creates an element with text content; never parses HTML. */
export function el<K extends keyof HTMLElementTagNameMap>(tag: K, text = "", className = ""): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  node.textContent = text;
  node.className = className;
  return node;
}

export function button(label: string, onClick: (b: HTMLButtonElement) => void, className = ""): HTMLButtonElement {
  const b = el("button", label, className);
  b.type = "button";
  b.onclick = () => onClick(b);
  return b;
}

export const message = (e: unknown): string => (e instanceof Error ? e.message : String(e));

/** Formats integer cents. */
export const kes = (cents: number, minimumFractionDigits = 2): string =>
  "KES " + (cents / 100).toLocaleString("en-KE", { minimumFractionDigits, maximumFractionDigits: 2 });

export const toCents = (input: HTMLInputElement): number => Math.round(Number(input.value) * 100);
