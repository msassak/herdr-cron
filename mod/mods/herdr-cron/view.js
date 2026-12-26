// Pure GPUI-kit view builders for the herdr-cron sidebar mod.

import { div, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import {
  formatClockTime,
  formatElapsed,
  formatRelative,
  liveTerminalsForJob,
  runsForJob,
  upcomingRuns,
} from "./data.js";

const CLOCK_ICON = "mods/herdr-cron/clock.svg";
const COPY_ICON = "mods/herdr-cron/copy.svg";
const CHECK_ICON = "mods/herdr-cron/check.svg";
const SPINNER_ICON = "mods/herdr-cron/spinner.svg";
const TERMINAL_ICON = "mods/herdr-cron/terminal.svg";

const STATUS_GREEN = "#22c55e";
const STATUS_RED = "#ef4444";

export function stateDotColor(snap, t) {
  if (!snap || snap.notFound) return t.muted;
  if (snap.statusError) return STATUS_RED;
  switch (snap.status?.runtime) {
    case "running":
      return STATUS_GREEN;
    case "stopped":
    case "unmanaged":
      return t.muted;
    case "failed":
      return STATUS_RED;
    case "no_gui":
    case "unverifiable":
      return t.working;
    default:
      return t.muted;
  }
}

function runtimeLabel(snap) {
  if (!snap) return "";
  if (snap.notFound) return "not found";
  if (snap.statusError) return "error";
  switch (snap.status?.runtime) {
    case "running":
      return "running";
    case "stopped":
      return "stopped";
    case "failed":
      return "failed";
    case "no_gui":
      return "no desktop";
    case "unverifiable":
      return "unknown";
    case "unmanaged":
      return "unmanaged";
    default:
      return "unknown";
  }
}

function sectionHeading(title, t) {
  return div()
    .px(4)
    .text_size(10.5)
    .font_semibold()
    .text_color(t.dim)
    .child(title);
}

function runStateGlyph(state, t) {
  switch (state) {
    case "succeeded":
      return { glyph: "✓", color: STATUS_GREEN };
    case "failed":
      return { glyph: "×", color: STATUS_RED };
    case "skipped":
      return { glyph: "–", color: t.muted };
    default:
      return { glyph: "•", color: t.working };
  }
}

function latestResultDotColor(runs, t) {
  const latest = runs.find(
    (r) => r.state !== "launching" && r.state !== "running"
  );
  if (!latest) return t.muted;
  switch (latest.state) {
    case "succeeded":
      return STATUS_GREEN;
    case "failed":
      return STATUS_RED;
    case "skipped":
      return t.muted;
    default:
      return t.working;
  }
}

function copyButton({ id, copied, tooltip, t, onClick }) {
  return h_flex()
    .id(id)
    .size(20)
    .flex_none()
    .items_center()
    .justify_center()
    .rounded(4)
    .text_color(copied ? STATUS_GREEN : t.dim)
    .hover((s) => s.bg(t.hover).text_color(t.foreground))
    .cursor_pointer()
    .tooltip(copied ? "Copied" : tooltip)
    .on_click(onClick)
    .child(svg(copied ? CHECK_ICON : COPY_ICON).size(12));
}

export function renderRail({ snap, t, onToggle }) {
  const label = runtimeLabel(snap);
  const dot = div()
    .size(6)
    .rounded_full()
    .bg(stateDotColor(snap, t))
    .absolute()
    .top(5)
    .right(6);

  return v_flex()
    .size_full()
    .bg(t.chrome)
    .border_t(1)
    .border_color(t.border)
    .pt(4)
    .pb(4)
    .items_center()
    .child(
      h_flex()
        .id("cron-rail-toggle")
        .relative()
        .w(32)
        .h(28)
        .items_center()
        .justify_center()
        .rounded(8)
        .text_color(t.muted)
        .hover((s) => s.bg(t.hover).text_color(t.foreground))
        .cursor_pointer()
        .tooltip(label ? `Cron · ${label}` : "Cron")
        .on_click(onToggle)
        .child(svg(CLOCK_ICON).size(14))
        .child(dot)
    );
}

export function renderToggleRow({ snap, expanded, t, onToggle }) {
  const color = stateDotColor(snap, t);
  const label = runtimeLabel(snap);
  const dot = div().size(6).rounded_full().flex_none().bg(color);

  return h_flex()
    .id("cron-toggle")
    .w_full()
    .h(28)
    .px(8)
    .gap(8)
    .items_center()
    .rounded(8)
    .text_size(13)
    .text_color(expanded ? t.foreground : t.muted)
    .hover((s) => s.bg(t.hover).text_color(t.foreground))
    .cursor_pointer()
    .on_click(onToggle)
    .child(svg(CLOCK_ICON).size(14).flex_none())
    .child(div().flex_1().min_w(0).truncate().child("Cron"))
    .when(Boolean(label), (el) =>
      el.child(
        div()
          .flex_none()
          .text_size(11)
          .text_color(color)
          .child(label)
      )
    )
    .child(dot);
}

function renderErrors(snap, t) {
  if (snap.notFound) {
    return v_flex()
      .px(6)
      .py(6)
      .gap(4)
      .rounded(6)
      .bg(t.surface)
      .child(
        div()
          .text_size(12)
          .font_semibold()
          .text_color(t.foreground)
          .child("herdr-cron not found")
      )
      .child(
        div()
          .text_size(11)
          .text_color(t.dim)
          .child("Install with: mise run install")
      );
  }

  const items = [];
  if (snap.checkError?.kind === "crontab") {
    items.push(
      v_flex()
        .px(6)
        .py(5)
        .gap(2)
        .rounded(6)
        .bg(t.surface)
        .text_size(11)
        .child(
          div()
            .text_color(STATUS_RED)
            .child("crontab has errors; scheduler keeps the last valid version")
        )
        .child(div().text_color(t.muted).child(snap.checkError.message))
    );
  } else if (snap.checkError) {
    items.push(
      div()
        .px(6)
        .py(4)
        .rounded(6)
        .bg(t.surface)
        .text_size(11)
        .text_color(STATUS_RED)
        .child(snap.checkError.message)
    );
  }

  if (snap.statusError && snap.statusError.message !== snap.checkError?.message) {
    items.push(
      div()
        .px(6)
        .py(4)
        .rounded(6)
        .bg(t.surface)
        .text_size(11)
        .text_color(STATUS_RED)
        .child(snap.statusError.message)
    );
  }

  return items.length ? v_flex().gap(5).children(items) : null;
}

function renderSchedule({ snap, nowMs, t, onOpenConfig }) {
  const timeZone = snap.check?.timezone ?? null;
  const items = upcomingRuns(snap.check);
  const rows = items.map((item, idx) => {
    const rel = formatRelative(item.atMs, nowMs);
    const clock = formatClockTime(item.atMs, timeZone, nowMs);
    const label = item.name || item.command;
    return h_flex()
      .id(`cron-sched-${idx}`)
      .w_full()
      .px(6)
      .py(3)
      .gap(6)
      .items_center()
      .rounded(6)
      .text_size(11.5)
      .when(Boolean(item.name), (el) => el.tooltip(item.command))
      .child(div().flex_none().text_color(t.foreground).child(rel))
      .child(div().flex_none().text_size(10.5).text_color(t.dim).child(clock))
      .child(
        div()
          .flex_1()
          .min_w(0)
          .truncate()
          .text_color(t.muted)
          .child(label)
      );
  });

  return v_flex()
    .gap(2)
    .child(
      h_flex()
        .w_full()
        .items_center()
        .child(div().flex_1().min_w(0).child(sectionHeading("SCHEDULE", t)))
        .child(
          h_flex()
            .id("cron-open-config")
            .size(20)
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(4)
            .text_color(t.dim)
            .hover((s) => s.bg(t.hover).text_color(t.foreground))
            .cursor_pointer()
            .tooltip("Open config folder")
            .on_click(onOpenConfig)
            .child(svg(TERMINAL_ICON).size(12))
        )
    )
    .when(rows.length === 0, (el) =>
      el.child(
        div()
          .px(6)
          .py(3)
          .text_size(11.5)
          .text_color(t.dim)
          .child(snap.checkError ? "Unavailable" : "No upcoming runs")
      )
    )
    .children(rows);
}

function renderJobLiveRow({ term, run, timeZone, nowMs, idx, t, onPeek }) {
  const startedMs = run?.started
    ? Date.parse(run.started)
    : typeof term.started_at === "number"
      ? term.started_at * 1000
      : NaN;
  const startedText = Number.isFinite(startedMs)
    ? formatClockTime(startedMs, timeZone, nowMs)
    : "";
  const elapsedText = Number.isFinite(startedMs)
    ? formatElapsed(startedMs, nowMs)
    : "";
  const meta = [startedText, elapsedText].filter(Boolean).join(" · ");

  return h_flex()
    .id(`cron-job-live-${idx}`)
    .w_full()
    .px(6)
    .py(3)
    .gap(6)
    .items_center()
    .rounded(6)
    .text_size(11)
    .hover((s) => s.bg(t.hover))
    .cursor_pointer()
    .tooltip("Click to peek terminal")
    .on_click(() => onPeek(term.address))
    .child(svg(SPINNER_ICON).size(11).flex_none().text_color(STATUS_GREEN).spin(900))
    .child(div().flex_1().min_w(0).truncate().text_color(STATUS_GREEN).child("running"))
    .when(Boolean(meta), (el) =>
      el.child(div().flex_none().text_size(10.5).text_color(t.dim).child(meta))
    );
}

function renderJobRunRow({
  run,
  jobIdx,
  runIdx,
  timeZone,
  expandedRuns,
  copiedKey,
  monoFont,
  nowMs,
  t,
  onToggleRun,
  onCopy,
}) {
  const runKey = `${run.job}:${run.scheduled}`;
  const copyKey = `out:${runKey}`;
  const { glyph, color } = runStateGlyph(run.state, t);
  const when = formatClockTime(run.scheduled, timeZone, nowMs);
  const hasBody = Boolean((run.output && run.output.trim()) || run.detail);
  const isOpen = hasBody && expandedRuns.has(runKey);
  const exitBadge =
    run.exit_code !== null && run.exit_code !== undefined && run.exit_code !== 0
      ? `exit ${run.exit_code}`
      : run.signal !== null && run.signal !== undefined
        ? `sig ${run.signal}`
        : null;

  const row = h_flex()
    .id(`cron-job-${jobIdx}-run-${runIdx}`)
    .w_full()
    .px(6)
    .py(3)
    .gap(6)
    .items_center()
    .rounded(6)
    .text_size(11)
    .when(hasBody, (el) =>
      el
        .hover((s) => s.bg(t.hover))
        .cursor_pointer()
        .on_click((_e, cx) => onToggleRun(runKey, cx))
    )
    .child(div().flex_none().text_color(color).child(glyph))
    .child(div().flex_1().min_w(0).truncate().text_color(t.muted).child(when))
    .when(Boolean(exitBadge), (el) =>
      el.child(div().flex_none().text_size(10.5).text_color(STATUS_RED).child(exitBadge))
    );

  if (!isOpen) return row;

  const outputText = [run.detail, run.output?.trimEnd()].filter(Boolean).join("\n");
  return v_flex()
    .gap(3)
    .child(row)
    .child(
      div()
        .relative()
        .mx(4)
        .p(6)
        .pr(28)
        .rounded(6)
        .bg(t.surface)
        .child(
          div()
            .text_size(10.5)
            .text_color(t.muted)
            .when(Boolean(monoFont), (d) => d.font_family(monoFont))
            .child(outputText)
        )
        .child(
          copyButton({
            id: `cron-copy-out-${jobIdx}-${runIdx}`,
            copied: copiedKey === copyKey,
            tooltip: "Copy output",
            t,
            onClick: (_e, cx) => {
              cx.stop_propagation();
              cx.write_to_clipboard(outputText);
              onCopy(copyKey, cx);
            },
          })
            .absolute()
            .top(4)
            .right(4)
            .bg(t.chrome)
        )
    );
}

function renderJobs({
  snap,
  liveTerminals,
  expandedJobs,
  expandedRuns,
  hoveredJob,
  copiedKey,
  monoFont,
  nowMs,
  t,
  onToggleJob,
  onHoverJob,
  onToggleRun,
  onPeek,
  onCopy,
}) {
  const jobs = snap.check?.jobs ?? [];
  const allRuns = snap.history?.runs ?? [];
  const timeZone = snap.check?.timezone ?? null;

  const byTerminal = new Map();
  for (const r of allRuns) {
    if (r.terminal) byTerminal.set(r.terminal, r);
  }

  const sections = jobs.map((job, jobIdx) => {
    const jobLive = liveTerminalsForJob(liveTerminals, job.id);
    const jobRuns = runsForJob(allRuns, job.id);
    const isRunning = jobLive.length > 0;
    const isOpen = expandedJobs.has(job.id);
    const cmdCopyKey = `cmd:${job.id}`;
    const showCopy = hoveredJob === job.id || copiedKey === cmdCopyKey;
    const dotColor = latestResultDotColor(jobRuns, t);

    const header = h_flex()
      .id(`cron-job-hdr-${jobIdx}`)
      .w_full()
      .h(24)
      .px(6)
      .gap(6)
      .items_center()
      .rounded(6)
      .text_size(11.5)
      .text_color(isOpen ? t.foreground : t.muted)
      .hover((s) => s.bg(t.hover).text_color(t.foreground))
      .cursor_pointer()
      .when(Boolean(job.name), (el) => el.tooltip(job.command))
      .on_hover((on, cx) => onHoverJob(job.id, on, cx))
      .on_click((_e, cx) => onToggleJob(job.id, cx))
      .child(div().flex_1().min_w(0).truncate().child(job.name || job.command))
      .when(showCopy, (el) =>
        el.child(
          copyButton({
            id: `cron-copy-cmd-${jobIdx}`,
            copied: copiedKey === cmdCopyKey,
            tooltip: "Copy command",
            t,
            onClick: (_e, cx) => {
              cx.stop_propagation();
              cx.write_to_clipboard(job.command);
              onCopy(cmdCopyKey, cx);
            },
          })
        )
      )
      .when(isRunning, (el) =>
        el.child(svg(SPINNER_ICON).size(12).flex_none().text_color(STATUS_GREEN).spin(900))
      )
      .child(div().size(6).rounded_full().flex_none().bg(dotColor));

    if (!isOpen) return header;

    const details = [];
    for (let i = 0; i < jobLive.length; i++) {
      const term = jobLive[i];
      details.push(
        renderJobLiveRow({
          term,
          run: byTerminal.get(term.address),
          timeZone,
          nowMs,
          idx: `${jobIdx}-${i}`,
          t,
          onPeek,
        })
      );
    }

    const pastRuns = jobRuns.filter(
      (r) => r.state !== "launching" && r.state !== "running"
    );
    for (let i = 0; i < pastRuns.length; i++) {
      details.push(
        renderJobRunRow({
          run: pastRuns[i],
          jobIdx,
          runIdx: i,
          timeZone,
          expandedRuns,
          copiedKey,
          monoFont,
          nowMs,
          t,
          onToggleRun,
          onCopy,
        })
      );
    }

    if (details.length === 0) {
      details.push(
        div()
          .px(6)
          .py(3)
          .text_size(11)
          .text_color(t.dim)
          .child("No runs yet")
      );
    }

    return v_flex()
      .gap(2)
      .child(header)
      .child(v_flex().pl(8).gap(2).children(details));
  });

  return v_flex()
    .gap(2)
    .child(sectionHeading("JOBS", t))
    .when(sections.length === 0, (el) =>
      el.child(
        div()
          .px(6)
          .py(3)
          .text_size(11.5)
          .text_color(t.dim)
          .child(snap.checkError ? "Unavailable" : "No jobs scheduled")
      )
    )
    .children(sections);
}

export function renderExpanded({
  snap,
  liveTerminals,
  expandedJobs,
  expandedRuns,
  hoveredJob,
  copiedKey,
  monoFont,
  nowMs,
  t,
  onToggle,
  onPeek,
  onToggleJob,
  onHoverJob,
  onToggleRun,
  onCopy,
  onOpenConfig,
}) {
  const bodyChildren = [];
  if (!snap) {
    bodyChildren.push(
      div().px(6).py(4).text_size(11.5).text_color(t.dim).child("Loading…")
    );
  } else {
    const errors = renderErrors(snap, t);
    if (errors) bodyChildren.push(errors);
    if (!snap.notFound) {
      bodyChildren.push(renderSchedule({ snap, nowMs, t, onOpenConfig }));
      bodyChildren.push(
        renderJobs({
          snap,
          liveTerminals,
          expandedJobs,
          expandedRuns,
          hoveredJob,
          copiedKey,
          monoFont,
          nowMs,
          t,
          onToggleJob,
          onHoverJob,
          onToggleRun,
          onPeek,
          onCopy,
        })
      );
    }
  }

  return v_flex()
    .size_full()
    .bg(t.chrome)
    .border_t(1)
    .border_color(t.border)
    .pt(4)
    .pb(4)
    .gap(4)
    .child(div().w_full().px(8).child(renderToggleRow({ snap, expanded: true, t, onToggle })))
    .child(
      v_flex()
        .id("cron-body")
        .flex_1()
        .min_h(0)
        .overflow_y_scrollbar()
        .pl(8)
        .pr(14)
        .pb(4)
        .gap(10)
        .children(bodyChildren)
    );
}

export function renderCollapsed({ snap, t, onToggle }) {
  return v_flex()
    .size_full()
    .bg(t.chrome)
    .border_t(1)
    .border_color(t.border)
    .px(8)
    .pt(4)
    .pb(4)
    .child(renderToggleRow({ snap, expanded: false, t, onToggle }));
}
