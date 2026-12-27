import test from "node:test";
import assert from "node:assert/strict";
import {
  configDirFromCrontab,
  formatClockTime,
  formatElapsed,
  formatRelative,
  liveCronTerminals,
  liveTerminalsForJob,
  parseErrorStderr,
  parseJsonResult,
  runsForJob,
  snapshotSignature,
  terminalKey,
  upcomingRuns,
} from "../mods/herdr-cron/pure.js";

test("parseErrorStderr parses hc-shaped JSON errors and raw fallback", () => {
  assert.deepEqual(
    parseErrorStderr('{"error":{"kind":"crontab","message":"line 1: bad"}}', 1),
    { kind: "crontab", message: "line 1: bad" }
  );
  assert.deepEqual(parseErrorStderr("plain failure\n", 2), {
    kind: "error",
    message: "plain failure",
  });
  assert.deepEqual(parseErrorStderr("", 7), {
    kind: "error",
    message: "herdr-cron exited with status 7",
  });
});

test("parseJsonResult handles ok, invalid JSON, and nonzero exit", () => {
  const ok = parseJsonResult({ code: 0, stdout: '{"runs":[]}', stderr: "" });
  assert.equal(ok.ok, true);
  assert.deepEqual(ok.data, { runs: [] });

  const bad = parseJsonResult({ code: 0, stdout: "{not json", stderr: "" });
  assert.equal(bad.ok, false);
  assert.match(bad.error.message, /invalid JSON/);

  const fail = parseJsonResult({
    code: 1,
    stdout: "",
    stderr: '{"error":{"kind":"config","message":"missing"}}',
  });
  assert.equal(fail.ok, false);
  assert.deepEqual(fail.error, { kind: "config", message: "missing" });
});

test("configDirFromCrontab resolves parent dir or falls back to home", () => {
  assert.equal(
    configDirFromCrontab("/Users/me/.config/herdr-cron/crontab", "/Users/me"),
    "/Users/me/.config/herdr-cron"
  );
  assert.equal(
    configDirFromCrontab("/opt/cron/my.tab", "/Users/me"),
    "/opt/cron"
  );
  assert.equal(
    configDirFromCrontab(null, "/Users/me"),
    "/Users/me/.config/herdr-cron"
  );
});

test("live terminal filtering and job matching", () => {
  const all = [
    { address: "t1", state: "live", labels: { "herdr-cron": "true", "herdr-cron-run": "jobA:100" } },
    { address: "t2", state: "finished", labels: { "herdr-cron": "true", "herdr-cron-run": "jobA:90" } },
    { address: "t3", state: "live", labels: {} },
  ];
  const live = liveCronTerminals(all);
  assert.deepEqual(live.map((t) => t.address), ["t1"]);
  assert.deepEqual(liveTerminalsForJob(live, "jobA").map((t) => t.address), ["t1"]);
  assert.deepEqual(liveTerminalsForJob(live, "jobB"), []);
  assert.equal(terminalKey(live), "t1:jobA:100");
  assert.deepEqual(
    runsForJob([{ job: "jobA", scheduled: "1" }, { job: "jobB", scheduled: "2" }], "jobA"),
    [{ job: "jobA", scheduled: "1" }]
  );
});

test("upcomingRuns sorts soonest first and preserves job names", () => {
  const items = upcomingRuns({
    jobs: [
      { id: "b", name: "Later", line: 2, command: "echo b", next: ["2026-12-26T15:00:00Z"] },
      { id: "a", name: null, line: 1, command: "echo a", next: ["2026-12-26T14:05:00Z"] },
      { id: "c", name: "Never", line: 3, command: "echo c", next: [] },
    ],
  });
  assert.deepEqual(
    items.map((i) => ({ id: i.id, name: i.name })),
    [
      { id: "a", name: null },
      { id: "b", name: "Later" },
    ]
  );
});

test("time formatters produce 12-hour AM/PM and relative strings", () => {
  const now = new Date(2026, 11, 26, 13, 5, 0).getTime(); // Sat Dec 26 1:05 PM local
  const sameDay = new Date(2026, 11, 26, 14, 1, 0).getTime();
  const midnight = new Date(2026, 11, 26, 0, 5, 0).getTime();
  const prevDay = new Date(2026, 11, 25, 9, 1, 0).getTime(); // Fri Dec 25 9:01 AM local

  assert.equal(formatClockTime(sameDay, null, now), "2:01 PM");
  assert.equal(formatClockTime(midnight, null, now), "12:05 AM");
  assert.equal(formatClockTime(prevDay, null, now), "Fri 9:01 AM");

  assert.equal(formatRelative(now - 1000, now), "now");
  assert.equal(formatRelative(now + 30_000, now), "in <1m");
  assert.equal(formatRelative(now + 10 * 60_000, now), "in 10m");
  assert.equal(formatRelative(now + 135 * 60_000, now), "in 2h 15m");
  assert.equal(formatElapsed(now - 95_000, now), "1m 35s");
});

test("snapshotSignature detects changes deterministically", () => {
  const base = {
    notFound: false,
    status: { runtime: "running" },
    statusError: null,
    check: { jobs: [] },
    checkError: null,
    history: { runs: [] },
    historyError: null,
  };
  assert.equal(snapshotSignature(base), snapshotSignature({ ...base }));
  assert.notEqual(
    snapshotSignature(base),
    snapshotSignature({ ...base, status: { runtime: "stopped" } })
  );
});
