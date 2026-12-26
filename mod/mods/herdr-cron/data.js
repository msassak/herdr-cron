// Data layer for herdr-cron: pure formatters and read-only CLI JSON queries.

import { exec, home } from "herdr";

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

async function execRaw(args, binRef, timeout = 10000) {
  const primary = binRef.path ?? "herdr-cron";
  try {
    const res = await exec(primary, args, { timeout });
    binRef.path = primary;
    return { res, notFound: false };
  } catch {
    const fallback = `${home()}/.local/bin/herdr-cron`;
    if (primary === fallback) {
      return { res: null, notFound: true };
    }
    try {
      const res = await exec(fallback, args, { timeout });
      binRef.path = fallback;
      return { res, notFound: false };
    } catch {
      return { res: null, notFound: true };
    }
  }
}

async function execCron(args, binRef) {
  const { res, notFound } = await execRaw(args, binRef, 10000);
  if (notFound) return { ok: false, data: null, error: null, notFound: true };
  return parseJsonResult(res);
}

/** Blocks until herdr-cron reports a change or `timeoutSec` elapses. */
export async function waitEvent(binRef, timeoutSec = 30) {
  const { res, notFound } = await execRaw(
    ["events", "--json", "--once", "--timeout", String(timeoutSec)],
    binRef,
    (timeoutSec + 10) * 1000
  );
  if (notFound) return { changed: false, notFound: true, failed: false };
  if (res.code !== 0) return { changed: false, notFound: false, failed: true };
  return {
    changed: (res.stdout ?? "").trim().length > 0,
    notFound: false,
    failed: false,
  };
}

export async function fetchSnapshot(binRef) {
  const [statusRes, checkRes, historyRes] = await Promise.all([
    execCron(["status", "--json"], binRef),
    execCron(["check", "--json", "--next", "1"], binRef),
    execCron(["history", "--json", "--per-job", "5"], binRef),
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
    };
  }

  return {
    notFound: false,
    status: statusRes.ok ? statusRes.data : null,
    statusError: statusRes.ok ? null : statusRes.error,
    check: checkRes.ok ? checkRes.data : null,
    checkError: checkRes.ok ? null : checkRes.error,
    history: historyRes.ok ? historyRes.data : null,
    historyError: historyRes.ok ? null : historyRes.error,
  };
}

export function configDirFor(snap) {
  const crontab = snap?.check?.crontab;
  if (typeof crontab === "string" && crontab.includes("/")) {
    const cleaned = crontab.replace(/\/+$/, "");
    const idx = cleaned.lastIndexOf("/");
    if (idx > 0) return cleaned.slice(0, idx);
    if (idx === 0) return "/";
  }
  return `${home()}/.config/herdr-cron`;
}

export function liveCronTerminals(allTerminals) {
  return (allTerminals ?? []).filter(
    (t) => t?.state === "live" && t?.labels?.["herdr-cron"] === "true"
  );
}

export function liveTerminalsForJob(liveTerminals, jobId) {
  const prefix = `${jobId}:`;
  return (liveTerminals ?? []).filter((t) =>
    String(t?.labels?.["herdr-cron-run"] ?? "").startsWith(prefix)
  );
}

export function runsForJob(historyRuns, jobId) {
  return (historyRuns ?? []).filter((r) => r.job === jobId);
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
      name: j.name ?? null,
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
  });
}
