// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
// End-to-end tests: `cargo build && node e2e/run.mjs [name filter]`. Needs Node 22 or newer.
// Suites use separate profiles and run at the same time.
import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { runInNewContext } from "node:vm";
import { Lumen, serve, sleep, until } from "./harness.mjs";

const tall = "<p>line</p>".repeat(300);
let slow = null; // a download that waits for the test
const site = await serve({
  "/": "<title>Home</title><a id=link href=/two>two</a>",
  "/two": "<title>Two</title>needle needle needle",
  "/tall": `<title>Tall</title>${tall}`,
  "/form": "<title>Form</title><input id=field>",
  "/popup": `<title>Popup</title><script>const open2 = () => { window.child = open("/child"); }</script>`,
  "/child": "<title>Child</title><script>document.title = opener ? 'Has opener' : 'No opener'</script>",
  "/spa": "<title>Spa</title>",
  "/file.txt": (req, res) => { res.writeHead(200, { "content-type": "application/octet-stream", "content-disposition": "attachment; filename=lumen-e2e.txt" }); res.end("hello"); },
  "/slow.bin": (req, res) => { res.writeHead(200, { "content-type": "application/octet-stream", "content-length": 2000000, "content-disposition": "attachment; filename=lumen-e2e-slow.bin" }); res.write(Buffer.alloc(1000000)); slow = res; },
});

async function withLumen(run, options) {
  const app = await Lumen.start(options);
  try {
    await run(app);
    assert.equal(await app.quit(), 0, "clean exit");
    assert.equal(app.log, "", "nothing logged to stderr");
  } finally {
    await app.quit();
    await app.remove();
  }
}
const click = (app, selector) => app.ui.eval(`document.querySelector(${JSON.stringify(selector)}).click()`);

const suites = {
  async "tabs and navigation"() {
    await withLumen(async app => {
      assert.equal((await app.tab()).url, "lumen://start");
      const home = await app.go(`${site.url}/`);
      await (await app.page(`${site.url}/`)).eval("document.getElementById('link').click()", true);
      await until("following a link", async () => (await app.tab()).title === "Two");
      assert.ok((await app.state()).can_back);
      await click(app, "#back");
      await until("going back", async () => (await app.tab()).title === "Home");
      await click(app, "#forward");
      await until("going forward", async () => (await app.tab()).title === "Two");

      await app.go(`${site.url}/tall`, true);
      let s = await app.state();
      assert.deepEqual(s.tabs.map(x => x.title), ["Two", "Tall"]);
      const tall = s.active;
      await app.send("move", { id: tall, target: home.id });
      await until("moving a tab", async () => (await app.state()).tabs[0].id === tall);
      await app.send("group", { id: tall, group: "work" });
      await app.send("pin", { id: home.id, on: true });
      await until("pinned tabs come first", async () => (await app.state()).tabs[0].id === home.id);
      assert.equal(await app.ui.eval("document.querySelector('.chip').textContent"), await app.ui.eval("t('work')"));

      await app.send("close", { id: tall });
      await until("closing", async () => (await app.state()).tabs.length === 1);
      await app.send("reopen");
      s = await until("reopening", async () => { const x = await app.state(); return x.tabs.length === 2 && x; });
      assert.ok((await app.tab()).url.endsWith("/tall"));
      assert.equal((await app.tab()).group, "work");
      for (const x of s.tabs) await app.send("close", { id: x.id });
      await until("the last tab becomes a new one", async () => { const x = await app.state(); return x.tabs.length === 1 && x.tabs[0].url === "lumen://start"; });
    });
  },

  async "sleeping and switching off"() {
    await withLumen(async app => {
      const form = await app.go(`${site.url}/form`);
      const formPage = await app.page("/form");
      await formPage.eval("field.value = 'draft'; window.mark = 1");
      const tall = await app.go(`${site.url}/tall`, true);
      await (await app.page("/tall")).eval("scrollTo(0, 900)");
      await app.send("new_tab");
      await app.send("keep_awake", { id: tall.id, on: true });
      await app.send("sleep_all");
      await until("the form sleeps", async () => (await app.state()).tabs.find(x => x.id === form.id).state === "asleep");
      assert.equal((await app.state()).tabs.find(x => x.id === tall.id).state, "awake", "kept awake");
      await app.send("activate", { id: form.id });
      await until("waking", async () => (await app.tab()).state === "active");
      assert.equal(await formPage.eval("field.value + mark"), "draft1", "a sleeping page keeps its content");
    });
  },

  async "session, history and private tabs"() {
    const dir = mkdtempSync(join(tmpdir(), "lumen-e2e-"));
    const first = await Lumen.start({ dir });
    await first.go(`${site.url}/tall`);
    await first.send("set", { change: { saver: "maximum" } });
    await first.go(`${site.url}/two`, true);
    await first.send("bookmark");
    await until("bookmarking", async () => (await first.state()).bookmarked);
    await (await first.page("/two")).eval("history.pushState({}, '', '/pushed')");
    await until("in-page navigation", async () => (await first.tab()).url.endsWith("/pushed"));
    await first.send("new_tab", { private: true });
    await until("a private tab", async () => (await first.tab()).private);
    await first.go(`${site.url}/spa`);
    assert.ok((await first.tab()).private, "navigation stays private");
    await (await first.page("/spa")).eval("document.cookie = 'secret=1'");
    const urls = async (app, q, query = "") => (await app.ui.eval(`ask("${q}", { query: ${JSON.stringify(query)} })`)).map(x => new URL(x.url).pathname);
    assert.deepEqual((await urls(first, "history")).sort(), ["/pushed", "/tall", "/two"], "private pages are not recorded");
    const titles = (await first.ui.eval(`ask("history", { query: "" })`)).map(x => x.title);
    assert.ok(titles.includes("Tall") && !titles.includes("New tab"), `history keeps the pages' own titles: ${titles}`);
    const kinds = (await first.ui.eval(`ask("suggest", { text: "tall" })`)).map(x => x.kind);
    assert.ok(!kinds.includes("tab"), "normal tabs are not suggested in a private one");
    await first.send("go", { text: `${site.url}/spa`, new_tab: true });
    await until("a second private tab", async () => (await first.tab()).url.endsWith("/spa"));
    assert.ok((await first.tab()).private, "what a private tab opens stays private");
    await first.send("close", {});
    assert.equal(await first.quit(), 0);

    await withLumen(async app => {
      const s = await app.state();
      assert.deepEqual(s.tabs.map(x => [new URL(x.url).pathname, x.state === "off"]), [["/tall", s.active !== s.tabs[0].id], ["/pushed", s.active !== s.tabs[1].id]]);
      assert.equal(s.settings.saver, "maximum");
      assert.deepEqual(await urls(app, "bookmarks"), ["/two"]);
      await app.go(`${site.url}/spa`, true);
      assert.equal(await (await app.page("/spa")).eval("document.cookie"), "", "private cookies are gone");
      await app.send("clear", { range: "hour", history: true, downloads: true, cookies: true, cache: true });
      await until("clearing history", async () => (await urls(app, "history")).length === 0);
    }, { dir });
  },

  async "page requests"() {
    await withLumen(async app => {
      await app.go(`${site.url}/popup`);
      const opener = await app.page("/popup");
      await opener.eval("open2()");
      await until("unrequested pop-ups are blocked", () => app.ui.eval("[...document.querySelectorAll('.toast')].length > 0"));
      assert.equal((await app.state()).tabs.length, 1);
      await opener.eval("open2()", true);
      await until("a requested window opens as a tab", async () => (await app.tab()).title === "Has opener");
      await opener.eval("child.close()");
      await until("a page may close its own window", async () => (await app.state()).tabs.length === 1);

      await opener.eval("location.href = 'file:///C:/Windows/win.ini'").catch(() => {});
      await sleep(400);
      assert.ok((await app.tab()).url.endsWith("/popup"), "pages cannot open local files");
      await opener.eval("window.chrome?.webview?.postMessage?.({ t: 'new_tab' }); 1").catch(() => {});
      await sleep(200);
      assert.equal((await app.state()).tabs.length, 1, "pages cannot command the browser");

      await opener.eval("window.answer = ''; navigator.geolocation.getCurrentPosition(() => answer = 'ok', e => answer = 'code' + e.code); 1", true);
      const prompt = await until("a permission prompt", async () => (await app.state()).prompts[0]);
      assert.equal(prompt.kind, "location");
      assert.ok(await app.ui.eval("!document.getElementById('prompt').hidden"));
      await app.ui.eval("document.querySelectorAll('#prompt button')[1].click()");
      await until("the refusal reaches the page", async () => (await opener.eval("answer")) === "code1");
      assert.deepEqual(Object.values((await app.state()).settings.permissions), [false]);
    });
  },

  async "downloads"() {
    const files = [];
    try {
      await withLumen(async app => {
        await app.go(`${site.url}/`);
        const page = await app.page(`${site.url}/`);
        await page.eval("location.href = '/file.txt'");
        await until("a finished download", async () => (await app.state()).downloads.some(d => d.state === "done"));
        const [row] = await app.ui.eval(`ask("downloads")`);
        files.push(row.path);
        assert.equal(readFileSync(row.path, "utf8"), "hello");
        await page.eval("location.href = '/slow.bin'", true);
        const prompt = await until("asking about several downloads", async () => (await app.state()).prompts[0]);
        assert.equal(prompt.kind, "downloads");
        await app.send("permission", { id: prompt.id, allow: true });
        const live = await until("a running download", async () => (await app.state()).downloads.find(d => d.received >= 500000));
        assert.equal(live.total, 2000000);
        const id = (await app.state()).active;
        await app.send("new_tab");
        await until("the download keeps its tab awake", async () => (await app.state()).tabs.find(x => x.id === id).blocker === "download");
        await app.send("download_cancel", { id: live.id });
        await until("cancelling", async () => (await app.state()).downloads.find(d => d.id === live.id).state === "canceled");
        await until("the tab may sleep again", async () => (await app.state()).tabs.find(x => x.id === id).blocker === null);
        const slowRow = (await app.ui.eval(`ask("downloads")`)).find(d => d.id === live.id);
        assert.equal(slowRow.state, "canceled");
        assert.ok(!existsSync(slowRow.path));
        await app.send("open_page", { page: "downloads" });
        await until("the list shows both", () => app.ui.eval("document.querySelectorAll('#page .row').length === 2"));
      });
    } finally {
      slow?.destroy();
      for (const f of files) rmSync(f, { force: true });
    }
  },

  async "address bar, find, zoom and pages"() {
    await withLumen(async app => {
      await app.go(`${site.url}/two`);
      await app.ui.eval("mainMenu()");
      assert.ok(await app.ui.eval("JSON.parse(sentLayout).holes.length === 1"), "a menu cuts a hole");
      await app.ui.eval("closeMenu()");
      assert.ok(await app.ui.eval("JSON.parse(sentLayout).holes.length === 0"));

      await app.ui.eval("openFind(); findText.value = 'needle'; send('find', { text: 'needle' })");
      await until("counting matches", async () => (await app.state()).find?.[1] === 3);
      await app.send("find_step", { back: false });
      await until("the next match", async () => (await app.state()).find?.[0] === 2);
      await app.ui.eval("closeFind(true)");
      await app.send("zoom", { how: "in" });
      await until("zooming", async () => Math.abs((await app.state()).zoom - 1.1) < 0.001);
      assert.equal(await app.ui.eval("document.getElementById('zoom').hidden"), false);

      const hints = await app.ui.eval(`ask("suggest", { text: "two" })`);
      assert.deepEqual(hints.map(x => x.kind), ["search", "history"]);
      for (const page of ["history", "bookmarks", "downloads", "energy", "settings", "start"]) {
        await app.send("open_page", { page });
        await until(`the ${page} page`, () => app.ui.eval(`internal(activeTab().url) === "${page}" && !!document.querySelector("#page h1")`));
      }
      const energy = await app.ui.eval(`ask("energy")`);
      assert.ok(energy.total > 20e6 && energy.rows.some(r => r.kind === "page" && r.tabs.length === 1));

      for (const [lang, word] of [["en", "Settings"], ["tr", "Ayarlar"]]) {
        await app.send("set", { change: { language: lang } });
        await app.send("open_page", { page: "settings" });
        await until(`the interface in ${lang}`, () => app.ui.eval(`document.querySelector("#page h1").textContent === "${word}"`));
      }
      await app.send("set", { change: { search: "http://bad" } });
      await sleep(200);
      assert.equal((await app.state()).settings.search, "https://duckduckgo.com/?q={0}", "bad search addresses are refused");
      await app.send("set", { change: { theme: "light" } });
      await until("the light theme", () => app.ui.eval("matchMedia('(prefers-color-scheme: light)').matches"));
      await app.send("set", { change: { theme: "dark" } });
      await until("the dark theme", () => app.ui.eval("matchMedia('(prefers-color-scheme: dark)').matches"));
      await app.send("fullscreen");
      await until("full screen", async () => (await app.state()).fullscreen);
      await app.send("fullscreen");
      await until("leaving full screen", async () => !(await app.state()).fullscreen);
    });
  },

  async "crashes and a second start"() {
    await withLumen(async app => {
      await app.go(`${site.url}/two`);
      (await app.page("/two")).call("Page.crash").catch(() => {});
      await until("the crashed page is reported", () => app.ui.eval("activeTab().state === 'off' && !!document.querySelector('#page h1')"));
      await click(app, "#page .btn.main");
      await until("reloading a crashed page", async () => (await app.tab()).state === "active" && (await app.tab()).title === "Two" && !(await app.tab()).loading);
      const { spawn } = await import("node:child_process");
      const second = spawn(app.process.spawnfile, ["--data-dir", app.dir, `${site.url}/tall`]);
      assert.equal(await new Promise(done => second.on("exit", done)), 0);
      await until("the address opens in the first window", async () => (await app.tab()).title === "Tall");
      assert.equal((await app.state()).tabs.length, 2);
    });
  },

  async "a crashed interface"() {
    await withLumen(async app => {
      await app.go(`${site.url}/two`);
      app.ui.call("Page.crash").catch(() => {});
      await until("the interface comes back", async () => {
        for (const target of await app.targets()) {
          if (target.url.includes(site.url)) continue;
          const next = await app.session(target);
          if (await next.eval("typeof S === 'object' && S?.tabs.length === 1").catch(() => false)) return (app.ui = next);
        }
      });
      assert.equal((await app.tab()).title, "Two", "the page survives");
      await app.send("new_tab");
      await until("the new interface works", async () => (await app.state()).tabs.length === 2);
    });
  },

  async "translations"() {
    const source = readFileSync(new URL("../ui/i18n.js", import.meta.url), "utf8");
    const { en, tr } = runInNewContext(`${source}\nTEXT`);
    const shape = o => Object.entries(o).flatMap(([k, v]) => (typeof v === "object" ? shape(v).map(x => `${k}.${x}`) : [`${k}:${typeof v}`])).sort();
    assert.deepEqual(shape(tr), shape(en));
    const code = ["base", "pages", "app"].map(f => readFileSync(new URL(`../ui/${f}.js`, import.meta.url), "utf8")).join("\n");
    for (const [, key] of code.matchAll(/\bt\("([^"]+)"/g)) assert.ok(key in en, `missing text: ${key}`);
  },
};

const wanted = Object.entries(suites).filter(([name]) => name.includes(process.argv[2] ?? ""));
let failed = 0;
const queue = [...wanted];
await Promise.all(Array.from({ length: 3 }, async () => {
  for (let next; (next = queue.shift()); ) {
    const [name, run] = next, start = Date.now();
    try {
      await run();
      console.log(`ok    ${name} (${((Date.now() - start) / 1000).toFixed(1)} s)`);
    } catch (e) {
      failed++;
      console.log(`FAIL  ${name}\n${e.stack}`);
    }
  }
}));
site.close();
console.log(failed ? `${failed} of ${wanted.length} failed` : `${wanted.length} passed`);
process.exit(failed ? 1 : 0);
