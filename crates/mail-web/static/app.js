// Keyboard control and small comforts. Every page also works without this file.
"use strict";

const page = document.body.dataset.page;
const keys = JSON.parse(document.body.dataset.keys);
const rows = [...document.querySelectorAll(".row, .sub")];
const remember = "row:" + location.pathname + location.search;
let current = -1;

function select(i) {
  if (!rows.length) return;
  rows[current]?.classList.remove("current");
  current = Math.max(0, Math.min(i, rows.length - 1));
  rows[current].classList.add("current");
  rows[current].scrollIntoView({ block: "nearest" });
  sessionStorage.setItem(remember, current);
}

// Back to the same place after an action reloads the list.
if (rows.length && matchMedia("(min-width: 861px)").matches) select(Number(sessionStorage.getItem(remember)) || 0);

const boxes = () => [...document.querySelectorAll("input[name=id][type=checkbox]")];
const button = (name, inside = document) => inside.querySelector(`[data-act="${name}"]`);
const scroll = (by) => window.scrollBy({ top: by });

function filterMenu(label) {
  document.getElementById("nav").checked = matchMedia("(max-width: 860px)").matches;
  document.querySelector(`nav[aria-label="${label}"] a`)?.focus();
}

// Actions that need more than pressing a button on the page.
const special = {
  next: () => (rows.length ? select(current + 1) : button("next")?.click()),
  prev: () => (rows.length ? select(current - 1) : button("prev")?.click()),
  down: () => (rows.length ? select(current + 1) : scroll(60)),
  up: () => (rows.length ? select(current - 1) : scroll(-60)),
  first: () => (rows.length ? select(0) : scroll(-1e9)),
  last: () => (rows.length ? select(rows.length - 1) : scroll(1e9)),
  "page-down": () => (rows.length && current === rows.length - 1 ? button("page-on")?.click() : rows.length ? select(current + 12) : scroll(innerHeight * 0.85)),
  "page-up": () => (rows.length && current === 0 ? button("page-back")?.click() : rows.length ? select(current - 12) : scroll(-innerHeight * 0.85)),
  open: () => rows[current]?.querySelector("a")?.click(),
  back: () => (button("back") ? button("back").click() : page !== "list" && (location.href = "/")),
  clear: () => {
    if (boxes().some((b) => b.checked)) boxes().forEach((b) => (b.checked = false));
    else location.href = "/";
  },
  tag: () => {
    const box = rows[current]?.querySelector("input[name=id]");
    if (box) box.checked = !box.checked;
    select(current + 1);
  },
  "tag-all": () => document.getElementById("all")?.click(),
  search: () => document.querySelector(".search input")?.select(),
  folder: () => filterMenu("Folders"),
  time: () => filterMenu("Time filter"),
  category: () => filterMenu("AI categories"),
  links: () => {
    const links = document.getElementById("links");
    if (links) { links.open = true; links.scrollIntoView(); links.querySelector("a").focus(); }
  },
  attachments: () => document.querySelector("#files a")?.focus(),
};

// On a list, these apply to the selected emails, or to the current one if none is selected.
const onRows = ["delete", "archive", "toggle-read", "flag"];

function run(action) {
  if (page === "list") {
    const row = rows[current];
    if (onRows.includes(action)) {
      if (!boxes().some((b) => b.checked) && row) row.querySelector("input[name=id]").checked = true;
      const first = boxes().find((b) => b.checked)?.closest(".row");
      if (!first) return;
      if (action === "toggle-read" && !first.classList.contains("unread")) action = "mark-unread";
      if (action === "flag" && first.classList.contains("flagged")) action = "unflag";
      return button(action)?.click();
    }
    const mode = { reply: "reply", "group-reply": "all", forward: "forward" }[action];
    if (mode && row) return void (location.href = `/compose?mode=${mode}&id=${row.dataset.id}`);
    if (action === "unsubscribe" && row) return void (location.href = "/subscriptions");
    if (["attachments", "open-in-gmail"].includes(action)) return special.open();
  }
  if (page === "subs" && action.startsWith("unsubscribe")) return button(action, rows[current])?.click();
  if (special[action]) return special[action]();
  button(action)?.click();
}

const names = { " ": "space", Enter: "enter", Escape: "esc", Tab: "tab", Backspace: "backspace", Delete: "delete", ArrowUp: "up", ArrowDown: "down", ArrowLeft: "left", ArrowRight: "right", Home: "home", End: "end", PageUp: "pageup", PageDown: "pagedown" };

document.addEventListener("keydown", (e) => {
  if (e.altKey || e.metaKey || e.isComposing) return;
  const typing = e.target.matches("textarea, select, input:not([type=checkbox])");
  if (typing) {
    if (e.key === "Escape") e.target.blur();
    return;
  }
  let key = names[e.key] ?? e.key;
  if (e.ctrlKey) key = "ctrl-" + key.toLowerCase();
  // Enter and space keep their usual job on a focused link or button.
  if ((key === "enter" || key === "space") && e.target.matches("a, button, summary, input")) return;
  const action = keys[key];
  if (!action) return;
  e.preventDefault();
  run(action);
});

document.getElementById("all")?.addEventListener("change", (e) => boxes().forEach((b) => (b.checked = e.target.checked)));

// A second tap on Send or Unsubscribe does nothing.
document.querySelectorAll("form[data-guard]").forEach((form) =>
  form.addEventListener("submit", () => setTimeout(() => form.querySelectorAll("button").forEach((b) => (b.disabled = true)))));
addEventListener("pageshow", (e) => e.persisted && document.querySelectorAll("form[data-guard] button").forEach((b) => (b.disabled = false)));

// Show new mail without a reload, but never while something is selected or typed.
if (page === "list") {
  setInterval(async () => {
    if (document.hidden || boxes().some((b) => b.checked) || document.activeElement?.matches("input")) return;
    try {
      const reply = await fetch("/version");
      if (reply.ok && (await reply.text()) !== document.body.dataset.version) location.reload();
    } catch { /* offline; try again later */ }
  }, 15000);
}
