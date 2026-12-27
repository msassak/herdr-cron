// Data layer for herdr-cron: CLI JSON queries over pure parsers/formatters.

import { exec, home } from "herdr";
import { configDirFromCrontab, parseJsonResult } from "./pure.js";

export {
  formatClockTime,
  formatElapsed,
  formatRelative,
  liveCronTerminals,
  liveTerminalsForJob,
  runsForJob,
  snapshotSignature,
  terminalKey,
  upcomingRuns,
} from "./pure.js";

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
  return configDirFromCrontab(snap?.check?.crontab, home());
}
