import { spawn, spawnSync, execFileSync } from "node:child_process";
import { mkdtempSync, cpSync, readFileSync, statSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os"; import { join, dirname } from "node:path"; import { fileURLToPath } from "node:url";
const X_ = process.platform === "win32" ? ".exe" : "";
const base = {}; for (const k of ["PATH","Path","SystemRoot","SystemDrive","windir","ComSpec","PATHEXT","TEMP","TMP"]) if (process.env[k]) base[k] = process.env[k];
const here = dirname(fileURLToPath(import.meta.url)), P = { go: join(here, "go" + X_), rust: join(here, "rust" + X_) };
const root = mkdtempSync(join(tmpdir(), "bench-")), home = join(root, "home"); mkdirSync(home);
const env = { ...base, HOME: home, USERPROFILE: home, APPDATA: home, LOCALAPPDATA: home };
const now = () => performance.now();
const stat = (a) => { const s = [...a].sort((x, y) => x - y); return `${s[s.length >> 1].toFixed(1)} / ${s[Math.min(s.length - 1, Math.ceil(s.length * 0.9) - 1)].toFixed(1)}`; };
async function serve(bin, data) {
  const t0 = now(); const c = spawn(bin, ["serve", "--data-dir", data], { env, stdio: ["ignore", "pipe", "ignore"] });
  let out = ""; await new Promise((ok, no) => { c.on("exit", (x) => no(new Error("exit " + x))); c.stdout.on("data", (d) => { out += d; if (/^Orchestra API: .*\n[\s\S]*^Authorization: .*\n/m.test(out)) ok(); }); });
  const url = out.match(/^Orchestra API: (.*)$/m)[1].trim(), auth = out.match(/^Authorization: (.*)$/m)[1].trim();
  const get = async (p, o = {}) => { const r = await fetch(url + p, { ...o, headers: { Authorization: auth, ...(o.body ? { "Content-Type": "application/json" } : {}) } }); const t = await r.text(); if (!r.ok) throw new Error(p + " " + r.status + " " + t); return JSON.parse(t); };
  await get("/api/projects"); const ready = now() - t0;
  const mem = () => { if (X_) { const o = execFileSync("powershell", ["-NoProfile", "-Command", `$p=Get-Process -Id ${c.pid}; "$($p.WorkingSet64) $($p.PeakWorkingSet64)"`]).toString().trim().split(" "); return [+o[0] / 1048576, +o[1] / 1048576]; } const s = readFileSync(`/proc/${c.pid}/status`, "utf8"); return [+s.match(/VmRSS:\s+(\d+)/)[1] / 1024, +s.match(/VmHWM:\s+(\d+)/)[1] / 1024]; };
  const stop = () => new Promise((ok) => { c.removeAllListeners("exit"); c.on("exit", ok); c.kill(X_ ? "SIGKILL" : "SIGINT"); });
  return { url, token: auth.replace(/^Bearer /, ""), get, ready, mem, stop };
}
const proj = join(root, "project"); mkdirSync(proj); execFileSync("git", ["init", "-q", proj]);
const small = join(root, "small"), big = join(root, "big");
let s = await serve(P.go, small); const pid = (await s.get("/api/projects", { method: "POST", body: JSON.stringify({ path: proj }) })).id;
const sid = (await s.get(`/api/projects/${pid}/sessions`, { method: "POST", body: JSON.stringify({ player: "codex" }) })).id; await s.stop();
cpSync(small, big, { recursive: true });
writeFileSync(join(root, "fill.py"), `
import sqlite3,json,sys,glob,os
db=[f for f in glob.glob(sys.argv[1]+"/*") if os.path.isfile(f) and open(f,"rb").read(15)==b"SQLite format 3"][0]
c=sqlite3.connect(db); n=c.execute("select coalesce(max(seq),0) from events where session_id=?",(sys.argv[2],)).fetchone()[0]
for i in range(50000):
    t="message.user" if i%50==0 else "text.delta"
    c.execute("insert into events values(?,?,?)",(sys.argv[2],n+1+i,json.dumps({"seq":n+1+i,"text":"Line %d of a made-up answer about parsers, tests and files. "%i+("needle" if i%5000==7 else "")+"x"*(i%90),"time":1.7e9+i,"type":t})))
c.commit(); print(db, c.execute("select count(*) from events").fetchone())
`); console.log(execFileSync(X_ ? "python" : "python3", [join(root, "fill.py"), big, sid]).toString().trim());
const D = {}; for (const k of ["go", "rust"]) { D[k] = { small: join(root, k + "-small"), big: join(root, k + "-big"), ws: join(root, k + "-ws") }; cpSync(small, D[k].small, { recursive: true }); cpSync(big, D[k].big, { recursive: true }); mkdirSync(D[k].ws); spawnSync(P[k], ["init"], { cwd: D[k].ws, env }); }
const R = { go: {}, rust: {} }, add = (k, m, v) => (R[k][m] ??= []).push(v);
const both = async (n, f) => { for (let i = 0; i < n; i++) for (const k of i % 2 ? ["rust", "go"] : ["go", "rust"]) await f(k, i); };
await both(30, (k) => { for (const c of ["version", "status"]) { const t = now(); const r = spawnSync(P[k], [c], { cwd: D[k].ws, env }); if (r.status) throw new Error(k + c + r.stderr); add(k, `command ${c} (ms)`, now() - t); } });
await both(1, async (k) => { const t = now(); const x = await serve(P[k], D[k].big); add(k, "first start with 50,000 events, transcript written (ms)", now() - t); await x.stop(); });
await both(12, async (k) => { const x = await serve(P[k], D[k].small); add(k, "start until ready, small data (ms)", x.ready); await new Promise((r) => setTimeout(r, 150)); add(k, "memory after start (MB)", x.mem()[0]); await x.stop(); });
await both(6, async (k) => { const x = await serve(P[k], D[k].big); add(k, "start until ready, 50,000 events (ms)", x.ready);
  for (let i = 0; i < 40; i++) { const t = now(); await x.get(`/api/projects/${pid}/sessions`); add(k, "list of sessions (ms)", now() - t); }
  for (let i = 0; i < 4; i++) { const t = now(); const r = await x.get(`/api/projects/${pid}/search?q=needle`); add(k, "search in 50,000 events (ms)", now() - t); R[k].found = JSON.stringify(r).length; }
  for (let i = 0; i < 2; i++) await new Promise((ok, no) => { const t = now(); let n = 0; const w = new WebSocket(x.url.replace("http", "ws") + `/api/sessions/${sid}/events?after=0`, ["orchestra", "orchestra.token." + x.token]); w.onerror = no; w.onmessage = () => { if (!n++) add(k, "replay: first event (ms)", now() - t); if (n === 50000) { add(k, "replay of 50,000 events (ms)", now() - t); w.close(); ok(); } }; });
  add(k, "highest memory with 50,000 events (MB)", x.mem()[1]); await x.stop(); });
console.log("size (MB)", (statSync(P.go).size / 1e6).toFixed(1), (statSync(P.rust).size / 1e6).toFixed(1), "search answer bytes", R.go.found, R.rust.found);
for (const m of Object.keys(R.go)) if (m !== "found") console.log(m.padEnd(58), "Go", stat(R.go[m]).padStart(16), "  Rust", stat(R.rust[m]).padStart(16), " n", R.go[m].length);
