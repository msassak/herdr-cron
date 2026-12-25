// Pure GPUI-kit view builders for the herdr-cron sidebar mod.

import { div, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import {
  formatClockTime,
  formatElapsed,
  formatRelative,
  upcomingRuns,
} from "./data.js";

const CLOCK_ICON = "mods/herdr-cron/clock.svg";
const COPY_ICON = "mods/herdr-cron/copy.svg";
const CHECK_ICON = "mods/herdr-cron/check.svg";

export function stateDotColor(snap, t) {
  if (!snap || snap.notFound) return t.muted;
  if (snap.statusError) return t.working;
  switch (snap.status?.runtime) {
    case "running":
      return t.ansi2 ?? t.done;
    case "stopped":
    case "unmanaged":
      return t.muted;
    case "failed":
      return t.blocked;
    case "no_gui":
    case "unverifiable":
      return t.working;
    default:
      return t.working;
  }
}

function runtimeLabel(snap) {
  if (!snap) return "loading…";
  if (snap.statusError) return "unknown";
  switch (snap.status?.runtime) {
    case "running":
      return "running";
    case "stopped":
      return "stopped";
    case "failed":
      return "failed";
    case "no_gui":
      return "no desktop session";
    case "unverifiable":
      return "unknown";
    case "unmanaged":
      return "unmanaged";
    default:
      return "unknown";
  }
}

function startupHint(snap) {
  const s = snap?.status?.startup;
  if (!s || s === "enabled" || s === "unmanaged") return null;
  if (s === "missing") return "not installed";
  return `startup ${s}`;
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
      return { glyph: "✓", color: t.ansi2 ?? t.done };
    case "failed":
      return { glyph: "×", color: t.blocked };
    case "skipped":
      return { glyph: "–", color: t.muted };
    default:
      return { glyph: "•", color: t.working };
  }
}

export function renderRail({ snap, t, onToggle }) {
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
        .tooltip("Cron")
        .on_click(onToggle)
        .child(svg(CLOCK_ICON).size(14))
        .child(dot)
    );
}

export function renderToggleRow({ snap, expanded, t, onToggle }) {
  const dot = div().size(6).rounded_full().flex_none().bg(stateDotColor(snap, t));
  return h_flex()
    .id("cron-toggle")
    .w_full()
    .h(28)
    .px(8)
    .gap(9)
    .items_center()
    .rounded(8)
    .text_size(13)
    .text_color(expanded ? t.foreground : t.muted)
    .hover((s) => s.bg(t.hover).text_color(t.foreground))
    .cursor_pointer()
    .on_click(onToggle)
    .child(svg(CLOCK_ICON).size(14).flex_none())
    .child(div().flex_1().min_w(0).truncate().child("Cron"))
    .child(dot);
}

function renderHeader(snap, t) {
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

  const dotColor = stateDotColor(snap, t);
  const label = runtimeLabel(snap);
  const hint = startupHint(snap);

  const items = [
    h_flex()
      .px(4)
      .gap(6)
      .items_center()
      .text_size(11.5)
      .child(div().size(6).rounded_full().flex_none().bg(dotColor))
      .child(div().text_color(t.foreground).child(label))
      .when(Boolean(hint), (el) =>
        el.child(div().min_w(0).truncate().text_color(t.dim).child(`· ${hint}`))
      ),
  ];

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
            .text_color(t.blocked)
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
        .text_color(t.blocked)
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
        .text_color(t.blocked)
        .child(snap.statusError.message)
    );
  }

  return v_flex().gap(5).children(items);
}

function renderRunning({ liveTerminals, historyRuns, timeZone, nowMs, t, onPeek }) {
  if (!liveTerminals.length) return null;

  const byTerminal = new Map();
  for (const r of historyRuns) {
    if (r.terminal) byTerminal.set(r.terminal, r);
  }

  const rows = liveTerminals.map((term, idx) => {
    const run = byTerminal.get(term.address);
    const cmd =
      run?.command ||
      term.name ||
      term.title ||
      term.address;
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
      .id(`cron-live-${idx}`)
      .w_full()
      .px(6)
      .py(4)
      .gap(6)
      .items_center()
      .rounded(6)
      .text_size(11.5)
      .hover((s) => s.bg(t.hover))
      .cursor_pointer()
      .on_click(() => onPeek(term.address))
      .child(div().size(6).rounded_full().flex_none().bg(t.working))
      .child(div().flex_1().min_w(0).truncate().text_color(t.foreground).child(cmd))
      .when(Boolean(meta), (el) =>
        el.child(div().flex_none().text_size(10.5).text_color(t.dim).child(meta))
      );
  });

  return v_flex()
    .gap(2)
    .child(sectionHeading("RUNNING NOW", t))
    .children(rows);
}

function renderSchedule({ snap, monoFont, t }) {
  const jobs = snap.check?.jobs ?? [];
  const rows = jobs.map((job, idx) => {
    const expr = snap.crontabLines?.[job.line]?.schedule ?? "";
    return h_flex()
      .id(`cron-sched-${idx}`)
      .px(6)
      .py(3)
      .gap(6)
      .items_center()
      .rounded(6)
      .text_size(11.5)
      .when(Boolean(expr), (el) =>
        el.child(
          div()
            .flex_none()
            .text_size(10.5)
            .text_color(t.dim)
            .when(Boolean(monoFont), (d) => d.font_family(monoFont))
            .child(expr)
        )
      )
      .child(
        div()
          .flex_1()
          .min_w(0)
          .truncate()
          .text_color(t.muted)
          .child(job.command)
      );
  });

  return v_flex()
    .gap(2)
    .child(sectionHeading("SCHEDULE", t))
    .when(rows.length === 0, (el) =>
      el.child(
        div()
          .px(6)
          .py(3)
          .text_size(11.5)
          .text_color(t.dim)
          .child(snap.checkError ? "Unavailable" : "No jobs scheduled")
      )
    )
    .children(rows);
}

function renderNext({ snap, nowMs, t }) {
  const timeZone = snap.check?.timezone ?? null;
  const items = upcomingRuns(snap.check);
  const rows = items.map((item, idx) => {
    const rel = formatRelative(item.atMs, nowMs);
    const clock = formatClockTime(item.atMs, timeZone, nowMs);
    return h_flex()
      .id(`cron-next-${idx}`)
      .px(6)
      .py(3)
      .gap(6)
      .items_center()
      .rounded(6)
      .text_size(11.5)
      .child(div().flex_none().text_color(t.foreground).child(rel))
      .child(div().flex_none().text_size(10.5).text_color(t.dim).child(clock))
      .child(
        div()
          .flex_1()
          .min_w(0)
          .truncate()
          .text_color(t.muted)
          .child(item.command)
      );
  });

  return v_flex()
    .gap(2)
    .child(sectionHeading("NEXT", t))
    .when(rows.length === 0, (el) =>
      el.child(
        div()
          .px(6)
          .py(3)
          .text_size(11.5)
          .text_color(t.dim)
          .child("No upcoming runs")
      )
    )
    .children(rows);
}

function renderRecent({
  snap,
  expandedRuns,
  copiedRun,
  monoFont,
  nowMs,
  t,
  onToggleRun,
  onCopyRun,
}) {
  const timeZone = snap.check?.timezone ?? null;
  const runs = snap.history?.runs ?? [];

  const rows = runs.map((run, idx) => {
    const key = `${run.job}:${run.scheduled}`;
    const { glyph, color } = runStateGlyph(run.state, t);
    const when = formatClockTime(run.scheduled, timeZone, nowMs);
    const hasBody = Boolean((run.output && run.output.trim()) || run.detail);
    const isOpen = hasBody && expandedRuns.has(key);
    const exitBadge =
      run.exit_code !== null && run.exit_code !== undefined && run.exit_code !== 0
        ? `exit ${run.exit_code}`
        : run.signal !== null && run.signal !== undefined
          ? `sig ${run.signal}`
          : null;

    const row = h_flex()
      .id(`cron-recent-${idx}`)
      .w_full()
      .px(6)
      .py(3)
      .gap(6)
      .items_center()
      .rounded(6)
      .text_size(11.5)
      .when(hasBody, (el) =>
        el
          .hover((s) => s.bg(t.hover))
          .cursor_pointer()
          .on_click((_e, cx) => onToggleRun(key, cx))
      )
      .child(div().flex_none().text_color(color).child(glyph))
      .child(div().flex_none().text_size(10.5).text_color(t.dim).child(when))
      .child(
        div()
          .flex_1()
          .min_w(0)
          .truncate()
          .text_color(t.muted)
          .child(run.command)
      )
      .when(Boolean(exitBadge), (el) =>
        el.child(div().flex_none().text_size(10.5).text_color(t.blocked).child(exitBadge))
      );

    if (!isOpen) return row;

    const outputText = [run.detail, run.output?.trimEnd()].filter(Boolean).join("\n");
    const copied = copiedRun === key;
    return v_flex()
      .gap(3)
      .child(row)
      .child(
        div()
          .relative()
          .mx(6)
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
            h_flex()
              .id(`cron-copy-${idx}`)
              .absolute()
              .top(4)
              .right(4)
              .size(20)
              .items_center()
              .justify_center()
              .rounded(4)
              .bg(t.chrome)
              .text_color(copied ? (t.ansi2 ?? t.done) : t.dim)
              .hover((s) => s.bg(t.hover).text_color(t.foreground))
              .cursor_pointer()
              .tooltip(copied ? "Copied" : "Copy output")
              .on_click((_e, cx) => {
                cx.stop_propagation();
                cx.write_to_clipboard(outputText);
                onCopyRun(key, cx);
              })
              .child(svg(copied ? CHECK_ICON : COPY_ICON).size(12))
          )
      );
  });

  return v_flex()
    .gap(2)
    .child(sectionHeading("RECENT", t))
    .when(rows.length === 0, (el) =>
      el.child(
        div()
          .px(6)
          .py(3)
          .text_size(11.5)
          .text_color(t.dim)
          .child(snap.historyError ? snap.historyError.message : "No runs yet")
      )
    )
    .children(rows);
}

export function renderExpanded({
  snap,
  liveTerminals,
  expandedRuns,
  copiedRun,
  monoFont,
  nowMs,
  t,
  onToggle,
  onPeek,
  onToggleRun,
  onCopyRun,
}) {
  const bodyChildren = [];
  if (!snap) {
    bodyChildren.push(
      div().px(6).py(4).text_size(11.5).text_color(t.dim).child("Loading…")
    );
  } else {
    bodyChildren.push(renderHeader(snap, t));
    if (!snap.notFound) {
      const running = renderRunning({
        liveTerminals,
        historyRuns: snap.history?.runs ?? [],
        timeZone: snap.check?.timezone ?? null,
        nowMs,
        t,
        onPeek,
      });
      if (running) bodyChildren.push(running);
      bodyChildren.push(renderSchedule({ snap, monoFont, t }));
      bodyChildren.push(renderNext({ snap, nowMs, t }));
      bodyChildren.push(
        renderRecent({
          snap,
          expandedRuns,
          copiedRun,
          monoFont,
          nowMs,
          t,
          onToggleRun,
          onCopyRun,
        })
      );
    }
  }

  return v_flex()
    .size_full()
    .bg(t.chrome)
    .border_t(1)
    .border_color(t.border)
    .px(8)
    .pt(4)
    .pb(4)
    .gap(4)
    .child(renderToggleRow({ snap, expanded: true, t, onToggle }))
    .child(
      v_flex()
        .id("cron-body")
        .flex_1()
        .min_h(0)
        .overflow_y_scrollbar()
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
