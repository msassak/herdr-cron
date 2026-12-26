# Agent workflows: named jobs, `wake`, `send`, and `--skill`

Goal: make `herdr-cron` ergonomic for scheduling coding agents in the Herdr ecosystem—named jobs in crontabs, first-class `wake` and `send` helpers that hide `hc` lifetime/space/delivery boilerplate, and `herdr-cron --skill` so agents know how to use it cleanly.

## Decisions

- **Crontab stays standard 5-field cron + `/bin/sh -c`.** No custom DSL. Every scheduled command stays directly runnable and testable from a shell.
- **Job names via preceding comment:** `# name: <label>` on the line immediately above a job line attaches a human-readable `name: Option<String>` to that job.
  - Blank lines or other comments reset the pending name, so stray comments never attach to a distant job.
  - Empty `# name:` is ignored like any other comment (leaves the job unnamed).
  - `job.id` stays the SHA-256 of the normalized schedule fields + command, so renaming a job preserves its run history and overlap identity.
  - Duplicate names across jobs are rejected (or warned? Decision: reject in `parse` so names are unambiguous in UI and logs).
  - Exposed in `check` (human + JSON `jobs[].name`), `history` (when joined/recorded or via `check` in the mod), and the Herdr mod (`SCHEDULE` and `JOBS` display `job.name ?? job.command`; hover copy still copies `job.command`).
- **`herdr-cron wake` launches an agent for a scheduled task:**
  - Accepts `--template <name>` (or `--command <argv...>`), `--space <name-or-id>`, `--cwd <dir>`, `--name <terminal-name>`, `--wait` / `--detach`, and `<task>` prompt.
  - Default lifecycle is **leave open (`detach`)**, configurable in `config.toml` via `wake_mode = "open" | "wait"` (default `"open"`), with per-invocation `--wait` / `--detach` overrides.
  - Always passes `--outlive-parent` so the launched agent survives the cron wrapper terminal exiting.
  - Checks `first_message.sent` on launch; exits nonzero with a clear diagnostic if the prompt was not delivered.
  - In `wait` mode: waits via `hc wait`, prints the final output tail (captured in `herdr-cron history`), and cleans up (`hc kill` + `hc rm`) on clean `done`/`idle`. If the agent ends in `blocked` or `error`, leaves it alive (and opted into `--space` if given) so it surfaces in Herdr's "Needs you".
- **`herdr-cron send` messages an existing long-lived agent:**
  - Targets a durable handle: `--agent <name>`, `--label <k=v>`, or `--space <name-or-id>` (plus optional `--agent` when a space has multiple agents). Never encourages ephemeral `tN` IDs.
  - Respects `hc` exit codes:
    - Exit `9` (`blocked`): never passes `--force`; exits nonzero with a clear message so a cron job never bypasses a human permission prompt.
    - Exit `3` (`not_found`): exits nonzero by default (respects that the user closed the agent), unless `--ensure <template>` is passed to respawn it into the target space with `--outlive-parent --keep`.
  - Optional `--wait` to wait for the turn to complete and print the output tail for `history`.
- **Space resolution stays strictly on public APIs (no private `view.json` or opaque `doc.get` schema):**
  - Space IDs (`sp...`) pass straight through as `--label herdr.space=<id>` (works even when Herdr.app is closed).
  - `config.toml` supports an optional `[spaces]` table mapping friendly names to space IDs (e.g. `herdr-cron = "sp2a3e..."`), so long-running spaces work offline with readable names.
  - Resolution order for `--space <value>`:
    1. If `<value>` looks like a space ID (`sp...`), use it directly.
    2. Else check `[spaces]` in `config.toml`.
    3. Else query `herdr-app ls` if Herdr.app is running.
    4. Fail with a clear error naming the unresolved space and suggesting `herdr-app ls` + `[spaces]` in `config.toml`.
  - `doctor` (when Herdr.app is reachable) verifies `[spaces]` entries still exist and warns on stale mappings, warns when not running and `[spaces]` is populated.
- **`--json` parity:** Add `--json` on new commands only when it improves programmatic use (`wake` and `send` both benefit—callers can inspect launched terminal IDs, delivery/wait status, and structured errors). Plain CLI and `--json` must carry the same information.
- **`herdr-cron --skill` prints an embedded Markdown manual** (`include_str!("../SKILL.md")`) and exits 0, matching `hc --skill` and `herdr-app --skill`.

## Design

Keep parsing, resolution, and lifecycle decisions pure; keep `hc` / `herdr-app` I/O at the edge behind traits/closures for unit testing.

### Step 1: Crontab `# name: ...` metadata
1. `src/schedule.rs`: add `pub name: Option<String>` to `Job`. Track a `pending_name` while scanning lines in `parse()`:
   - `# name: <text>` (trimmed, non-empty) sets `pending_name = Some((text, line_number))`.
   - Any blank line or non-`# name:` comment clears `pending_name`.
   - Job line consumes `pending_name`; `job.id` remains `sha256(normalized_schedule + "\0" + command)`.
   - Duplicate names fail parse with both line numbers.
2. `src/output.rs` & `src/main.rs`:
   - Add `pub name: Option<String>` to `CheckJob` (`check --json`).
   - Plain `check` prints `line <n> (<name>): <schedule>  <command>` when named.
3. `mod/mods/herdr-cron/view.js`:
   - Display `job.name ?? job.command` in `SCHEDULE` and `JOBS` headers (with tooltip showing `job.command` when a name is displayed). Copy button still copies `job.command`.

### Step 2: Config `[spaces]` + `wake_mode`, `wake`, and `send`
1. `src/config.rs`:
   - Add `wake_mode: WakeMode` (`Open` default, `Wait`) and `spaces: BTreeMap<String, String>` (`[spaces]` table) to `RawFile`, `FileSettings`, and `Settings`.
   - Validate space IDs in `[spaces]` are non-empty and start with `sp` (reject empty keys/values with file:line).
2. `src/space.rs`:
   - Pure `resolve_space(input, configured_spaces, live_spaces) -> Result<String>` with injected `herdr-app ls` probe.
   - Clear error diagnostics for unknown space name, ambiguous name, or Herdr.app closed when no `[spaces]` entry exists.
3. `src/hc.rs`:
   - Add typed helpers for `hc run --bg --outlive-parent ...` (parsing `first_message.sent`), `hc send [--wait]`, `hc wait`, `hc read`, `hc kill`, `hc rm`, and `hc ls --label` with structured `hc` exit-code classification (`NotFound = 3`, `Blocked = 9`, `Finished = 11`).
4. `src/agent.rs` (pure state machine + injected `Core` trait):
   - `wake(...)`: resolves space & effective `WakeMode`, launches template/command, checks `first_message.sent`, optionally waits/reads/cleans up while preserving `blocked`/`error` terminals.
   - `send(...)`: resolves target terminal, sends message, handles `Blocked` (no `--force`) and `NotFound` (fail or `--ensure <template>`), optionally waits/reads.
5. `src/main.rs`:
   - Wire `Command::Wake` and `Command::Send` (with `--json` support matching `hc` error shape on stderr).
6. `src/doctor.rs`:
   - When `[spaces]` is populated, verify entries against `herdr-app ls` if Herdr.app is reachable (warn on stale IDs), or warn that `[spaces]` could not be verified while Herdr.app is not running.

### Step 3: `herdr-cron --skill`
1. `SKILL.md` at repo root (embedded via `include_str!("../SKILL.md")`).
2. Top-level `--skill` flag on `Cli` (making `command` optional when `--skill` is set) prints `SKILL.md` to stdout and exits 0.
3. Contents:
   - What `herdr-cron` is and how it relates to `hc` and `herdr-app`.
   - Crontab syntax (`# name:`, 5 fields, timezone, auto-reload, overlap, LaunchAgent `PATH` caveat).
   - CLI & `--json` reference (`check`, `history --per-job`, `status`, `events`, `doctor`, `daemon`).
   - Agent workflows: `herdr-cron wake` (templates, `--space`, `[spaces]`, `wake_mode`), `herdr-cron send` (durable handles, `blocked` safety, `--ensure`).
   - Safety rules (always run `herdr-cron check` after editing crontab; never `--force` a `blocked` agent; keep secrets out of crontab commands).

## Order of work

1. **Branch 1 (`job-names`):** `# name:` parsing, `check` human + JSON output, Herdr mod display, unit + CLI tests. Merge.
2. **Branch 2 (`agent-helpers`):** `[spaces]` + `wake_mode` config, `space` resolver, `wake` and `send` subcommands, `doctor` check, unit + CLI tests. Merge.
3. **Branch 3 (`skill`):** `SKILL.md`, `--skill` flag, CLI test, README update. Merge.

## Tests

- **Unit (`schedule`):** `# name:` attaches to next job; blank line or regular comment resets pending name; empty `# name:` rejected; duplicate names rejected; renaming preserves `job.id`.
- **Unit (`config` & `space`):** `wake_mode` defaults to `open` and parses `open`/`wait`; `[spaces]` validates IDs; `resolve_space` precedence (`sp...` > `[spaces]` > live `herdr-app ls` > clear error).
- **Unit (`agent` with fake `Core`):**
  - `wake` in `open` mode passes `--outlive-parent` and `herdr.space=<id>`, fails when `first_message.sent == false`.
  - `wake` in `wait` mode kills/removes on `done`/`idle`, keeps alive on `blocked`/`error`.
  - `send` refuses to `--force` on `blocked` (exit 9); fails on `not_found` (exit 3) unless `--ensure` is set.
- **CLI (`tests/cli.rs`):** `check --json` includes `name`; `herdr-cron --skill` exits 0 and prints the manual; `wake` / `send` error JSON on missing space or invalid config.

## Out of scope

- Reading Herdr.app's opaque `herdr-app` core document (`doc.get`) or `view.json` for space names.
- Editing crontabs from the Herdr sidebar mod.
- Remote machine scheduling (`--on`).
