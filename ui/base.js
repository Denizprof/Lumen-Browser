// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
"use strict";
// Shared helpers: messages to Rust, element building, formatting. Text from pages only ever
// reaches the document through textContent.
let S = null; // latest state from Rust
const icons = new Map(); // tab id -> favicon data URL
const siteIcons = new Map(); // host -> data URL, from pages opened before
const $ = id => document.getElementById(id);
const send = (t, data) => window.chrome.webview.postMessage({ t, ...data });

const waiting = new Map();
let lastAsk = 0;
/** Asks Rust for data. */
const ask = (q, data) => new Promise(done => {
  waiting.set(++lastAsk, done);
  send("ask", { id: lastAsk, what: { q, ...data } });
});

/** Translated text. */
function t(key, ...args) {
  const v = TEXT[S?.lang ?? "en"][key];
  return typeof v === "function" ? v(...args) : v;
}

const PATHS = {
  check: "m3 8.5 3 3 7-7", tune: "M2.5 5h6M12.5 5h1M2.5 11h1M7.5 11h6M10.5 3a2 2 0 1 0 0 4 2 2 0 0 0 0-4zM5.5 9a2 2 0 1 0 0 4 2 2 0 0 0 0-4z",
  warn: "M8 2.5 14 13H2zM8 6.5v3M8 11.3v.01", mask: "M2 8h12M4.5 8l1-4.5h5l1 4.5M5 10a1.8 1.8 0 1 0 0 3.6A1.8 1.8 0 0 0 5 10zM11 10a1.8 1.8 0 1 0 0 3.6A1.8 1.8 0 0 0 11 10zM6.8 11.5h2.4",
  undo: "M3 6.5h7a3 3 0 0 1 0 6H6M5.5 4 3 6.5 5.5 9", full: "M2.5 6V2.5H6M10 2.5h3.5V6M13.5 10v3.5H10M6 13.5H2.5V10",
  print: "M4.5 6V2.5h7V6M4.5 11.5h-2V6h11v5.5h-2M4.5 9.5h7v4h-7z", code: "M5.5 4.5 2 8l3.5 3.5M10.5 4.5 14 8l-3.5 3.5",
  gauge: "M3.5 12.5a6 6 0 1 1 9 0M8 9l2.5-3", exit: "M6.5 2.5h-4v11h4M6.5 8h7M11 5.5 13.5 8 11 10.5", folder: "M2 4h4l1.5 1.5H14V13H2z",
  gear: "M8 5.8a2.2 2.2 0 1 0 0 4.4 2.2 2.2 0 0 0 0-4.4zM8 2v1.7M8 12.3V14M2 8h1.7M12.3 8H14M3.8 3.8 5 5M11 11l1.2 1.2M12.2 3.8 11 5M5 11l-1.2 1.2",
  side: "M2.5 3h11v10h-11zM6.5 3v10", back: "M13 8H3M7 4 3 8l4 4", forward: "M3 8h10M9 4l4 4-4 4",
  reload: "M13 8a5 5 0 1 1-1.5-3.6M13 2.5v3h-3", x: "m4 4 8 8M12 4l-8 8", plus: "M8 3v10M3 8h10",
  star: "m8 2.2 1.8 3.7 4 .6-2.9 2.8.7 4L8 11.4l-3.6 1.9.7-4L2.2 6.5l4-.6z", down: "M8 2.5v8M4.5 7.5 8 11l3.5-3.5M3 13.5h10",
  dots: "M8 3.5h.01M8 8h.01M8 12.5h.01", search: "M7 11.5a4.5 4.5 0 1 0 0-9 4.5 4.5 0 0 0 0 9zM10.5 10.5l3 3",
  sound: "M3 6v4h2.5L9 13V3L5.5 6zM11.5 6a3 3 0 0 1 0 4", muted: "M3 6v4h2.5L9 13V3L5.5 6zM11.5 6.5l3 3M14.5 6.5l-3 3",
  pin: "M6 2.5h4l-.5 4 2 2.5h-7l2-2.5zM8 9v4.5", tab: "M2.5 4h11v8h-11zM2.5 6.5h11", clock: "M8 14A6 6 0 1 0 8 2a6 6 0 0 0 0 12zM8 5v3l2 1.5",
  globe: "M8 14A6 6 0 1 0 8 2a6 6 0 0 0 0 12zM2 8h12M8 2c3.5 3.5 3.5 8.5 0 12M8 2C4.5 5.5 4.5 10.5 8 14", up: "m4 10 4-4 4 4", dn: "m4 6 4 4 4-4",
  min: "M1 8h14", max: "M1.5 1.5h13v13h-13z", restore: "M1.5 4.5h10v10h-10zM4.5 4.5v-3h10v10h-3", quit: "m1.5 1.5 13 13M14.5 1.5l-13 13",
};
function icon(name) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 16 16");
  svg.setAttribute("aria-hidden", "true");
  const path = svg.appendChild(document.createElementNS(ns, "path"));
  path.setAttribute("d", PATHS[name]);
  if (name === "dots") svg.style.strokeWidth = "2.4";
  return svg;
}

/** Builds an element. Functions become properties (onclick), everything else attributes. */
function h(tag, props, ...kids) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props ?? {})) {
    if (v == null || v === false) continue;
    if (typeof v === "function") el[k] = v;
    else el.setAttribute(k, v === true ? "" : v);
  }
  el.append(...kids.flat().filter(k => k != null && k !== false));
  return el;
}

/** Sets an icon button's picture and its label. */
function face(el, name, label) {
  if (el.dataset.face === name + label) return;
  el.dataset.face = name + label;
  el.replaceChildren(icon(name));
  el.title = label;
  el.setAttribute("aria-label", label);
}

const locale = () => (S.lang === "tr" ? "tr-TR" : "en-GB");
function bytes(n) {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1000 && i < 4) { n /= 1024; i++; }
  return `${n.toLocaleString(locale(), { maximumFractionDigits: i > 2 ? 1 : 0 })} ${units[i]}`;
}
const clock = d => d.toLocaleTimeString(locale(), { hour: "2-digit", minute: "2-digit" });
function dayName(d) {
  const midnight = new Date().setHours(0, 0, 0, 0);
  if (d >= midnight) return t("today");
  if (d >= midnight - 864e5) return t("yesterday");
  return d.toLocaleDateString(locale(), { weekday: "long", day: "numeric", month: "long", year: "numeric" });
}
const shortUrl = u => u.replace(/^https:\/\//, "").replace(/^([^/]+)\/$/, "$1");
const hostOf = u => { try { return new URL(u).host.replace(/^www\./, ""); } catch { return ""; } };
const activeTab = () => S.tabs.find(x => x.id === S.active);
const internal = url => (url.startsWith("lumen://") ? url.slice(8) : null);
function tabTitle(tab) {
  const page = internal(tab.url);
  if (page) return page === "start" ? t("newTab") : t(page);
  return tab.title || tab.host || shortUrl(tab.url) || t("newTab");
}
function debounce(ms, fn) {
  let timer;
  return (...a) => { clearTimeout(timer); timer = setTimeout(fn, ms, ...a); };
}
