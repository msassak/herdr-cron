# herdr-cron

A read-only Cron section in the left sidebar directly above Settings that shows scheduler status in the accordion title bar, upcoming scheduled times, and each crontab job with its live spinner, latest result dot, command copy button, and expandable run history.

![herdr-cron](preview.png)

## What you see

- **Status colors:** Vibrant green (`#22c55e`) for running/good/succeeded, vibrant red (`#ef4444`) for failed/error, gray (`muted`) for stopped/skipped/unmanaged/no runs, and amber (`working`) for unknown/no desktop session.
- **Collapsed (37 px tall):** A 1 px top border (`border`) over a 28 px row (`px(8)`, `py(4)`, `rounded(8)`, 13 px type) matching `sidebar-footer`: a 14 px clock icon (`mods/herdr-cron/clock.svg`), `Cron`, and right-justified daemon status text (`running`, `stopped`, `failed`, etc.) beside a 6 px status dot.
- **Narrow sidebar rail (< 160 px):** A centered 32 × 28 px button with the 14 px clock icon, a 6 px status dot at `top(5)` `right(6)`, and a `Cron · <status>` tooltip.
- **Expanded (`weight: 1` inside `sidebar-lists`):** The `Cron` toggle row (with right-justified daemon status) above a scrollable column (`overflow_y_scrollbar`, 10 px section gaps):
  1. **Error banners (when present):** `herdr-cron not found` card, or a `surface` banner in `#ef4444` when `check --json` or `status --json` reports a crontab or config error.
  2. **SCHEDULE:** Heading row with a right-justified `>_` (`terminal.svg`) icon button (`Open config folder` tooltip, opens a right terminal split in the config directory). Below it, the next occurrence of each crontab job, soonest first: relative time (`in 26m`, `foreground`), 12-hour local clock time (`2:01 PM` or `Wed 9:01 AM`, `dim`), and truncated job name (`# name: ...`) or command (`muted`).
  3. **JOBS:** One collapsible row per crontab entry from `check --json`:
     - **Job header:** Truncated job name (`# name: ...`) or command on the left (command shown as tooltip when named); on the right, a 20 × 20 px copy icon button (`copy.svg` / `check.svg`) shown on hover (copies only the command without toggling disclosure), a spinning green `spinner.svg` while that job has a live `herdr-cron=true` terminal, and a right-justified 6 px latest-result notification dot at all times (`#22c55e` success, `#ef4444` error, `muted` skipped/none).
     - **Disclosed job body:** Currently running terminal row (if any, clickable to `terminal.peek`) followed by up to 5 past runs from `history --json --per-job 5`: state glyph (`✓` `#22c55e`, `×` `#ef4444`, `–` `muted`, `•` `working`), 12-hour scheduled time, and optional `exit N` / `sig N` badge (`#ef4444`). Clicking a run with output or detail toggles a `surface` monospace output tail with a 20 × 20 px copy icon button in the upper right.

## How it behaves

- **Toggle section open/closed:** Clicking `Cron` resizes the mod's layout block between `px: 37` and `weight: 1` via `layout.resize`. Because the block has no `min`, it shrinks to one row and shares vertical space equally with `spaces` and `agents` when open. Herdr persists layout clicks across restarts.
- **Narrow rail click:** Sets `shared("sidebar.collapsed", false)`, widens `sidebar` to `shared("sidebar.width") ?? 268`, and resizes the Cron block to `weight: 1`.
- **Click a job header:** Toggles disclosure of that job's live run (if any) and past 5 runs.
- **Click a job's copy icon:** Copies only `job.command` via `cx.write_to_clipboard` (stopping propagation so disclosure doesn't toggle) and shows a green check icon for 1.5 s.
- **Click a live run row:** Runs `terminal.peek` for that terminal's address.
- **Click a past run:** Toggles its monospace output tail inline; clicking the upper-right copy icon copies the output and shows a green check icon for 1.5 s.
- **Refresh:** Loads on start, whenever the set of live `herdr-cron=true` terminals changes, and whenever `herdr-cron events --json --once --timeout 30` reports a `daemon_changed`, `crontab_changed`, or `run_changed` event. Pauses the event loop while `window()?.visible` is `false` and skips `cx.notify()` when the snapshot and displayed minute bucket are unchanged.
- **Read-only:** Closing Herdr or unloading the mod does not affect the `herdr-cron` scheduler.

## Built from

- **Layout placement:** Last child of `sidebar-lists` in a personal layout (cloned from `main`), directly above `sidebar-footer`:
  ```json
  { "id": "cron", "type": "block", "size": { "px": 37 }, "content": { "mod": "herdr-cron" } }
  ```
- **Mod files (`mods/herdr-cron/`):**
  - `mod.json`: `{ "place": "none" }`.
  - `main.js`: `HerdrCron` view, layout lookup (`findOwnBlock`, `findById`), `events --json --once` loop, disclosure and copy state.
  - `data.js`: Pure relative/12-hour time formatters, job matching (`herdr-cron-run` label prefix), and `exec` CLI JSON queries (`status`, `check`, `history --per-job 5`, `events`).
  - `view.js`: Pure GPUI-kit builders for rail, collapsed, and expanded views.
  - `clock.svg`, `copy.svg`, `check.svg`, `spinner.svg`, `terminal.svg`: 24 × 24 stroke icons.
- **`herdr` APIs used:** `checking`, `exec`, `home`, `layout`, `run`, `setShared`, `settings`, `shared`, `terminals`, `theme`, `window`.
- **Commands invoked:** `layout.resize`, `terminal.open`, `terminal.peek`.
- **External programs run:** `herdr-cron` (fallback `~/.local/bin/herdr-cron`) with `status --json`, `check --json --next 1`, `history --json --per-job 5`, and `events --json --once --timeout 30`.
- **Files read outside the mod folder:** None (all state comes from `herdr-cron` JSON commands).

## Watch out

- `herdr-app check` runs `init()`; `main.js` checks `checking()` and skips `exec` and the event loop during check.
- QuickJS / gpui-shell `Intl.DateTimeFormat` may not carry full IANA timezone tables, so `formatClockTime` formats timestamps in the machine's local timezone via `Date.prototype.getHours()` / `getMinutes()`.
- `status --json` and `events --json` require `config.toml` to exist and be valid; missing or broken config surfaces as an error banner.
- Local machine only; remote machines and write actions are intentionally omitted.

## Done when

- `herdr-app check mod/mods/herdr-cron` passes.
- The `Cron` row sits directly above `Settings` with right-justified daemon status and dot; clicking opens (`weight: 1`) and closes (`px: 37`), and state persists across restarts.
- `SCHEDULE` lists each job's next run soonest first in 12-hour AM/PM format.
- `JOBS` lists each crontab entry with its live spinner when running, latest result dot, and command copy icon (copies command without toggling disclosure).
- Clicking a job header discloses its live run (click to peek) and up to 5 past runs per job, each with expandable monospace output and upper-right copy icon.
- `herdr-cron daemon stop` / `restart` and crontab edits update the sidebar within ~1 s.
