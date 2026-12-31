// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
"use strict";
// Lumen's own pages. Each builder fills `root`; functions passed to `onState` run on every
// state from Rust for as long as the page is shown, and stop when it returns false.
const go = (url, e) => send("go", { text: url, new_tab: !!(e?.ctrlKey || e?.button === 1) });
const button = (text, run, main) => h("button", { class: main ? "btn main" : "btn", onclick: run }, text);

const ENGINES = {
  DuckDuckGo: "https://duckduckgo.com/?q={0}", Google: "https://www.google.com/search?q={0}", Bing: "https://www.bing.com/search?q={0}",
  Startpage: "https://www.startpage.com/sp/search?query={0}", Brave: "https://search.brave.com/search?q={0}", Ecosia: "https://www.ecosia.org/search?q={0}",
};

/** Title bar of an own page, with a search box when `hint` is given. */
function topBar(title, hint, load, extra) {
  const box = hint && h("input", { type: "text", placeholder: hint, "aria-label": hint, spellcheck: "false", oninput: debounce(120, () => load(box.value.trim())) });
  return h("header", { class: "top" }, h("h1", null, title), box ? h("label", { class: "find" }, icon("search"), box) : h("span"), extra ?? h("span"));
}
const card = (...rows) => h("div", { class: "card" }, ...rows);
const empty = key => card(h("p", null, t(key)));

const PAGES = {
  start(root) {
    root.className = "ntp";
    if (activeTab().private) {
      root.append(h("div", { class: "about-private" }, h("h1", null, t("privateTitle")), h("p", null, t("privateText"))));
      return;
    }
    const box = h("input", { type: "text", placeholder: t("address"), "aria-label": t("address") });
    bindField(box, {});
    root.append(h("h1", { class: "wordmark" }, "Lumen"), h("label", { class: "search" }, icon("search"), box));
  },

  history(root) {
    listPage(root, "history", "searchHistory", (rows, list, query) => {
      if (!rows?.length) return list.append(h("h2", null, t("today")), empty(query ? "nothingFound" : "noHistory"));
      for (const [day, items] of Map.groupBy(rows, r => dayName(new Date(r.last)))) {
        list.append(h("h2", null, day), card(...items.map(r => entry(r, h("time", null, clock(new Date(r.last))), () => send("remove_visit", { url: r.url })))));
      }
    }, button(t("clearData"), () => send("open_page", { page: "settings" })));
  },

  bookmarks(root) {
    listPage(root, "bookmarks", "searchBookmarks", (rows, list, query) => {
      if (!rows?.length) return list.append(h("h2", null, t("bookmarks")), empty(query ? "nothingFound" : "noBookmarksYet"));
      for (const [folder, items] of Map.groupBy(rows, r => r.folder)) {
        list.append(h("h2", null, folder || t("bookmarks")), card(...items.map(r => entry(r, null, () => send("remove_bookmark", { url: r.url })))));
      }
    });
  },

  async downloads(root, onState) {
    const list = h("div", { class: "body" });
    root.append(topBar(t("downloads")), h("div", { class: "cols" }, list));
    let stored = await ask("downloads") ?? [], drawn = "";
    onState(() => {
      const live = new Map(S.downloads.map(d => [d.id, d]));
      const older = stored.filter(d => !live.has(d.id)).map(d => ({ ...d, name: d.path.split(/[\\/]/).pop(), received: d.total }));
      const rows = [...S.downloads, ...older], now = JSON.stringify(rows);
      if (now === drawn) return;
      drawn = now;
      const forget = id => { stored = stored.filter(d => d.id !== id); send("download_forget", { id }); };
      const days = Map.groupBy(rows, d => dayName(new Date(d.started ?? d.id.slice(0, 28))));
      list.replaceChildren(...rows.length ? [...days].flatMap(([day, items]) => [h("h2", null, day), card(...items.map(d => downloadRow(d, forget)))]) : [h("h2", null, t("downloads")), empty("noDownloads")]);
    });
  },

  energy(root, onState) {
    const sum = h("div", { class: "setting" }), awake = card(), list = card();
    root.append(topBar(t("energy")), h("div", { class: "cols" }, h("div", { class: "body" },
      h("h2", null, t("total")), card(sum), h("h2", null, t("stayingAwake")), awake, h("h2", null, t("processes")), list)));
    const text = h("span"), note = h("small");
    sum.append(h("span", null, text, note), button(t("sleepAll"), () => send("sleep_all")));
    onMemory = d => {
      if (!root.isConnected) return;
      text.textContent = t("energyText", bytes(d.total));
      note.textContent = t("ofMachine", bytes(d.machine - d.available), bytes(d.available), bytes(d.machine));
      const rows = d.rows.filter(r => r.bytes).sort((a, b) => b.bytes - a.bytes);
      list.replaceChildren(...rows.map(r => {
        const tabs = r.tabs.map(id => S.tabs.find(x => x.id === id)).filter(Boolean);
        return h("div", { class: "row" }, tabs[0] ? picture(iconOf(tabs[0]), tabs[0].host) : icon("gauge"),
          h("div", { class: "main-text" }, h("span", { class: "title" }, tabs.length ? tabs.map(tabTitle).join(", ") : t(r.kind))), h("span", { class: "num" }, bytes(r.bytes)));
      }));
    };
    onState(() => {
      const kept = S.tabs.filter(x => ["keep-awake", "audio", "capture", "download"].includes(x.blocker));
      awake.replaceChildren(...kept.length ? kept.map(x => h("div", { class: "row" }, picture(iconOf(x), x.host),
        h("div", { class: "main-text" }, h("span", { class: "title" }, tabTitle(x)), h("span", { class: "sub" }, t(x.blocker))),
        x.blocker === "keep-awake" && button(t("forget"), () => send("keep_awake", { id: x.id, on: false })))) : [h("p", null, t("none"))]);
    });
    measure();
  },

  settings(root, onState) {
    const set = (key, value) => send("set", { change: { [key]: value } });
    const line = (text, note, control) => h("label", { class: "setting" }, h("span", null, text, note && h("small", null, note)), control);
    const choice = (key, options) => {
      const el = h("select", { class: "box", onchange: () => set(key, el.value) }, Object.entries(options).map(([v, name]) => h("option", { value: v }, name)));
      onState(() => { el.value = S.settings[key]; });
      return el;
    };
    const toggle = key => {
      const el = h("input", { type: "checkbox", class: "switch", role: "switch", onchange: () => set(key, el.checked) });
      onState(() => { el.checked = S.settings[key]; });
      return el;
    };
    const sections = [
      ["appearance", card(line(t("theme"), null, choice("theme", { system: t("system"), light: t("light"), dark: t("dark") })),
        line(t("markBar"), t("markBarText"), toggle("bookmark_bar")),
        line(t("language"), null, choice("language", { system: t("system"), en: "English", tr: "Türkçe" })))],
      ["search", card(...searchSetting(set, line, onState))],
      ["performance", card(line(t("saverWhen"), t("saverText"), choice("saver", { relaxed: t("relaxed"), balanced: t("balanced"), maximum: t("maximum") })))],
      ["startup", card(line(t("restoreSession"), t("restoreText"), toggle("restore_session")))],
      ["privacy", card(line(t("tracking"), t("trackingText"), choice("tracking", { off: t("trackOff"), balanced: t("trackBalanced"), strict: t("trackStrict") })))],
      ["permissions", permissionList(onState)],
      ["clearData", clearForm()],
      ["downloads", card(line(t("ask"), null, toggle("ask_where_to_save")))],
      ["importTitle", importList()],
      ["about", card(h("p", null, t("version", S.version)), h("p", null, t("credit")))],
    ].map(([key, body]) => ({ key, head: h("h2", null, t(key)), body }));
    root.append(topBar(t("settings")), h("div", { class: "cols" },
      h("nav", { class: "side" }, sections.map(x => h("button", { onclick: () => x.head.scrollIntoView({ block: "start" }) }, t(x.key)))),
      h("div", { class: "body" }, sections.flatMap(x => [x.head, x.body]))));
  },
};

function entry(r, before, remove) {
  const row = h("div", { class: "row" }, before, picture(siteIcons.get(hostOf(r.url)), hostOf(r.url)),
    h("div", { class: "main-text" },
      h("button", { class: "title", title: r.url, onclick: e => go(r.url, e), onauxclick: e => e.button === 1 && go(r.url, e) }, r.title || shortUrl(r.url)),
      h("span", { class: "sub" }, hostOf(r.url))));
  const drop = h("button", { class: "round small", onclick: () => { remove(); row.remove(); } });
  face(drop, "x", t("remove"));
  row.append(drop);
  return row;
}

/** A searchable page of rows. */
function listPage(root, what, hint, draw, extra) {
  const list = h("div", { class: "body history" });
  let latest = 0;
  const load = async query => {
    const mine = ++latest, rows = await ask(what, { query });
    if (mine !== latest) return;
    list.replaceChildren();
    draw(rows, list, query);
  };
  root.append(topBar(t(what), t(hint), load, extra), h("div", { class: "cols" }, list));
  load("");
}

function downloadRow(d, forget) {
  const live = d.state === "running" || d.state === "paused";
  const size = live && d.total > 0 ? `${bytes(d.received)} / ${bytes(d.total)}` : d.received > 0 ? bytes(d.received) : "";
  const act = (name, key, data) => button(t(key), () => send(name, { id: d.id, ...data }));
  return h("div", { class: "row" },
    icon("down"),
    h("div", { class: "main-text stack" }, h("span", { class: "title" }, d.name), h("span", { class: "sub" }, [t(d.state), size].filter(Boolean).join(", ")),
      d.dangerous && d.state === "done" && h("small", null, t("program")),
      live && h("div", { class: "bar" }, h("i", { style: `width:${d.total > 0 ? (d.received / d.total) * 100 : 0}%` }))),
    d.state === "running" && act("download_pause", "pause", { on: true }),
    (d.state === "paused" || (d.state === "interrupted" && d.can_resume)) && act("download_pause", "resume", { on: false }),
    live && act("download_cancel", "cancel"),
    d.state === "done" && !d.dangerous && act("download_open", "open"),
    d.state === "done" && act("download_show", "show"),
    !live && button(t("remove"), () => forget(d.id)));
}

function searchSetting(set, line, onState) {
  const known = v => Object.values(ENGINES).includes(v);
  const own = h("input", { class: "box wide", type: "text", spellcheck: "false" });
  const ownLine = line(t("customText"), null, h("span", { class: "actions" }, own, button(t("save"), () => set("search", own.value.trim()))));
  const pick = h("select", { class: "box", onchange: () => {
    ownLine.hidden = pick.value !== "";
    if (pick.value) set("search", pick.value); else own.focus();
  } }, Object.entries(ENGINES).map(([name, v]) => h("option", { value: v }, name)), h("option", { value: "" }, t("custom")));
  let shown = null;
  onState(() => {
    if (S.settings.search === shown) return;
    shown = S.settings.search;
    pick.value = known(shown) ? shown : "";
    own.value = shown;
    ownLine.hidden = known(shown);
  });
  return [line(t("engine"), null, pick), ownLine];
}

function permissionList(onState) {
  const list = card();
  onState(() => {
    const all = Object.entries(S.settings.permissions);
    list.replaceChildren(...all.length ? all.map(([key, allow]) => {
      const [kind, origin] = key.split("|");
      return h("div", { class: "row" },
        h("div", { class: "main-text" }, h("span", { class: "title" }, origin), h("span", { class: "sub" }, `${t(allow ? "allowed" : "denied")}: ${t("asks")[kind] ?? kind}`)),
        button(t("forget"), () => send("forget_permission", { key })));
    }) : [h("p", null, t("noPermissions"))]);
  });
  return list;
}

function clearForm() {
  const range = h("select", { class: "box", "aria-label": t("range") }, ["hour", "day", "week", "month", "all"].map(v => h("option", { value: v }, t(v))));
  const run = button(t("clear"), () => send("clear", { range: range.value, ...Object.fromEntries(Object.entries(boxes).map(([k, b]) => [k, b.checked])) }), true);
  const check = on => h("input", { type: "checkbox", checked: on, onchange: () => { run.disabled = !Object.values(boxes).some(b => b.checked); } });
  const boxes = { history: check(true), downloads: check(false), cookies: check(false), cache: check(true) };
  const label = (key, text) => h("label", null, boxes[key], text);
  return card(h("div", { class: "checks" }, label("history", t("history")), label("downloads", t("downloadList")), label("cookies", t("cookies")), label("cache", t("cache"))),
    h("div", { class: "actions" }, range, run));
}

function importList() {
  const list = card();
  ask("sources").then(sources => list.append(...sources?.length ? sources.map((s, index) => {
    const note = h("span", { class: "sub" }, s.profile);
    const run = button(t("importRun"), async () => {
      run.disabled = true;
      note.textContent = t("importing");
      const r = await ask("import", { index, history: true, bookmarks: true });
      note.textContent = r.ok ? t("imported", r.bookmarks, r.history) : t("importFailed");
      run.disabled = false;
    });
    return h("div", { class: "row" }, h("div", { class: "main-text stack" }, h("span", { class: "title" }, s.browser), note), run);
  }) : [h("p", null, t("noBrowsers"))]));
  return list;
}
