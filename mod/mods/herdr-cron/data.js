// Data layer for herdr-cron: pure parsers, formatters, and read-only CLI queries.

import { exec, home, readTextFile } from "herdr";

export function defaultConfigDir() {
  return `${home()}/.config/herdr-cron`;
}

export function dirname(path) {
  if (!path) return "";
  const cleaned = path.replace(/\/+$/, "");
  const idx = cleaned.lastIndexOf("/");
  if (idx <= 0) return idx === 0 ? "/" : "";
  return cleaned.slice(0, idx);
}

function joinPath(base, rel) {
  if (!rel) return base;
  if (rel.startsWith("/")) return rel;
  const parts = `${base}/${rel}`.split("/");
  const out = [];
  for (const part of parts) {
    if (!part || part === ".") continue;
    if (part === "..") {
      if (out.length > 0) out.pop();
    } else {
      out.push(part);
    }
  }
  return `/${out.join("/")}`;
}

function stripTomlComment(line) {
  let quote = null;
  let escaped = false;
  for (let i = 0; i < line.length; i++) {
    const ch = line[i];
    if (escaped) {
      escaped = false;
      continue;
    }
    if (quote === '"' && ch === "\\") {
      escaped = true;
      continue;
    }
    if (quote) {
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === "#") {
      return line.slice(0, i);
    }
  }
  return line;
}

function parseTomlString(raw) {
  const s = raw.trim();
  if (s.length < 2) return null;
  if (s.startsWith('"') && s.endsWith('"')) {
    try {
      return JSON.parse(s);
    } catch {
      return s.slice(1, -1);
    }
  }
  if (s.startsWith("'") && s.endsWith("'")) {
    return s.slice(1, -1);
  }
  return null;
}

/** Parses `crontab = "..."` from config.toml; defaults to `<configDir>/crontab`. */
export function parseConfigCrontab(tomlText, configDir) {
  const fallback = `${configDir}/crontab`;
  if (!tomlText) return fallback;
  for (const rawLine of tomlText.split(/\r?\n/)) {
    const line = stripTomlComment(rawLine).trim();
    if (!line || line.startsWith("[")) continue;
    const eq = line.indexOf("=");
    if (eq < 0) continue;
    const key = line.slice(0, eq).trim();
    if (key !== "crontab") continue;
    const val = parseTomlString(line.slice(eq + 1));
    if (val) return joinPath(configDir, val);
  }
  return fallback;
}

/** Parses non-empty, non-comment crontab lines into { [lineNumber]: { schedule, command } }. */
export function parseCrontabLines(text) {
  const map = {};
  if (!text) return map;
  const lines = text.split(/\r?\n/);
  for (let i = 0; i < lines.length; i++) {
    const trimmed = lines[i].trimStart();
    if (!trimmed || trimmed.startsWith("#")) continue;
    const match = trimmed.match(/^(\S+\s+\S+\s+\S+\s+\S+\s+\S+)\s+(.+)$/);
    if (!match) continue;
    map[i + 1] = {
      schedule: match[1].replace(/\s+/g, " "),
      command: match[2].trim(),
    };
  }
  return map;
}

function parseErrorStderr(stderr, code) {
  const trimmed = (stderr ?? "").trim();
  if (trimmed) {
    try {
      const parsed = JSON.parse(trimmed);
      if (parsed?.error?.message) {
        return {
          kind: parsed.error.kind ?? "error",
          message: String(parsed.error.message),
        };
      }
    } catch {
      // Fall through to raw stderr.
    }
    return { kind: "error", message: trimmed };
  }
  return { kind: "error", message: `herdr-cron exited with status ${code}` };
}

function parseJsonResult(res) {
  if (res.code === 0) {
    try {
      return { ok: true, data: JSON.parse(res.stdout), error: null, notFound: false };
    } catch (e) {
      return {
        ok: false,
        data: null,
        error: { kind: "error", message: `invalid JSON: ${e?.message ?? e}` },
        notFound: false,
      };
    }
  }
  return {
    ok: false,
    data: null,
    error: parseErrorStderr(res.stderr, res.code),
    notFound: false,
  };
}

async function execCron(args, binRef) {
  const primary = binRef.path ?? "herdr-cron";
  try {
    const res = await exec(primary, args, { timeout: 10000 });
    binRef.path = primary;
    return parseJsonResult(res);
  } catch {
    const fallback = `${home()}/.local/bin/herdr-cron`;
    if (primary === fallback) {
      return { ok: false, data: null, error: null, notFound: true };
    }
    try {
      const res = await exec(fallback, args, { timeout: 10000 });
      binRef.path = fallback;
      return parseJsonResult(res);
    } catch {
      return { ok: false, data: null, error: null, notFound: true };
    }
  }
}

export async function fetchSnapshot(binRef) {
  const configDir = defaultConfigDir();
  const configText = await readTextFile(`${configDir}/config.toml`).catch(() => null);
  const configuredCrontab = parseConfigCrontab(configText, configDir);

  const [statusRes, checkRes, historyRes] = await Promise.all([
    execCron(["status", "--json"], binRef),
    execCron(["check", "--json", "--next", "1"], binRef),
    execCron(["history", "--json", "--limit", "5"], binRef),
  ]);

  if (statusRes.notFound && checkRes.notFound && historyRes.notFound) {
    return {
      notFound: true,
      status: null,
      statusError: null,
      check: null,
      checkError: null,
      history: null,
      historyError: null,
      crontabPath: configuredCrontab,
      crontabLines: {},
      watchDirs: uniqueDirs([configDir, dirname(configuredCrontab)]),
    };
  }

  const crontabPath = checkRes.data?.crontab ?? configuredCrontab;
  const crontabText = await readTextFile(crontabPath).catch(() => null);
  const crontabLines = parseCrontabLines(crontabText);

  return {
    notFound: false,
    status: statusRes.ok ? statusRes.data : null,
    statusError: statusRes.ok ? null : statusRes.error,
    check: checkRes.ok ? checkRes.data : null,
    checkError: checkRes.ok ? null : checkRes.error,
    history: historyRes.ok ? historyRes.data : null,
    historyError: historyRes.ok ? null : historyRes.error,
    crontabPath,
    crontabLines,
    watchDirs: uniqueDirs([configDir, dirname(crontabPath)]),
  };
}

function uniqueDirs(dirs) {
  const seen = new Set();
  const out = [];
  for (const d of dirs) {
    if (d && !seen.has(d)) {
      seen.add(d);
      out.push(d);
    }
  }
  return out;
}

export function liveCronTerminals(allTerminals) {
  return (allTerminals ?? []).filter(
    (t) => t?.state === "live" && t?.labels?.["herdr-cron"] === "true"
  );
}

export function terminalKey(liveTerminals) {
  return liveTerminals
    .map((t) => `${t.address}:${t.labels?.["herdr-cron-run"] ?? ""}`)
    .sort()
    .join("|");
}

export function upcomingRuns(checkData) {
  const jobs = checkData?.jobs ?? [];
  return jobs
    .filter((j) => Array.isArray(j.next) && j.next.length > 0)
    .map((j) => ({
      id: j.id,
      line: j.line,
      command: j.command,
      at: j.next[0],
      atMs: Date.parse(j.next[0]),
    }))
    .filter((r) => Number.isFinite(r.atMs))
    .sort((a, b) => a.atMs - b.atMs);
}

export function formatRelative(iso, nowMs) {
  const target = typeof iso === "number" ? iso : Date.parse(iso);
  if (!Number.isFinite(target)) return "";
  const diffSec = Math.round((target - nowMs) / 1000);
  if (diffSec <= 0) return "now";
  if (diffSec < 60) return "in <1m";
  const mins = Math.round(diffSec / 60);
  if (mins < 60) return `in ${mins}m`;
  const hours = Math.floor(mins / 60);
  const remMins = mins % 60;
  if (hours < 24) return remMins > 0 ? `in ${hours}h ${remMins}m` : `in ${hours}h`;
  const days = Math.floor(hours / 24);
  const remHours = hours % 24;
  return remHours > 0 ? `in ${days}d ${remHours}h` : `in ${days}d`;
}

export function formatElapsed(startedMs, nowMs) {
  if (!Number.isFinite(startedMs)) return "";
  const sec = Math.max(0, Math.floor((nowMs - startedMs) / 1000));
  if (sec < 60) return `${sec}s`;
  const mins = Math.floor(sec / 60);
  const remSec = sec % 60;
  if (mins < 60) return `${mins}m ${remSec}s`;
  const hours = Math.floor(mins / 60);
  return `${hours}h ${mins % 60}m`;
}

const WEEKDAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

function pad2(n) {
  return n < 10 ? `0${n}` : `${n}`;
}

export function formatClockTime(iso, _timeZone, nowMs) {
  const ms = typeof iso === "number" ? iso : Date.parse(iso);
  if (!Number.isFinite(ms)) return "";
  const date = new Date(ms);
  const now = new Date(nowMs);
  const hours24 = date.getHours();
  const period = hours24 >= 12 ? "PM" : "AM";
  const hours12 = hours24 % 12 || 12;
  const clock = `${hours12}:${pad2(date.getMinutes())} ${period}`;
  const sameDay =
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate();
  if (sameDay) return clock;
  return `${WEEKDAYS[date.getDay()]} ${clock}`;
}

export function snapshotSignature(snap) {
  return JSON.stringify({
    notFound: snap.notFound,
    status: snap.status,
    statusError: snap.statusError,
    check: snap.check,
    checkError: snap.checkError,
    history: snap.history,
    historyError: snap.historyError,
    crontabPath: snap.crontabPath,
    crontabLines: snap.crontabLines,
  });
}
