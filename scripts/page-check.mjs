#!/usr/bin/env node
// The check of the page of a workspace in a real browser (Chrome, with no window), as a
// person meets it: each part of the page opens, and the browser sees no request that
// failed, no error in its console and no error text on the page.
//
//   node scripts/page-check.mjs <address>/home [--enter <one-time link>] [--has "<text>"]...
//   node scripts/page-check.mjs <address> --plain [--has "<text>"]...
//
// --enter opens a one-time link of a team first (the sign-in of a person). --has names a
// text that the page must show in one of its parts. --plain is for a page that is not
// the page of a workspace (the page that a person with no sign-in gets): it opens the
// address only. It needs Node 22 or later and
// Chrome or Chromium (CHROME names the program). Exit 0: clean. Exit 1: a finding, each
// one on a line. Exit 3: no browser on this computer.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const args = process.argv.slice(2);
const home = args.shift();
let enter = "", plain = false;
const has = [];
while (args.length) {
  const a = args.shift();
  if (a === "--enter") enter = args.shift();
  else if (a === "--plain") plain = true;
  else if (a === "--has") has.push(args.shift());
  else { console.error("page-check: no option " + a); process.exit(2); }
}
if (!home) { console.error("usage: page-check.mjs <address>/home [--enter <link>] [--has <text>]"); process.exit(2); }

const chrome = [process.env.CHROME, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/Applications/Chromium.app/Contents/MacOS/Chromium",
  "/usr/bin/google-chrome", "/usr/bin/google-chrome-stable", "/usr/bin/chromium", "/usr/bin/chromium-browser"].find((p) => p && existsSync(p));
if (!chrome || typeof WebSocket === "undefined") {
  console.error("page-check: " + (chrome ? "Node 22 or later is needed" : "no Chrome or Chromium here (CHROME names the program)"));
  process.exit(3);
}

const profile = mkdtempSync(join(tmpdir(), "dolton-page-"));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let child = null;
const end = (code) => { try { child?.kill(); } catch {} setTimeout(() => { try { rmSync(profile, { recursive: true, force: true }); } catch {} process.exit(code); }, 300); };
// Chrome with no window. It prints the address of its DevTools socket when it is ready.
const start = () => new Promise((resolve, reject) => {
  child = spawn(chrome, ["--headless=new", "--remote-debugging-port=0", "--user-data-dir=" + profile, "--no-first-run", "--no-default-browser-check",
    "--disable-gpu", "--window-size=1280,800", ...(process.platform === "linux" ? ["--no-sandbox"] : []), "about:blank"], { stdio: ["ignore", "ignore", "pipe"] });
  let text = "";
  const t = setTimeout(() => reject(new Error("Chrome did not start in 45 seconds")), 45000);
  child.stderr.on("data", (d) => { text += d; const m = text.match(/DevTools listening on (ws:\/\/\S+)/); if (m) { clearTimeout(t); resolve(m[1]); } });
  child.on("exit", () => { clearTimeout(t); reject(new Error("Chrome stopped at its start: " + text.slice(0, 300))); });
});
// (a computer with much load can be slow to start Chrome: a second try, then no more)
let wsUrl = "";
for (let i = 0; i < 2 && !wsUrl; i++) {
  wsUrl = await start().catch((e) => { console.error("page-check: " + e.message); try { child.kill(); } catch {} return ""; });
}
if (!wsUrl) { end(3); await sleep(2000); }

// (a check that does not end says so, and stops)
setTimeout(() => { console.log("NOT the check of the page did not end in 3 minutes"); end(1); }, 180000).unref();

const ws = new WebSocket(wsUrl);
await new Promise((r, j) => { ws.onopen = r; ws.onerror = () => j(new Error("no connection to Chrome")); });
let next = 0;
const waits = new Map();
const findings = [];
const seen = new Set();
const find = (line) => { if (!seen.has(line)) { seen.add(line); findings.push(line); } };
let part = "the start";
const asked = new Map();
ws.onmessage = (m) => {
  const v = JSON.parse(m.data);
  if (v.id && waits.has(v.id)) { const [ok, no] = waits.get(v.id); waits.delete(v.id); v.error ? no(new Error(v.error.message)) : ok(v.result); return; }
  const p = v.params || {};
  if (v.method === "Network.responseReceived" && p.response.status >= 400) find(part + ": " + p.response.status + " for " + new URL(p.response.url).pathname);
  // (a request that the page itself stops, for example at a change of its part, is no finding)
  if (v.method === "Network.requestWillBeSent") asked.set(p.requestId, p.request.url);
  if (v.method === "Network.loadingFailed" && !p.canceled && p.errorText !== "net::ERR_ABORTED") find(part + ": a request failed (" + p.errorText + (asked.has(p.requestId) ? " for " + new URL(asked.get(p.requestId)).pathname.replace(/\/t\/[^/]+\//, "/t/<token>/") : "") + ")");
  if (v.method === "Runtime.exceptionThrown") find(part + ": an error of the page: " + String(p.exceptionDetails?.exception?.description || p.exceptionDetails?.text).split("\n")[0]);
  if (v.method === "Runtime.consoleAPICalled" && p.type === "error") find(part + ": console.error: " + p.args.map((a) => a.value ?? a.description ?? "").join(" ").slice(0, 200));
};
const send = (method, params, sessionId) => new Promise((ok, no) => { const id = ++next; waits.set(id, [ok, no]); ws.send(JSON.stringify({ id, method, params, sessionId })); });

try {
  const { targetId } = await send("Target.createTarget", { url: "about:blank" });
  const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
  const tab = (method, params) => send(method, params || {}, sessionId);
  await tab("Network.enable"); await tab("Runtime.enable"); await tab("Page.enable");
  const js = async (expression) => (await tab("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })).result.value;
  const go = async (url) => { await tab("Page.navigate", { url }); for (let i = 0; i < 100 && (await js("document.readyState")) !== "complete"; i++) await sleep(100); await sleep(1200); };

  if (enter) { part = "the sign-in"; await go(enter); }
  part = "the page";
  await go(home);
  if (plain) {
    const text = await js("document.body.innerText");
    if (text.trim().length < 3) find("the page: it shows nothing");
    for (const t of has) if (!text.includes(t)) find("the page shows no text \"" + t + "\" (it shows: " + text.trim().slice(0, 160).replace(/\s+/g, " ") + ")");
    if (findings.length) { for (const f of findings) console.log("NOT " + f); end(1); }
    else { console.log("ok  the page in a browser: " + (await js("location.pathname"))); end(0); }
    await sleep(2000);
  }
  if (!(await js("location.pathname")).startsWith("/home")) find("the page: the browser is at " + (await js("location.pathname")) + ", not at /home");
  const parts = await js("[...document.querySelectorAll('nav a[href^=\"#\"], a[href^=\"#\"]')].map((a) => a.getAttribute('href')).filter((h, i, all) => /^#[a-z]+$/.test(h) && all.indexOf(h) === i)");
  if (!parts || parts.length < 4) find("the page: it shows " + (parts ? parts.length : 0) + " parts, fewer than 4");
  let all = "";
  for (const hash of parts || []) {
    part = "the part " + hash.slice(1);
    await js("location.hash = " + JSON.stringify(hash));
    await sleep(900);
    const text = await js("document.getElementById('main')?.innerText || ''");
    if (text.trim().length < 3) find(part + ": it shows nothing");
    const err = await js("[...document.querySelectorAll('#main .err')].map((e) => e.innerText).join(' | ')");
    if (err) find(part + ": the page says: " + err.slice(0, 200));
    all += "\n" + text;
  }
  all += "\n" + (await js("document.body.innerText"));
  for (const t of has) if (!all.includes(t)) find("the page shows no text \"" + t + "\"");
  if (findings.length) { for (const f of findings) console.log("NOT " + f); end(1); }
  else { console.log("ok  the page in a browser: " + (parts || []).map((h) => h.slice(1)).join(", ")); end(0); }
} catch (e) {
  console.log("NOT the check of the page itself failed: " + e.message);
  end(1);
}
