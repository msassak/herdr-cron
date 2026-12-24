# Herdr app mod

Goal: a section in the Herdr app's left sidebar that shows what herdr-cron is doing: whether the scheduler runs, which jobs run now, what runs next, and recent results. Click a running job to watch it. Shared as a Herdr mod (herdr.dev/mods) with a `RECIPE.md` and `preview.png`.

Follows `~/.config/herdr-app/AGENTS.md`: gpui-kit JavaScript, `herdr` module, `herdr-app check` must pass.

## Decisions

- **Read-only first.** No editing schedules, no running jobs on demand. Actions limited to looking: peek at a job's terminal, expand a run's output, open the crontab in Files. (Open: see questions.)
- **The scheduler stays independent.** The mod only reads. Closing the app changes nothing.
- **Mod name:** `herdr-cron`.
- **Data sources:**
  - Running jobs: `terminals()` filtered by label `herdr-cron=true`. Live data; no polling.
  - Schedule and next runs: new `herdr-cron check --json`.
  - Recent runs: new `herdr-cron history --json`.
  - Scheduler state (macOS): new `herdr-cron status --json`.
  - The mod parses JSON, never human text.
- **Refresh:** on open; when the set of `herdr-cron=true` terminals changes (a job started or finished); when `~/.config/herdr-cron/` changes (`watchFolder`); and every 30 s as a fallback. Pause the timer while `window()?.visible` is false.
- **Finding the binary:** `exec("herdr-cron", ...)`; if it can't start, `~/.local/bin/herdr-cron` from `home()`. If neither works, show "herdr-cron not found" with the install command.
- **Local machine only.** Remote machines can come later (`exec` with `on`).

## CLI changes (Rust, in this repo)

All JSON goes to stdout, one document per run. Errors: nonzero exit, message on stderr, as today. Times are RFC 3339 UTC plus the zone name, so the mod formats them.

1. `check --json [--next N]`:
   `{ "crontab", "timezone", "jobs": [{ "id", "line", "command", "next": ["…"] }] }`
2. `history --json [--limit N]`:
   `{ "runs": [{ "job", "scheduled", "state", "command", "terminal", "started", "finished", "exit_code", "signal", "detail", "output" }] }`. No state directory: `{ "runs": [] }`.
3. `status --json` (macOS): `{ "startup": "enabled"|…, "runtime": "running"|"stopped"|"failed"|"no_gui"|"unverifiable", "detail": [...] }` from `daemon::inspect`. Read-only, like `doctor`. Linux: `runtime: "unmanaged"`.
4. Unit tests for each shape (serialize domain values with serde; no hand-built JSON). CLI tests for exit codes and empty state.

## Placement

In the left sidebar, directly above Settings: a new block, the last child of `sidebar-lists` (after spaces and agents), so it sits right above `sidebar-footer` (Settings, Add machine) in the person's layout. Inside `sidebar-lists` so its weight is shared with spaces and agents only.

```json
{ "id": "cron", "type": "block", "size": { "px": 37 }, "content": { "mod": "herdr-cron" } }
```

- **Collapsed:** one row like the footer's rows: clock icon, "Cron", scheduler state dot on the right. 28 px row, same padding, font and hover as Settings. Top border like the footer's.
- **Pressed:** accordions open. The mod finds its own block in `layout()` and runs `layout.resize {id, weight: 1}`: an equal share with spaces and agents (a third each). Never a fixed height when open. Pressed again: `layout.resize {id, px: 37}`. No `min` on the block, so it can shrink to the row. Herdr keeps the size across restarts (layout clicks), so the open/closed state persists.
- **Narrow sidebar (rail, < 160 px):** icon with the state dot and a "Cron" tooltip, like the footer. Pressing widens the sidebar to its last width (`shared("sidebar.width") ?? 268`, as `workspace-chrome` does, also clearing `sidebar.collapsed`) and opens the section.
- **Shipped layouts are read-only.** The block goes into a personal layout (here `main-copy`). Install step for others: clone `main` if needed, then insert the node with `layout.set`. `mod.json` has `"place": "none"` so Herdr doesn't dock it elsewhere.

## What the section shows

Expanded, below the "Cron" row:

1. **Header:** scheduler state dot (running green, stopped muted, failed red, unknown amber) and text. Crontab error, if any: one line in the blocked color, "crontab has errors; scheduler keeps the last valid version", with the parser message.
2. **Running now:** one row per live `herdr-cron=true` terminal: command, started time, elapsed. Click: `terminal.peek`. Hidden when empty.
3. **Next:** the next occurrence of each job, soonest first: relative time ("in 4 min"), local time, command. Up to 10.
4. **Recent:** last 20 runs: state icon (succeeded, failed, skipped, unknown), scheduled time, command, exit. Click to expand the output tail in a mono font.

Last row: "Open crontab" (Files mod pane with the crontab path).

UX details pending; more ideas to come.

## Repo layout

```
mod/
  RECIPE.md
  preview.png
  keys.json        (only if we add a key; see questions)
  mods/herdr-cron/
    mod.json
    main.js
    *.js           (data.js: exec + parse; view.js: rows)
```

No `layouts/` folder. For development, symlink `mod/mods/herdr-cron` into `~/.config/herdr-app/mods/`. `mise run mod-check` runs `herdr-app check` on it.

## Order of work

1. CLI JSON outputs with tests. Merge.
2. Mod: data layer (exec, parse, refresh), then views. `herdr-app check` after each change; try it in the app.
3. `herdr-app shot` for `preview.png` (crop to the sidebar).
4. `RECIPE.md` from the real files, in the AGENTS.md order: name and preview, what you see, how it behaves, built from, watch out, done when.
5. README: section on the mod and how to install it.

## Done when

- `herdr-app check mod/mods/herdr-cron` passes.
- The Cron row sits directly above Settings; pressing it opens the section and pressing again closes it; the state survives an app restart.
- With the scheduler running, the section shows "running", the next run of each job, and recent runs matching `herdr-cron history`.
- A job that runs for a while (`sleep 60`) appears under Running now within a second of starting and leaves when it ends; its result appears under Recent.
- Clicking a running job peeks its terminal.
- An invalid crontab shows the error line within a few seconds; fixing it clears it.
- `herdr-cron daemon stop` turns the header to stopped.
- No timer redraws while nothing changes.

## Out of scope

- Editing the crontab in the section, run now, enable/disable jobs.
- Starting or stopping the scheduler from the section.
- Remote machines.
