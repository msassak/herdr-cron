# herdr-cron: scheduled jobs and agents for Herdr Core

`herdr-cron` is a standalone user-level scheduler built on `herdr-core` (`hc`).
It runs each scheduled command in an attachable `hc` terminal (`herdr-cron=true`),
records run history and output tails in SQLite, and reloads the crontab automatically.
Closing Herdr.app does not stop the scheduler.

Use `hc --skill` for direct terminal orchestration and `herdr-app --skill` for
window layout and spaces.

## Inspect before editing

```sh
herdr-cron status --json               # startup + runtime service state
herdr-cron check --json --next 3       # crontab path, timezone, parsed jobs + next runs (UTC)
herdr-cron history --json --per-job 5  # last 5 runs per job with output tails
herdr-cron history prune --json        # prune old completed runs on demand
herdr-cron events --json --once --timeout 30   # block until daemon/crontab/run changes
herdr-cron doctor                      # read-only health check (config, [spaces], launchd, Core)
```

- `--json` is available on `check`, `history`, `status`, `events`, `fresh`, and `send`.
- Success JSON goes to stdout (exit 0). Errors on `--json` go to **stderr** as
  `{"error":{"kind":"...","message":"..."}}` (exit 1), matching `hc --json`.
- Error kinds: `config`, `crontab`, `state`, `not_found`, `blocked`, `error`.
- Plain CLI and `--json` carry the same facts.

## Crontab rules

Default location: `~/.config/herdr-cron/crontab` (or `$XDG_CONFIG_HOME/herdr-cron/crontab`,
overridable via `crontab = ...` in `config.toml`).

```cron
# name: Morning commit review
0 8 * * 1-5 herdr-cron fresh --template reviewer --space work --cwd /Users/you/repo "Review yesterday's commits"

# name: CI triage nudge
*/30 * * * * herdr-cron send --space work --agent triage "Check CI failures and summarize"
```

- **Job names:** `# name: <label>` on the line immediately above a job line names it
  in `check` and the Herdr sidebar mod. A blank line or any other comment resets it.
  Empty `# name:` is ignored. Duplicate names are rejected. Renaming preserves `job.id`
  (SHA-256 of normalized schedule + command) and run history.
- **Schedule syntax:** 5 fields (`minute hour dom month dow`) followed by a `/bin/sh -c`
  command. No `@daily` directives, no crontab env assignments, and escape literal `%` as `\%`.
- **Auto-reload:** `herdr-cron serve` rereads the crontab within ~10 s. If an edit is
  invalid, it logs a warning and keeps the last valid schedule. Always run
  `herdr-cron check` after editing.
- **Overlap & missed runs:** Same job is skipped if its previous terminal is still live.
  Missed runs (for example while the machine is asleep or the scheduler is stopped) are
  skipped and not caught up when it wakes.
- **LaunchAgent `PATH`:** On macOS, the login service does not load shell profiles or
  activate mise. Use absolute paths or set `PATH` explicitly inside job scripts.

## Start a fresh agent for a task (`herdr-cron fresh`)

Check available templates first with `hc templates`.

```sh
herdr-cron fresh --template reviewer --space work --cwd /path/to/repo "Review src/x.rs; read-only"
herdr-cron fresh --command /bin/sh -c "echo hello" --wait
```

- Always launches with `--outlive-parent --no-parent` so the agent survives when the
  cron wrapper terminal exits.
- Checks `first_message.sent`; exits nonzero if the initial prompt was not delivered
  (leaving the terminal running for inspection).
- **Lifecycle (`fresh_mode`):**
  - Default is `wait`: waits for turn completion (`hc wait`), prints the output tail
    (captured in `herdr-cron history`), and cleans up (`hc kill` + `hc rm`) on clean
    `done`/`idle`.
  - In `wait` mode, if the agent ends in `blocked` or `error` (or times out), `fresh`
    leaves it alive so it surfaces in Herdr's "Needs you".
  - Set `fresh_mode = "open"` in `config.toml` or pass `--detach` per job to leave the
    agent tab open in Herdr so you can inspect or continue it.
  - Pass `--wait` to override `fresh_mode = "open"` for a single job.
- **`--space <name-or-id>`:** Attaches `herdr.space=<id>` so the agent appears in that
  Herdr space even if Herdr.app is closed when cron fires.

## Message an existing agent (`herdr-cron send`)

```sh
herdr-cron send --agent triage "Check CI status"
herdr-cron send --space work --agent triage --ensure triage-tpl "Check CI status"
herdr-cron send --label cron.role=triage --wait "Summarize open PRs"
```

- Target durable handles (`--agent <name>`, `--label k=v`, `--space <name-or-id>`).
  Never hardcode ephemeral terminal IDs (`t7`) in a crontab.
- **Blocked safety:** If the agent is `blocked` (hc exit 9), `herdr-cron send` never
  passes `--force`; it exits nonzero (`kind: "blocked"`) so cron never bypasses a
  human permission prompt.
- **Missing target:** If the agent is not running (hc exit 3), `send` fails with
  `kind: "not_found"` by default. Pass `--ensure <template>` to respawn it with
  `--keep` and `--outlive-parent` into the target space.

## Spaces and `config.toml`

`~/.config/herdr-cron/config.toml`:

```toml
crontab = "crontab"
timezone = "America/Chicago"
fresh_mode = "wait"              # "wait" (default) or "open"

[spaces]
work = "sp2a3e089871ad2f6351e351596bbca352"
```

- Space resolution order for `--space`:
  1. Raw space ID (`sp...`) — works even when Herdr.app is closed.
  2. `[spaces]` entry in `config.toml` — works even when Herdr.app is closed.
  3. Live lookup via `herdr-app ls` — requires Herdr.app running.
- When adding a crontab entry that targets a space, run `herdr-app ls` once to find its
  `sp...` ID and either pass the ID or record it under `[spaces]` in `config.toml`.
- After changing `config.toml`, run `herdr-cron daemon restart` (macOS) or restart `serve`.
- Run `herdr-cron doctor` to verify config, `[spaces]` mappings, LaunchAgent, and Core.

## Safety rules

- Always run `herdr-cron check` after editing the crontab.
- Keep secrets/tokens out of crontab commands (commands appear in logs and SQLite history).
- Never `--force` a `blocked` agent from a scheduled job.
- Do not run `herdr-cron daemon uninstall` or `daemon stop` unless asked.
