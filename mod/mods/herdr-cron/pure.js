// Pure parsers, matchers, and formatters for the herdr-cron Herdr mod (no I/O).

export function parseErrorStderr(stderr, code) {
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

export function parseJsonResult(res) {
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

export function configDirFromCrontab(crontab, homeDir) {
  if (typeof crontab === "string" && crontab.includes("/")) {
    const cleaned = crontab.replace(/\/+$/, "");
    const idx = cleaned.lastIndexOf("/");
    if (idx > 0) return cleaned.slice(0, idx);
    if (idx === 0) return "/";
  }
  return `${homeDir}/.config/herdr-cron`;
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
