# herdr-cron

A read-only Cron section in the left sidebar directly above Settings that shows whether the `herdr-cron` scheduler is running, which jobs are running now, the configured crontab schedule, when each job runs next, and the last five runs with expandable output tails.

![herdr-cron](preview.png)

## What you see

- **Collapsed (37 px tall):** A 1 px top border (`border`) over a 28 px row (`px(8)`, `py(4)`, `rounded(8)`, 13 px type) matching `sidebar-footer`: a 14 px clock icon (`mods/herdr-cron/clock.svg`), the label `Cron` (`muted`, `foreground` on hover), and a 6 px scheduler state dot on the right.
- **Narrow sidebar rail (< 160 px):** A centered 32 × 28 px button with the 14 px clock icon, a 6 px state dot at `top(5)` `right(6)`, and a `Cron` tooltip.
- **Expanded (`weight: 1` inside `sidebar-lists`):** The `Cron` toggle row above a scrollable column (`overflow_y_scrollbar`, 10 px section gaps):
  1. **Header:** 6 px state dot + runtime word (`running`, `stopped`, `failed`, `no desktop session`, `unmanaged`, or `unknown`) and an optional muted startup hint (`· not installed`, `· startup disabled`, etc.). If `herdr-cron` is not installed, a `surface` card shows `herdr-cron not found` and `Install with: mise run install`. If `check --json` reports a crontab error, a `surface` card shows `crontab has errors; scheduler keeps the last valid version` in `blocked` plus the parser message in `muted`.
  2. **RUNNING NOW** (hidden when empty): One row per live `herdr-cron=true` terminal with a 6 px `working` dot, truncated command, and `h:mm AM/PM · elapsed` in 10.5 px `dim`.
  3. **SCHEDULE:** One row per parsed job from `check --json`: 5-field cron expression in monospace (`settings().font_family`, 10.5 px `dim`) and truncated command (`muted`).
  4. **NEXT:** The next occurrence of each crontab job, soonest first: relative time (`in 52m`, `foreground`), local 12-hour clock time (`12:01 PM` or `Wed 9:01 AM`, `dim`), and truncated command (`muted`).
  5. **RECENT:** Up to 5 recent runs from `history --json --limit 5`: state glyph (`✓` `ansi2`, `×` `blocked`, `–` `muted`, `•` `working`), local scheduled time (`dim`), truncated command (`muted`), and an optional `exit N` / `sig N` badge in `blocked`. Clicking a run with output or detail expands a `surface` monospace output tail below the row with a 20 × 20 px copy icon button (`copy.svg` / `check.svg`) in the upper right.

State dot colors: `running` uses `ansi2` (fallback `done`), `stopped` and `unmanaged` use `muted`, `failed` uses `blocked`, and `no_gui` / `unverifiable` / errors use `working`.

## How it behaves

- **Toggle open/closed:** Clicking `Cron` resizes the mod's layout block between `px: 37` and `weight: 1` via `layout.resize`. Because the block has no `min`, it shrinks to one row and shares vertical space equally with `spaces` and `agents` when open. Herdr persists layout clicks across restarts.
- **Narrow rail click:** Clicking the rail icon sets `shared("sidebar.collapsed", false)`, widens `sidebar` to `shared("sidebar.width") ?? 268`, and resizes the Cron block to `weight: 1`.
- **Click a running job:** Runs `terminal.peek` for that terminal's address.
- **Click a recent run:** Toggles its monospace output tail inline (only rows with output or detail are clickable). Clicking the copy icon in the upper right of the output box copies the text via `cx.write_to_clipboard` and switches to a green check icon for 1.5 s.
- **Refresh:** Loads on start, whenever the set of live `herdr-cron=true` terminals changes, whenever `~/.config/herdr-cron/` or the configured crontab's parent directory changes (`watchFolder`), and every 30 s while `window()?.visible` is not `false`. Skips `cx.notify()` when the snapshot and displayed minute bucket are unchanged.
- **Read-only:** Closing Herdr or unloading the mod does not affect the `herdr-cron` scheduler.

## Built from

- **Layout placement:** Last child of `sidebar-lists` in a personal layout (cloned from `main`), directly above `sidebar-footer`:
  ```json
  { "id": "cron", "type": "block", "size": { "px": 37 }, "content": { "mod": "herdr-cron" } }
  ```
- **Mod files (`mods/herdr-cron/`):**
  - `mod.json`: `{ "place": "none" }`.
  - `main.js`: `HerdrCron` view, layout lookup (`findOwnBlock`, `findById`), `watchFolder` lifecycle, 30 s timer, change-checked refresh.
  - `data.js`: Pure `config.toml` (`crontab = ...`) and crontab line parsers, relative/local time formatters, `exec` + `readTextFile` queries.
  - `view.js`: Pure GPUI-kit builders for rail, collapsed, and expanded views.
  - `clock.svg`, `copy.svg`, `check.svg`: 24 × 24 stroke icons.
- **`herdr` APIs used:** `checking`, `exec`, `home`, `layout`, `readTextFile`, `run`, `setShared`, `settings`, `shared`, `terminals`, `theme`, `watchFolder`, `window`.
- **Commands invoked:** `layout.resize`, `terminal.peek`.
- **External programs run:** `herdr-cron` (fallback `~/.local/bin/herdr-cron`) with `status --json`, `check --json --next 1`, and `history --json --limit 5`.
- **Files read outside the mod folder:** `~/.config/herdr-cron/config.toml` and the configured crontab file.

## Watch out

- `herdr-app check` runs `init()`; `main.js` checks `checking()` and skips `exec`, `watchFolder`, and timers during check.
- QuickJS / gpui-shell `Intl.DateTimeFormat` may not carry full IANA timezone tables, so `formatClockTime` formats timestamps in the machine's local timezone via `Date.prototype.getHours()` / `getMinutes()`.
- Editing files behind a symlinked mod folder does not always trigger macOS FSEvents on `~/.config/herdr-app/mods/`; run `touch -h ~/.config/herdr-app/mods/herdr-cron` during development to reload.
- `status --json` requires `config.toml` to exist and be valid; missing or broken config surfaces as an error banner in the header.
- Local machine only; remote machines and write actions (editing schedules, running jobs, starting/stopping the scheduler) are intentionally omitted.

## Done when

- `herdr-app check mod/mods/herdr-cron` passes.
- The `Cron` row sits directly above `Settings`; clicking opens (`weight: 1`) and closes (`px: 37`), and state persists across restarts.
- With the scheduler running, the header shows `running` with a green dot, `SCHEDULE` shows crontab entries, `NEXT` shows upcoming times soonest first, and `RECENT` shows the last 5 runs matching `herdr-cron history --limit 5`.
- Clicking a recent run with output toggles its monospace output tail.
- A live `herdr-cron=true` terminal appears under `RUNNING NOW` and opens in peek on click.
- An invalid crontab shows the error banner without crashing the mod, and fixing it clears the banner.
- No timer redraws occur while data and displayed minutes are unchanged.
