// herdr-cron sidebar section: read-only view of scheduler status, schedule,
// running jobs, upcoming runs, and recent history.

import { View } from "gpui-kit";
import {
  checking,
  layout,
  run,
  setShared,
  settings,
  shared,
  terminals,
  theme,
  window,
} from "herdr";
import {
  configDirFor,
  fetchSnapshot,
  liveCronTerminals,
  snapshotSignature,
  terminalKey,
  waitEvent,
} from "./data.js";
import { renderCollapsed, renderExpanded, renderRail } from "./view.js";

const COLLAPSED_PX = 37;
const RAIL_THRESHOLD = 160;
const EVENT_TIMEOUT_SEC = 30;
const HIDDEN_POLL_MS = 2000;
const RETRY_DELAY_MS = 5000;

function findById(node, id) {
  if (node?.id === id) return node;
  for (const child of node?.children ?? []) {
    const found = findById(child, id);
    if (found) return found;
  }
  return null;
}

function findOwnBlock(node) {
  if (node?.content?.mod === "herdr-cron") return node;
  for (const child of node?.children ?? []) {
    const found = findOwnBlock(child);
    if (found) return found;
  }
  return null;
}

function isNarrow() {
  return (findById(layout(), "sidebar")?.size?.px ?? Infinity) < RAIL_THRESHOLD;
}

function isExpanded() {
  const block = findOwnBlock(layout());
  if (!block) return false;
  if (typeof block.size?.weight === "number" && block.size.weight > 0) return true;
  if (typeof block.size?.px === "number") return block.size.px > 44;
  return false;
}

export default class HerdrCron extends View {
  init(_props, cx) {
    this.binRef = { path: null };
    this.snap = null;
    this.snapSig = "";
    this.lastTerminalKey = "";
    this.lastMinuteBucket = Math.floor(Date.now() / 60000);
    this.expandedJobs = new Set();
    this.expandedRuns = new Set();
    this.hoveredJob = null;
    this.copiedKey = null;
    this.copiedTimer = null;
    this.loading = false;
    this.refreshQueued = false;
    this.closed = false;

    if (checking()) return;

    this.refresh(cx);
    this.startEventLoop(cx);
  }

  close() {
    this.closed = true;
    this.copiedTimer?.cancel?.();
  }

  startEventLoop(cx) {
    cx.spawn(async (cx) => {
      let wasHidden = false;
      while (!this.closed) {
        if (window()?.visible === false) {
          wasHidden = true;
          await cx.sleep(HIDDEN_POLL_MS);
          continue;
        }
        if (wasHidden) {
          wasHidden = false;
          this.refresh(cx);
        }

        const ev = await waitEvent(this.binRef, EVENT_TIMEOUT_SEC);
        if (this.closed) break;

        if (ev.changed) {
          this.refresh(cx);
        } else if (ev.notFound || ev.failed) {
          this.refresh(cx);
          await cx.sleep(RETRY_DELAY_MS);
        } else {
          this.tickMinuteIfNeeded(cx);
        }
      }
    });
  }

  tickMinuteIfNeeded(cx) {
    const minuteBucket = Math.floor(Date.now() / 60000);
    if (minuteBucket === this.lastMinuteBucket) return;
    const hasDynamicTime =
      isExpanded() &&
      ((this.snap?.check?.jobs?.length ?? 0) > 0 ||
        liveCronTerminals(terminals()).length > 0);
    if (hasDynamicTime) {
      this.lastMinuteBucket = minuteBucket;
      cx.notify();
    }
  }

  refresh(cx) {
    if (this.loading) {
      this.refreshQueued = true;
      return;
    }
    this.loading = true;
    cx.spawn(async (cx) => {
      try {
        const next = await fetchSnapshot(this.binRef);
        if (this.closed) return;
        const sig = snapshotSignature(next);
        const minuteBucket = Math.floor(Date.now() / 60000);
        const hasDynamicTime =
          isExpanded() &&
          ((next.check?.jobs?.length ?? 0) > 0 ||
            liveCronTerminals(terminals()).length > 0);
        const timeChanged = hasDynamicTime && minuteBucket !== this.lastMinuteBucket;

        if (sig !== this.snapSig || timeChanged || !this.snap) {
          this.snap = next;
          this.snapSig = sig;
          this.lastMinuteBucket = minuteBucket;
          cx.notify();
        }
      } finally {
        this.loading = false;
        if (this.refreshQueued && !this.closed) {
          this.refreshQueued = false;
          this.refresh(cx);
        }
      }
    });
  }

  toggleSection() {
    const block = findOwnBlock(layout());
    const id = block?.id ?? "cron";
    if (isNarrow()) {
      setShared("sidebar.collapsed", false);
      run("layout.resize", { id: "sidebar", px: shared("sidebar.width") ?? 268 });
      run("layout.resize", { id, weight: 1 });
      return;
    }
    if (isExpanded()) {
      run("layout.resize", { id, px: COLLAPSED_PX });
    } else {
      run("layout.resize", { id, weight: 1 });
    }
  }

  toggleJob(jobId, cx) {
    if (this.expandedJobs.has(jobId)) {
      this.expandedJobs.delete(jobId);
    } else {
      this.expandedJobs.add(jobId);
    }
    cx.notify();
  }

  toggleRunOutput(key, cx) {
    if (this.expandedRuns.has(key)) {
      this.expandedRuns.delete(key);
    } else {
      this.expandedRuns.add(key);
    }
    cx.notify();
  }

  setHoveredJob(jobId, on, cx) {
    const next = on ? jobId : this.hoveredJob === jobId ? null : this.hoveredJob;
    if (next === this.hoveredJob) return;
    this.hoveredJob = next;
    cx.notify();
  }

  markCopied(key, cx) {
    this.copiedKey = key;
    this.copiedTimer?.cancel?.();
    this.copiedTimer = cx.timer.after(1500, (cx) => {
      if (this.copiedKey === key) {
        this.copiedKey = null;
        cx.notify();
      }
    });
    cx.notify();
  }

  render(cx) {
    const t = theme();
    const live = liveCronTerminals(terminals());
    const tKey = terminalKey(live);
    if (!checking() && tKey !== this.lastTerminalKey) {
      this.lastTerminalKey = tKey;
      this.refresh(cx);
    }

    const onToggle = () => this.toggleSection();
    if (isNarrow()) {
      return renderRail({ snap: this.snap, t, onToggle });
    }
    if (!isExpanded()) {
      return renderCollapsed({ snap: this.snap, t, onToggle });
    }

    const monoFont = settings()?.font_family ?? null;
    return renderExpanded({
      snap: this.snap,
      liveTerminals: live,
      expandedJobs: this.expandedJobs,
      expandedRuns: this.expandedRuns,
      hoveredJob: this.hoveredJob,
      copiedKey: this.copiedKey,
      monoFont,
      nowMs: Date.now(),
      t,
      onToggle,
      onPeek: (address) => run("terminal.peek", { terminal: address }),
      onToggleJob: (jobId, cx) => this.toggleJob(jobId, cx),
      onHoverJob: (jobId, on, cx) => this.setHoveredJob(jobId, on, cx),
      onToggleRun: (key, cx) => this.toggleRunOutput(key, cx),
      onCopy: (key, cx) => this.markCopied(key, cx),
      onOpenConfig: () =>
        run("terminal.open", { folder: configDirFor(this.snap), place: "right" }),
    });
  }
}
