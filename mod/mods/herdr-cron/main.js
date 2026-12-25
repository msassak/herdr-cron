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
  watchFolder,
  window,
} from "herdr";
import {
  defaultConfigDir,
  fetchSnapshot,
  liveCronTerminals,
  snapshotSignature,
  terminalKey,
} from "./data.js";
import { renderCollapsed, renderExpanded, renderRail } from "./view.js";

const COLLAPSED_PX = 37;
const RAIL_THRESHOLD = 160;
const REFRESH_MS = 30000;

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
    this.expandedRuns = new Set();
    this.copiedRun = null;
    this.copiedTimer = null;
    this.loading = false;
    this.refreshQueued = false;
    this.watchers = new Map();

    if (checking()) return;

    this.syncWatchers([defaultConfigDir()], cx);
    this.refresh(cx);

    cx.timer.every(REFRESH_MS, (cx) => {
      if (window()?.visible === false) return;
      this.refresh(cx);
    });
  }

  syncWatchers(dirs, cx) {
    const wanted = new Set(dirs.filter(Boolean));
    for (const [dir, entry] of this.watchers.entries()) {
      if (!wanted.has(dir)) {
        entry.stopped = true;
        entry.pending?.cancel?.();
        this.watchers.delete(dir);
      }
    }
    for (const dir of wanted) {
      if (this.watchers.has(dir)) continue;
      const entry = { stopped: false, pending: null };
      this.watchers.set(dir, entry);
      cx.spawn(async (cx) => {
        while (!entry.stopped) {
          entry.pending = watchFolder(dir);
          const changed = await entry.pending;
          entry.pending = null;
          if (entry.stopped) break;
          if (Array.isArray(changed) && changed.length > 0) {
            this.refresh(cx);
          }
        }
      });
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
        this.syncWatchers(next.watchDirs, cx);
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
        if (this.refreshQueued) {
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

  toggleRunOutput(key, cx) {
    if (this.expandedRuns.has(key)) {
      this.expandedRuns.delete(key);
    } else {
      this.expandedRuns.add(key);
    }
    cx.notify();
  }

  markCopied(key, cx) {
    this.copiedRun = key;
    this.copiedTimer?.cancel?.();
    this.copiedTimer = cx.timer.after(1500, (cx) => {
      if (this.copiedRun === key) {
        this.copiedRun = null;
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
      expandedRuns: this.expandedRuns,
      copiedRun: this.copiedRun,
      monoFont,
      nowMs: Date.now(),
      t,
      onToggle,
      onPeek: (address) => run("terminal.peek", { terminal: address }),
      onToggleRun: (key, cx) => this.toggleRunOutput(key, cx),
      onCopyRun: (key, cx) => this.markCopied(key, cx),
    });
  }
}
