import { $ } from "../dom";

const SUPPORT = "nangendodennis@gmail.com";

// Opens the visitor's email app; nothing is sent to the server.
$<HTMLFormElement>("contact-form").onsubmit = (event) => {
  event.preventDefault();
  const data = new FormData(event.target as HTMLFormElement);
  const field = (name: string) => String(data.get(name) ?? "");
  const subject = `LipaFlex support: ${field("topic")}`;
  const body = `Name: ${field("name")}\nEmail: ${field("email")}\nTopic: ${field("topic")}\n\n${field("body")}`;
  location.href = `mailto:${SUPPORT}?subject=${encodeURIComponent(subject)}&body=${encodeURIComponent(body)}`;
};
