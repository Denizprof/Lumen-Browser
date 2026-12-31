// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
// Starts a real Lumen window with a throwaway profile and drives it over the DevTools protocol.
import { spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const EXE = process.env.LUMEN_EXE ?? fileURLToPath(new URL("../target/debug/lumen.exe", import.meta.url));
const CALL_MS = 6000;
export const sleep = ms => new Promise(done => setTimeout(done, ms));

/** Polls until `check` returns something truthy. */
export async function until(what, check, ms = 12000) {
  const end = Date.now() + ms;
  let last;
  while (Date.now() < end) {
    try {
      last = await check();
      if (last) return last;
    } catch (e) {
      last = e;
    }
    await sleep(60);
  }
  throw new Error(`timed out: ${what} (last: ${last})`);
}

class Session {
  constructor(socket) {
    this.socket = socket;
    this.calls = new Map();
    this.next = 0;
    socket.onmessage = ({ data }) => {
      const m = JSON.parse(data);
      this.calls.get(m.id)?.(m);
      this.calls.delete(m.id);
    };
  }
  static open(url) {
    return new Promise((done, fail) => {
      const socket = new WebSocket(url);
      socket.onopen = () => done(new Session(socket));
      socket.onerror = () => fail(new Error(`cannot connect to ${url}`));
    });
  }
  call(method, params = {}) {
    return new Promise((done, fail) => {
      const id = ++this.next;
      // A frozen or crashed page never answers.
      const timer = setTimeout(() => fail(new Error(`no answer: ${method} ${params.expression ?? ""}`)), CALL_MS);
      this.calls.set(id, m => (clearTimeout(timer), m.error ? fail(new Error(m.error.message)) : done(m.result)));
      this.socket.send(JSON.stringify({ id, method, params }));
    });
  }
  async eval(expression, userGesture = false) {
    const r = await this.call("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true, userGesture });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  }
  close() {
    this.socket.close();
  }
}

export class Lumen {
  static async start({ dir = mkdtempSync(join(tmpdir(), "lumen-e2e-")), port = 9400 + Math.floor(Math.random() * 500), url } = {}) {
    const app = new Lumen();
    Object.assign(app, { dir, port, sessions: new Map(), log: "" });
    app.process = spawn(EXE, ["--data-dir", dir, ...(url ? [url] : [])], {
      env: { ...process.env, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}` },
    });
    app.process.stderr.on("data", d => (app.log += d));
    app.exited = new Promise(done => app.process.on("exit", done));
    app.ui = await until("the interface", async () => {
      for (const target of await app.targets()) {
        const s = await app.session(target);
        if (await s.eval("typeof S !== 'undefined' && S !== null")) return s;
      }
    }, 25000);
    return app;
  }
  async targets() {
    const list = await (await fetch(`http://127.0.0.1:${this.port}/json`)).json();
    return list.filter(x => x.type === "page");
  }
  async session(target) {
    if (!this.sessions.has(target.id)) this.sessions.set(target.id, await Session.open(target.webSocketDebuggerUrl));
    return this.sessions.get(target.id);
  }
  /** The DevTools session of the page whose address contains `part`. */
  async page(part) {
    return until(`a page at ${part}`, async () => {
      const target = (await this.targets()).find(x => x.url.includes(part));
      return target && this.session(target);
    });
  }
  state() {
    return this.ui.eval("S");
  }
  async tab() {
    const s = await this.state();
    return s.tabs.find(x => x.id === s.active);
  }
  send(t, data = {}) {
    return this.ui.eval(`send(${JSON.stringify(t)}, ${JSON.stringify(data)})`);
  }
  async go(url, newTab = false) {
    await this.send("go", { text: url, new_tab: newTab });
    return until(`loading ${url}`, async () => {
      const tab = await this.tab();
      return tab.url.startsWith(url) && !tab.loading && tab.title && tab;
    });
  }
  async quit() {
    await this.send("close_window").catch(() => {});
    const code = await Promise.race([this.exited, sleep(8000).then(() => "timeout")]);
    for (const s of this.sessions.values()) s.close();
    if (code === "timeout") this.process.kill();
    return code;
  }
  async remove() {
    await until("the profile to be released", () => (rmSync(this.dir, { recursive: true, force: true }), true), 15000).catch(e => console.warn(e.message));
  }
}

/** A small local site; `routes` maps paths to HTML or to a request handler. */
export async function serve(routes) {
  const server = createServer((req, res) => {
    const route = routes[req.url.split("?")[0]];
    if (typeof route === "function") return route(req, res);
    res.writeHead(route ? 200 : 404, { "content-type": "text/html; charset=utf-8" });
    res.end(route ?? "<title>404</title>");
  });
  await new Promise(done => server.listen(0, "127.0.0.1", done));
  return { url: `http://127.0.0.1:${server.address().port}`, close: () => { server.closeAllConnections(); server.close(); } };
}
