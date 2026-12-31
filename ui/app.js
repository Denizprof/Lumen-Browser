// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
"use strict";
// The window around the page: tab strip, toolbar, menus and other layers.
const MEMORY_EVERY = 3000, TOAST_MS = 4500, TIGHT_TAB = 72;
const address = $("address"), suggestBox = $("suggest"), page = $("page"), findText = $("find-text");

// --- layers over the page ---

let sentLayout = "";
/** Tells Rust where the page goes and which layers cover it. */
function layout() {
  const p = page.getBoundingClientRect();
  // The line above the page belongs to the interface.
  const insets = { left: p.left, top: p.top + 1, right: innerWidth - p.right, bottom: innerHeight - p.bottom, radius: 0 };
  const holes = [...document.querySelectorAll(".over:not([hidden])")].map(el => {
    const r = el.getBoundingClientRect();
    return { x: r.left, y: r.top, w: r.width, h: r.height, r: parseFloat(getComputedStyle(el).borderTopLeftRadius) };
  }).filter(r => r.w > 0);
  const now = JSON.stringify({ insets, holes });
  if (now !== sentLayout) send("layout", JSON.parse((sentLayout = now)));
}

let menuEl = null;
function closeMenu() {
  if (!menuEl) return;
  menuEl.remove();
  menuEl = null;
  layout();
}
/** Items: { text, key, run, on, off, icon, img } | "-" | { head } | { note } | element. */
function openMenu(x, y, items, kind = "") {
  closeMenu();
  closeSuggest();
  menuEl = h("div", { class: `over menu ${kind}`, role: "menu" }, items.filter(Boolean).map(i => {
    if (i === "-") return h("hr");
    if (i instanceof Node) return i;
    if (i.head) return h("h2", null, i.head);
    if (i.note) return h("p", null, i.note);
    return h("button", {
      role: i.on == null ? "menuitem" : "menuitemradio", "aria-checked": i.on == null ? null : String(i.on), disabled: i.off,
      onclick: () => { closeMenu(); i.run(); },
    }, i.img ? h("img", { src: i.img, alt: "" }) : i.icon ? icon(i.icon) : i.on ? icon("check") : i.on === false && h("i", { style: "width:16px" }), h("span", null, i.text), i.key && h("kbd", null, i.key));
  }));
  document.body.append(menuEl);
  const r = menuEl.getBoundingClientRect();
  menuEl.style.left = `${Math.max(8, Math.min(x, innerWidth - r.width - 8))}px`;
  menuEl.style.top = `${Math.max(8, Math.min(y, innerHeight - r.height - 8))}px`;
  menuEl.querySelector("button:not(:disabled)")?.focus();
  menuEl.onkeydown = e => {
    const all = [...menuEl.querySelectorAll("button:not(:disabled)")], at = all.indexOf(document.activeElement);
    if (e.key === "ArrowDown") all[(at + 1) % all.length].focus();
    else if (e.key === "ArrowUp") all[(at - 1 + all.length) % all.length].focus();
    else if (e.key === "Escape") { closeMenu(); send("focus_page"); }
    else return;
    e.preventDefault();
  };
  layout();
}

function zoomRow() {
  const show = h("output", null, `${Math.round(S.zoom * 100)}%`);
  const step = (how, text, key) => h("button", { "aria-label": t(key), title: t(key), onclick: () => send("zoom", { how }) }, text);
  zoomRow.sync = () => { show.textContent = `${Math.round(S.zoom * 100)}%`; };
  return h("div", { class: "zoom" }, icon("search"), h("span", null, t("zoom")), step("out", "−", "zoomOut"), show, step("in", "+", "zoomIn"));
}

function mainMenu() {
  const r = $("menu").getBoundingClientRect(), web = !internal(activeTab().url);
  const to = (name, key, look) => ({ text: t(name), key, icon: look, run: () => send("open_page", { page: name }) });
  openMenu(r.right - 300, r.bottom + 2, [
    { text: t("newTab"), key: "Ctrl+T", icon: "tab", run: () => send("new_tab") },
    { text: t("newPrivate"), key: "Ctrl+Shift+N", icon: "mask", run: () => send("new_tab", { private: true }) },
    { text: t("reopen"), key: "Ctrl+Shift+T", icon: "undo", off: !S.reopenable, run: () => send("reopen") },
    "-", to("history", "Ctrl+H", "clock"), to("downloads", "Ctrl+J", "down"), to("bookmarks", "Ctrl+Shift+O", "star"),
    { text: t("markBar"), key: "Ctrl+Shift+B", on: S.settings.bookmark_bar, run: toggleMarks },
    "-", web && zoomRow(),
    { text: t("fullscreen"), key: "F11", icon: "full", run: () => send("fullscreen") },
    "-", { text: t("print"), key: "Ctrl+P", icon: "print", off: !web, run: () => send("print") },
    { text: t("find"), key: "Ctrl+F", icon: "search", off: !web, run: openFind },
    { text: t("devTools"), key: "F12", icon: "code", off: !web, run: () => send("dev_tools") },
    to("energy", "Ctrl+Shift+E", "gauge"),
    "-", to("settings", "", "gear"), { text: t("exit"), icon: "exit", run: () => send("close_window") },
  ], "main");
}

function siteMenu() {
  const tab = activeTab(), r = $("where").getBoundingClientRect(), secure = tab.url.startsWith("https://");
  const mine = Object.entries(S.settings.permissions).filter(([key]) => key.endsWith(`|${new URL(tab.url).origin}`));
  openMenu(r.left, r.bottom + 4, [
    { head: tab.host || tab.url }, { note: t(secure ? "secureText" : "insecureText") },
    ...mine.map(([key, allow]) => ({ text: `${t(allow ? "allowed" : "denied")}: ${t("asks")[key.split("|")[0]]}`, icon: "x", run: () => send("forget_permission", { key }) })),
    "-", { text: t("siteSettings"), icon: "gear", run: () => send("open_page", { page: "settings" }) },
  ]);
}

function tabList() {
  const r = $("tab-search").getBoundingClientRect();
  openMenu(r.left, r.bottom + 6, [{ head: t("openTabs") },
    ...S.tabs.map(x => ({ text: tabTitle(x), img: iconOf(x), icon: "globe", key: x.state === "asleep" || x.state === "off" ? t(x.state) : "", run: () => send("activate", { id: x.id }) }))], "main");
}

function tabMenu(tab, x, y) {
  const { id } = tab, flip = (name, field) => () => send(name, { id, on: !tab[field] });
  openMenu(x, y, [
    { text: t(tab.pinned ? "unpin" : "pin"), run: flip("pin", "pinned") },
    { text: t(tab.muted ? "unmute" : "mute"), run: flip("mute", "muted") },
    { text: t("duplicate"), run: () => send("duplicate", { id }) },
    "-",
    { text: t("keepAwake"), on: tab.keep_awake, run: flip("keep_awake", "keep_awake") },
    { text: t("sleepNow"), off: tab.state !== "awake" || !!tab.blocker, run: () => send("sleep", { id }) },
    "-", { head: t("group") },
    ...["work", "reading", "shopping", "research", null].map(g => ({ text: t(g ?? "noGroup"), on: tab.group === g, run: () => send("group", { id, group: g }) })),
    "-",
    { text: t("closeOthers"), off: S.tabs.length < 2, run: () => send("close_others", { id }) },
    { text: t("close"), key: "Ctrl+W", run: () => send("close", { id }) },
  ]);
}

function toast(text, action) {
  const el = h("div", { class: "over toast" }, h("span", null, text));
  const drop = () => { el.remove(); layout(); };
  if (action) el.append(h("button", { onclick: () => { drop(); action.run(); } }, action.text));
  $("toasts").append(el);
  while ($("toasts").children.length > 3) $("toasts").firstChild.remove();
  setTimeout(drop, TOAST_MS);
  layout();
}
function notice(what, detail, fromPrivate) {
  const text = TEXT[S.lang].n[what];
  const more = {
    popup: { text: t("open"), run: () => send("go", { text: detail, new_tab: true, private: fromPrivate }) },
    "download-started": { text: t("downloads"), run: () => send("open_page", { page: "downloads" }) },
    "download-done": { text: t("downloads"), run: () => send("open_page", { page: "downloads" }) },
  };
  toast(typeof text === "function" ? text(detail) : text, more[what]);
}

// --- tabs ---

const iconOf = tab => icons.get(tab.id) ?? siteIcons.get(tab.host);
const tabEls = new Map();
let drag = null;

function buildTab(id) {
  const find = () => S.tabs.find(x => x.id === id);
  const el = h("div", { class: "tab", role: "tab", tabindex: "-1" },
    h("span", { class: "pic" }), h("span", { class: "name" }),
    h("button", { class: "sound icon", tabindex: "-1", onclick: () => send("mute", { id, on: !find().muted }) }),
    h("button", { class: "close icon", tabindex: "-1", onclick: () => send("close", { id }) }));
  el.onpointerdown = e => {
    if (e.button !== 0 || e.target.closest("button")) return;
    send("activate", { id });
    drag = { id, x: e.clientX, moving: false };
    el.setPointerCapture(e.pointerId);
  };
  el.onpointermove = e => {
    if (drag?.id !== id || (!drag.moving && Math.abs(e.clientX - drag.x) < 6)) return;
    drag.moving = true;
    el.classList.add("dragging");
    const over = document.elementsFromPoint(e.clientX, e.clientY).find(x => x !== el && x.classList.contains("tab"));
    const target = over && [...tabEls].find(([, x]) => x === over)?.[0];
    if (target && target !== drag.last) send("move", { id, target });
    drag.last = target;
  };
  el.onlostpointercapture = () => { drag = null; el.classList.remove("dragging"); };
  el.onauxclick = e => e.button === 1 && send("close", { id });
  el.oncontextmenu = e => { e.preventDefault(); tabMenu(find(), e.clientX, e.clientY); };
  el.onkeydown = e => {
    if (e.target !== el) return;
    const near = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
    if (near) S.tabs[S.tabs.findIndex(x => x.id === id) + near] && tabEls.get(S.tabs[S.tabs.findIndex(x => x.id === id) + near].id).focus();
    else if (e.key === "Enter" || e.key === " ") send("activate", { id });
    else if (e.key === "Delete") send("close", { id });
    else if (e.key === "ContextMenu") { const r = el.getBoundingClientRect(); tabMenu(find(), r.left + 20, r.bottom); }
    else return;
    e.preventDefault();
  };
  tabEls.set(id, el);
  return el;
}

/** A site picture, or its first letter. */
function picture(src, name) {
  return src ? h("img", { src, alt: "", draggable: "false" }) : h("span", { class: "letter" }, (name.replace(/^www\./, "") || "?").charAt(0).toUpperCase());
}
function drawIcon(id) {
  const tab = S?.tabs.find(x => x.id === id), el = tabEls.get(id);
  if (!tab || !el) return;
  const src = iconOf(tab), own = internal(tab.url), pic = el.children[0], shown = src ?? own ?? tab.host;
  if (pic.dataset.shown === shown) return;
  pic.dataset.shown = shown;
  const look = { history: "clock", bookmarks: "star", downloads: "down", settings: "gear", energy: "gauge", start: "tab" };
  pic.replaceChildren(own ? icon(look[own] ?? "globe") : src ? picture(src, "") : icon("globe"));
}

function drawTabs() {
  const order = [];
  let group = null;
  for (const tab of S.tabs) {
    const now = tab.pinned ? null : tab.group;
    if (now !== group && now) order.push(h("span", { class: "chip", "data-group": now }, t(now)));
    group = now;
    const el = tabEls.get(tab.id) ?? buildTab(tab.id), name = tabTitle(tab);
    el.toggleAttribute("data-rest", !internal(tab.url) && (tab.state === "asleep" || tab.state === "off"));
    if (now) el.dataset.group = now; else delete el.dataset.group;
    el.classList.toggle("pinned", tab.pinned);
    el.classList.toggle("loading", tab.loading);
    el.setAttribute("aria-selected", String(tab.id === S.active));
    el.setAttribute("aria-label", `${name}, ${t(tab.state)}${tab.private ? `, ${t("private")}` : ""}`);
    el.tabIndex = tab.id === S.active ? 0 : -1;
    el.title = `${name}\n${tab.host || tab.url} (${t(tab.loading ? "loading" : tab.state)})`;
    el.children[1].textContent = name;
    el.children[2].hidden = !tab.audible && !tab.muted;
    face(el.children[2], tab.muted ? "muted" : "sound", t(tab.muted ? "unmute" : "mute"));
    face(el.children[3], "x", t("close"));
    drawIcon(tab.id);
    order.push(el);
  }
  for (const id of tabEls.keys()) if (!S.tabs.some(x => x.id === id)) { tabEls.delete(id); icons.delete(id); }
  // Touch the list only when it changed: moving an element would end a drag.
  const list = $("tabs"), same = order.length === list.children.length && order.every((el, i) => el === list.children[i] || (el.className === "chip" && list.children[i].textContent === el.textContent));
  if (!same) {
    const held = drag && tabEls.get(drag.id);
    if (held?.isConnected) {
      for (const el of [...list.children]) if (el !== held) el.remove();
      const at = order.indexOf(held);
      held.before(...order.slice(0, at));
      held.after(...order.slice(at + 1));
    } else list.replaceChildren(...order);
  }
  fitTabs();
}
/** Narrow tabs keep only their picture and, on the active one, the close button. */
function fitTabs() {
  const loose = S.tabs.filter(x => !x.pinned).length || 1;
  $("tabs").classList.toggle("tight", (innerWidth - 260) / loose < TIGHT_TAB);
}

// --- toolbar ---

let shownTab = null, field = address, hints = [], picked = 0, asked = 0, typing = false;

function drawBar() {
  const tab = activeTab(), own = internal(tab.url);
  $("back").disabled = !S.can_back;
  $("forward").disabled = !S.can_forward;
  face($("reload"), tab.loading ? "x" : "reload", t(tab.loading ? "stop" : "reload"));
  $("reload").disabled = !!own;
  if (shownTab !== S.active) { typing = false; closeSuggest(); }
  if (!typing) {
    const focused = document.activeElement === address;
    const text = own === "start" ? "" : focused || own ? tab.url : shortUrl(tab.url);
    if (address.value !== text) { address.value = text; if (focused) address.select(); }
  }
  shownTab = S.active;
  const insecure = tab.url.startsWith("http://") && !/^(localhost|127\.|\[::1\])/.test(tab.host);
  if ($("site").dataset.kind !== `${insecure}${own}${S.lang}`) {
    $("site").dataset.kind = `${insecure}${own}${S.lang}`;
    $("site").className = insecure ? "bad" : "";
    $("site").disabled = !!own;
    $("site").replaceChildren(icon(own ? "search" : insecure ? "warn" : "tune"), ...(insecure ? [t("insecure")] : []));
    $("site").title = own ? "" : t("siteInfo");
    $("site").setAttribute("aria-label", t("siteInfo"));
  }
  $("private").hidden = !tab.private;
  $("private").textContent = t("private");
  $("zoom").hidden = !!own || Math.abs(S.zoom - 1) < 0.005;
  $("zoom").textContent = `${Math.round(S.zoom * 100)}%`;
  $("star").hidden = !!own;
  $("star").classList.toggle("on", S.bookmarked);
  face($("star"), "star", t(S.bookmarked ? "unbookmark" : "bookmark"));
  const live = S.downloads.filter(d => d.state === "running" || d.state === "paused");
  $("loads").hidden = !live.length;
  const total = live.reduce((n, d) => n + Math.max(d.total, 0), 0);
  $("loads").style.setProperty("--done", total ? live.reduce((n, d) => n + d.received, 0) / total : 0);
  face($("max"), S.maximized ? "restore" : "max", t(S.maximized ? "restore" : "maximize"));
}

function closeSuggest() {
  asked++;
  hints = [];
  if (suggestBox.hidden) return;
  suggestBox.hidden = true;
  $("where").classList.remove("open");
  field.setAttribute("aria-expanded", "false");
  field.removeAttribute("aria-activedescendant");
  layout();
}
function pick(i) {
  picked = i;
  [...suggestBox.children].forEach((el, n) => el.setAttribute("aria-selected", String(n === i)));
  field.setAttribute("aria-activedescendant", `hint-${i}`);
}
function follow(hint, newTab) {
  closeSuggest();
  typing = false;
  field.blur();
  if (hint.kind === "tab") send("activate", { id: hint.id });
  else send("go", { text: hint.url ?? hint.text, new_tab: newTab });
}
async function suggest() {
  const mine = ++asked, found = field.value.trim() ? await ask("suggest", { text: field.value }) : [];
  if (mine !== asked || document.activeElement !== field) return;
  if (!found?.length) return closeSuggest();
  hints = found;
  const look = { go: "globe", search: "search", tab: "tab", bookmark: "star", history: "clock" };
  suggestBox.replaceChildren(...hints.map((x, i) => {
    const src = x.url && siteIcons.get(hostOf(x.url)), note = { search: "webSearch", go: "goTo", tab: "switchTo" }[x.kind];
    return h("div", { class: "hint", role: "option", id: `hint-${i}`, onpointermove: () => picked !== i && pick(i), onpointerdown: e => { e.preventDefault(); follow(x, e.ctrlKey || e.button === 1); } },
      src ? h("img", { src, alt: "" }) : icon(look[x.kind]),
      h("span", { class: "title" }, x.kind === "search" ? x.text : x.kind === "go" ? shortUrl(x.url) : x.title || shortUrl(x.url)),
      h("span", { class: note ? "url note" : "url" }, `- ${note ? t(note) : shortUrl(x.url)}`));
  }));
  // The list grows out of the address bar, which stays visible on top of it.
  const inBar = field === address, r = (inBar ? $("where") : field.closest(".search")).getBoundingClientRect();
  Object.assign(suggestBox.style, { left: `${r.left}px`, top: `${inBar ? r.top - 2 : r.bottom + 6}px`, width: `${r.width}px` });
  suggestBox.classList.toggle("plain", !inBar);
  $("where").classList.toggle("open", inBar);
  suggestBox.hidden = false;
  field.setAttribute("aria-expanded", "true");
  pick(0);
  layout();
}

/** Makes a text field search and suggest: the address bar and the box on the new tab page. */
function bindField(el, { onFocus, onLeave }) {
  for (const [k, v] of Object.entries({ autocomplete: "off", spellcheck: "false", role: "combobox", "aria-expanded": "false", "aria-controls": "suggest", "aria-autocomplete": "list" })) el.setAttribute(k, v);
  el.onfocus = () => { closeMenu(); field = el; onFocus?.(); };
  el.onblur = () => { closeSuggest(); onLeave?.(); };
  el.oninput = () => { typing = el === address; suggest(); };
  el.onkeydown = e => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (!hints.length) return suggest();
      pick((picked + (e.key === "ArrowDown" ? 1 : -1) + hints.length) % hints.length);
      if (picked) el.value = hints[picked].url ?? hints[picked].text;
    } else if (e.key === "Escape") {
      e.preventDefault();
      if (!suggestBox.hidden) return closeSuggest();
      typing = false;
      if (el === address) drawBar(); else el.value = "";
      send("focus_page");
    } else if (e.key === "Enter") {
      e.preventDefault();
      if (hints.length && picked) return follow(hints[picked], e.altKey);
      if (el.value.trim()) follow({ text: el.value }, e.altKey);
    }
  };
}
bindField(address, {
  onFocus: () => { if (!typing) { const { url } = activeTab(); address.value = internal(url) === "start" ? "" : url; address.select(); } },
  onLeave: () => { typing = false; if (S) drawBar(); getSelection().removeAllRanges(); },
});
address.onpointerdown = () => { if (document.activeElement !== address) address.onpointerup = () => { address.onpointerup = null; if (address.selectionStart === address.selectionEnd) address.select(); }; };
$("where").onsubmit = e => e.preventDefault();

// --- find ---

function openFind() {
  if (internal(activeTab().url)) return;
  $("find").hidden = false;
  $("find").style.top = `${page.getBoundingClientRect().top + 1}px`;
  findText.focus();
  findText.select();
  if (findText.value) send("find", { text: findText.value });
  layout();
}
function closeFind(tell) {
  if ($("find").hidden) return;
  $("find").hidden = true;
  if (tell) send("find_stop");
  layout();
}
findText.oninput = debounce(150, () => send("find", { text: findText.value }));
$("find").onsubmit = e => e.preventDefault();
findText.onkeydown = e => {
  if (e.key === "Enter") send("find_step", { back: e.shiftKey });
  else if (e.key === "Escape") closeFind(true);
  else return;
  e.preventDefault();
};
function drawFind(changed) {
  if (changed) closeFind(false);
  const [at, count] = S.find ?? [0, 0];
  $("find-count").textContent = !findText.value ? "" : count > 0 ? `${Math.max(at, 1)} / ${count}` : t("noMatch");
}

// --- permission prompt ---

let shownPrompt = null;
function drawPrompt() {
  const p = S.prompts.find(x => x.tab === S.active), box = $("prompt");
  if (p?.id === shownPrompt) return;
  shownPrompt = p?.id ?? null;
  box.hidden = !p;
  if (!p) return;
  const answer = allow => () => { send("permission", { id: p.id, allow }); send("focus_page"); };
  box.replaceChildren(h("h2", { id: "prompt-text" }, t("wants", p.origin.replace("https://", ""), t("asks")[p.kind] ?? p.kind)),
    h("div", { class: "actions" }, button(t("allow"), answer(true), true), button(t("deny"), answer(false))));
  box.setAttribute("aria-labelledby", "prompt-text");
  const r = $("where").getBoundingClientRect();
  Object.assign(box.style, { left: `${r.left}px`, top: `${r.bottom + 6}px` });
}

// --- page area ---

let shownPage = "", live = [];
function drawPage() {
  const tab = activeTab(), own = internal(tab.url);
  const key = own ? `${tab.id} ${own} ${S.lang}` : `web ${tab.state === "off" ? tab.id : ""} ${S.lang}`;
  if (key !== shownPage) {
    shownPage = key;
    onMemory = null;
    const mine = (live = []), root = h("div", { class: "sheet" });
    page.replaceChildren(root);
    page.scrollTop = 0;
    if (own && own !== "start") page.focus();
    // A page that finished loading its data after it was left must not register anything.
    const onState = fn => { if (live === mine) { fn(); mine.push(fn); } };
    if (own) PAGES[own]?.(root, onState);
    else if (tab.state === "off") root.append(h("div", { class: "crash" }, h("h1", null, t("crashedTitle")), h("p", null, t("crashedText")), button(t("reload"), () => send("reload"), true)));
  } else for (const fn of live) fn();
}

// --- memory ---

let onMemory = null;
/** Runs only while the memory page is open. */
async function measure() {
  if (document.hidden || !onMemory) return;
  const d = await ask("energy");
  if (d) onMemory?.(d);
}

// --- bookmarks bar ---

let marks = [], marksVersion = -1;
async function loadMarks() {
  marksVersion = S.bookmarks_version;
  marks = await ask("bookmarks", { query: "" }) ?? [];
  const folders = Map.groupBy(marks, m => m.folder), open = (m, e) => go(m.url, e);
  $("marks").replaceChildren(
    ...(folders.get("") ?? []).slice().reverse().map(m => h("button", { title: `${m.title}\n${m.url}`, onclick: e => open(m, e), onauxclick: e => e.button === 1 && open(m, e) },
      siteIcons.get(hostOf(m.url)) ? picture(siteIcons.get(hostOf(m.url)), "") : icon("globe"), h("span", null, m.title || hostOf(m.url)))),
    ...[...folders].filter(([name]) => name).map(([name, items]) => h("button", { "aria-haspopup": "menu", onclick: e => {
      const r = e.currentTarget.getBoundingClientRect();
      openMenu(r.left, r.bottom + 2, items.map(m => ({ text: m.title || hostOf(m.url), img: siteIcons.get(hostOf(m.url)), icon: "globe", run: () => open(m) })));
    } }, icon("folder"), h("span", null, name))));
  drawMarks();
}
function drawMarks() {
  $("marks").hidden = !marks.length || !(S.settings.bookmark_bar || internal(activeTab().url) === "start");
  layout();
}

// --- state ---

function setText() {
  document.documentElement.lang = S.lang;
  face($("tab-search"), "dn", t("openTabs"));
  face($("new-tab"), "plus", `${t("newTab")} (Ctrl+T)`);
  $("tabs").setAttribute("aria-label", t("openTabs"));
  face($("back"), "back", `${t("back")} (Alt+←)`);
  face($("forward"), "forward", `${t("forward")} (Alt+→)`);
  face($("loads"), "down", t("downloads"));
  face($("menu"), "dots", t("menu"));
  face($("min"), "min", t("minimize"));
  face($("quit"), "quit", t("quit"));
  face($("find-prev"), "up", t("findPrev"));
  face($("find-next"), "dn", t("findNext"));
  face($("find-close"), "x", t("findClose"));
  $("zoom").title = t("zoomReset");
  for (const [el, key] of [[address, "address"], [findText, "find"]]) { el.placeholder = t(key); el.setAttribute("aria-label", t(key)); }
}

function draw(next) {
  const before = S, moved = before?.active !== next.active;
  S = next;
  if (before?.lang !== S.lang) setText();
  document.body.classList.toggle("private", activeTab().private);
  document.body.classList.toggle("max", S.maximized);
  if (moved) closeMenu();
  drawTabs();
  drawBar();
  drawFind(moved);
  drawPrompt();
  drawPage();
  if (marksVersion !== S.bookmarks_version) loadMarks(); else drawMarks();
  if (menuEl) zoomRow.sync?.();
  if (moved) tabEls.get(S.active)?.scrollIntoView({ inline: "nearest" });
  $("toasts").style.top = `${page.getBoundingClientRect().top + 12}px`;
  layout();
}

const toggleMarks = () => send("set", { change: { bookmark_bar: !S.settings.bookmark_bar } });
function setIcon({ id, src }) {
  const tab = S?.tabs.find(x => x.id === id);
  src ? icons.set(id, src) : icons.delete(id);
  if (src && tab && !tab.private) siteIcons.set(tab.host, src);
  drawIcon(id);
}
const UI = { focus_address: () => { address.focus(); address.select(); }, open_find: openFind, toggle_bookmark_bar: toggleMarks };
window.chrome.webview.addEventListener("message", ({ data: m }) => {
  if (m.t === "state") draw(m);
  else if (m.t === "icon") { setIcon(m); }
  else if (m.t === "ui") UI[m.what]();
  else if (m.t === "notice") notice(m.what, m.detail, m.private);
  else if (m.t === "reply") { waiting.get(m.id)?.(m.data); waiting.delete(m.id); }
});

for (const [id, run] of Object.entries({
  "new-tab": () => send("new_tab"),
  back: () => send("back"), forward: () => send("forward"), reload: e => send(activeTab().loading ? "stop" : "reload", { hard: e.shiftKey }),
  zoom: () => send("zoom", { how: "reset" }), star: () => send("bookmark"), loads: () => send("open_page", { page: "downloads" }),
  min: () => send("minimize"), max: () => send("maximize"), quit: () => send("close_window"),
  "find-prev": () => send("find_step", { back: true }), "find-next": () => send("find_step", { back: false }), "find-close": () => closeFind(true),
})) $(id).onclick = run;
let menuWasOpen = false; // pressing a menu's own button closes it
for (const [id, open] of [["menu", mainMenu], ["tab-search", tabList], ["site", siteMenu]]) {
  $(id).onpointerdown = () => { menuWasOpen = !!menuEl; };
  $(id).onclick = () => { if (!menuWasOpen) open(); menuWasOpen = false; };
}
$("tabs").onwheel = e => { $("tabs").scrollLeft += e.deltaY; };
document.addEventListener("pointerdown", e => { if (menuEl && !menuEl.contains(e.target)) closeMenu(); }, true);
document.addEventListener("contextmenu", e => { if (!e.target.closest("input[type=text]")) e.preventDefault(); });
addEventListener("blur", () => { closeMenu(); closeSuggest(); });
addEventListener("resize", () => { closeMenu(); closeSuggest(); if (S) fitTabs(); layout(); });
setInterval(measure, MEMORY_EVERY);
ask("icons").then(all => {
  for (const [host, src] of all ?? []) siteIcons.set(host, src);
  send("ready");
});
