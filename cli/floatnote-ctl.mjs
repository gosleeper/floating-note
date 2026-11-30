#!/usr/bin/env node
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import crypto from "node:crypto";

const APP_IDENTIFIER = "io.github.gosleeper.floatnote";
const PROFILE_POINTER = ".floatnote-active-profile";
const PROFILES_DIR = ".floatnote-profiles";
const PROFILE_PREFIX = "profile-";
const STATUS_DIR_NAME = "status.d";
const VALID_STATES = new Set(["running", "waiting", "done", "error"]);
const STATE_PRIORITY = { waiting: 0, error: 1, done: 2, running: 3 };
const ID_RE = /^[a-zA-Z0-9_-]{1,96}$/;
const DEFAULT_TTL_SEC = 3600;

function usage(exitCode = 0) {
  const text = `Usage:
  floatnote-ctl set --id <id> --agent <agent> --state <running|waiting|done|error> --msg <summary> [--ttl <sec>] [--data-dir <dir>]
  floatnote-ctl clear --id <id> [--data-dir <dir>]
  floatnote-ctl list [--json] [--all] [--data-dir <dir>]

Environment:
  FLOATNOTE_DATA_DIR   Override FloatNote data directory
`;
  (exitCode === 0 ? process.stdout : process.stderr).write(text);
  process.exit(exitCode);
}

function defaultAppDataRoot() {
  const platform = process.platform;
  if (platform === "win32") {
    const appData = process.env.APPDATA || path.join(os.homedir(), "AppData", "Roaming");
    return path.join(appData, APP_IDENTIFIER);
  }
  if (platform === "darwin") {
    return path.join(os.homedir(), "Library", "Application Support", APP_IDENTIFIER);
  }
  const xdg = process.env.XDG_DATA_HOME || path.join(os.homedir(), ".local", "share");
  return path.join(xdg, APP_IDENTIFIER);
}

function resolveDataDir(explicitDir) {
  const root = explicitDir || process.env.FLOATNOTE_DATA_DIR || defaultAppDataRoot();
  const pointerPath = path.join(root, PROFILE_POINTER);
  try {
    if (fs.existsSync(pointerPath)) {
      const profile = fs.readFileSync(pointerPath, "utf8").trim();
      if (profile.startsWith(PROFILE_PREFIX) && /^[a-zA-Z0-9-]+$/.test(profile)) {
        const candidate = path.join(root, PROFILES_DIR, profile);
        if (fs.existsSync(candidate) && fs.statSync(candidate).isDirectory()) {
          return candidate;
        }
      }
    }
  } catch {
    // Fall back to root if pointer cannot be read.
  }
  return root;
}

function sanitizeId(raw) {
  if (!raw || !ID_RE.test(raw)) {
    throw new Error(`Invalid --id "${raw ?? ""}". Only [a-zA-Z0-9_-] (1-96 chars) is allowed.`);
  }
  return raw;
}

function parseFlags(argv) {
  const flags = {};
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (!arg.startsWith("--")) {
      throw new Error(`Unexpected argument: ${arg}`);
    }
    const eq = arg.indexOf("=");
    if (eq !== -1) {
      flags[arg.slice(2, eq)] = arg.slice(eq + 1);
      continue;
    }
    const key = arg.slice(2);
    if (key === "json" || key === "all" || key === "help") {
      flags[key] = true;
      continue;
    }
    const val = argv[i + 1];
    if (val === undefined || val.startsWith("--")) {
      throw new Error(`Missing value for --${key}`);
    }
    flags[key] = val;
    i += 1;
  }
  return flags;
}

function atomicWriteJson(dir, filename, payload) {
  fs.mkdirSync(dir, { recursive: true });
  const target = path.join(dir, filename);
  const rand = crypto.randomBytes(4).toString("hex");
  const tmp = path.join(dir, `.${filename}.${process.pid}.${rand}.tmp`);
  const content = `${JSON.stringify(payload, null, 2)}\n`;
  let fd;
  try {
    fd = fs.openSync(tmp, "wx", 0o644);
    fs.writeFileSync(fd, content, "utf8");
    fs.fsyncSync(fd);
    fs.closeSync(fd);
    fd = undefined;
    for (let attempt = 0; ; attempt += 1) {
      try {
        fs.renameSync(tmp, target);
        break;
      } catch (renameErr) {
        const retryable = renameErr && ["EPERM", "EACCES", "EBUSY"].includes(renameErr.code);
        if (!retryable || attempt >= 4) throw renameErr;
        Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 15 * (attempt + 1));
      }
    }
  } catch (err) {
    if (fd !== undefined) {
      try { fs.closeSync(fd); } catch {}
    }
    try { fs.unlinkSync(tmp); } catch {}
    throw err;
  }
  return target;
}

function cmdSet(flags) {
  const id = sanitizeId(flags.id);
  const agent = String(flags.agent ?? "").trim();
  if (!agent) throw new Error("Missing required --agent");
  const state = String(flags.state ?? "").trim().toLowerCase();
  if (!VALID_STATES.has(state)) {
    throw new Error(`Invalid --state "${state}". Expected one of: running, waiting, done, error.`);
  }
  const summaryRaw = flags.msg ?? flags.summary ?? "";
  const summary = String(summaryRaw).replace(/[\r\n]+/g, " ").trim();
  if (!summary) throw new Error("Missing required --msg (or --summary)");

  const payload = {
    id,
    agent,
    state,
    summary,
    updated_at: Math.floor(Date.now() / 1000),
  };

  if (flags.ttl !== undefined) {
    const ttl = Number(flags.ttl);
    if (!Number.isInteger(ttl) || ttl <= 0) {
      throw new Error(`Invalid --ttl "${flags.ttl}". Expected a positive integer (seconds).`);
    }
    payload.ttl_sec = ttl;
  }

  const dataDir = resolveDataDir(flags["data-dir"]);
  const statusDir = path.join(dataDir, STATUS_DIR_NAME);
  atomicWriteJson(statusDir, `${id}.json`, payload);
}

function cmdClear(flags) {
  const id = sanitizeId(flags.id);
  const dataDir = resolveDataDir(flags["data-dir"]);
  const target = path.join(dataDir, STATUS_DIR_NAME, `${id}.json`);
  try {
    fs.unlinkSync(target);
  } catch (err) {
    if (err && err.code !== "ENOENT") throw err;
  }
}

function cmdList(flags) {
  const dataDir = resolveDataDir(flags["data-dir"]);
  const statusDir = path.join(dataDir, STATUS_DIR_NAME);
  const now = Math.floor(Date.now() / 1000);
  const items = [];

  if (fs.existsSync(statusDir)) {
    for (const entry of fs.readdirSync(statusDir, { withFileTypes: true })) {
      if (!entry.isFile() || entry.name.startsWith(".") || !entry.name.endsWith(".json")) {
        continue;
      }
      const stem = entry.name.slice(0, -5);
      const fullPath = path.join(statusDir, entry.name);
      try {
        const raw = fs.readFileSync(fullPath, "utf8").replace(/^\uFEFF/, "");
        const parsed = JSON.parse(raw);
        if (
          !parsed ||
          parsed.id !== stem ||
          !ID_RE.test(String(parsed.id || "")) ||
          !String(parsed.agent || "").trim() ||
          !VALID_STATES.has(parsed.state) ||
          typeof parsed.summary !== "string" ||
          typeof parsed.updated_at !== "number"
        ) {
          continue;
        }
        const ttl = Number.isInteger(parsed.ttl_sec) && parsed.ttl_sec > 0 ? parsed.ttl_sec : DEFAULT_TTL_SEC;
        const expired = now - parsed.updated_at > ttl;
        if (!flags.all && expired) continue;
        items.push({
          id: parsed.id,
          agent: parsed.agent,
          state: parsed.state,
          summary: parsed.summary,
          updated_at: parsed.updated_at,
          ttl_sec: ttl,
          expired,
        });
      } catch {
        // Fault-tolerant: skip malformed or unreadable files.
      }
    }
  }

  items.sort((a, b) => {
    const pa = STATE_PRIORITY[a.state] ?? 99;
    const pb = STATE_PRIORITY[b.state] ?? 99;
    if (pa !== pb) return pa - pb;
    if (b.updated_at !== a.updated_at) return b.updated_at - a.updated_at;
    return a.id.localeCompare(b.id);
  });

  if (flags.json) {
    process.stdout.write(`${JSON.stringify(items, null, 2)}\n`);
    return;
  }
  if (items.length === 0) {
    process.stdout.write("(no active agent statuses)\n");
    return;
  }
  for (const item of items) {
    const age = Math.max(0, now - item.updated_at);
    const exp = item.expired ? " [expired]" : "";
    process.stdout.write(`[${item.state.toUpperCase()}] ${item.id} (${item.agent}, ${age}s ago)${exp}: ${item.summary}\n`);
  }
}

function main() {
  const [cmd, ...rest] = process.argv.slice(2);
  if (!cmd || cmd === "-h" || cmd === "--help") usage(0);
  const flags = parseFlags(rest);
  if (flags.help) usage(0);

  if (cmd === "set") cmdSet(flags);
  else if (cmd === "clear") cmdClear(flags);
  else if (cmd === "list") cmdList(flags);
  else {
    process.stderr.write(`Unknown command: ${cmd}\n`);
    usage(1);
  }
}

try {
  main();
} catch (err) {
  process.stderr.write(`floatnote-ctl: ${err.message || err}\n`);
  process.exit(1);
}
