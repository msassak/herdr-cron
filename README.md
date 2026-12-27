# herdr-cron

herdr-cron is user-level cron that plays nice with herdr core. It's a standalone supervisor built on
top of hc and outside of system cron, optimized for herdr use cases including interacting with agents to
perform specific tasks.

## Getting started

herdr-cron has been developed to work on macOS. It should also work on [Linux](#Linux) but it hasn't been
tested there extensively. Proper Linux support is forthcoming. Patches accepted in the meantime.

To get started you need:

- A macOS desktop login. SSH-only logins don't start the scheduler.
- Herdr Core and `hc` ([download](https://herdr.dev/download/)).
- [mise](https://mise.jdx.dev) and a C compiler (Xcode Command Line Tools).

1. **Install**

   ```sh
   git clone https://github.com/msassak/herdr-cron && cd herdr-cron
   mise install
   mise run install        # installs to ~/.local/bin
   herdr-cron --version
   ```

   If `herdr-cron` is not found after installation, add `~/.local/bin` to `PATH` in your shell profile.

2. **Create a test schedule**

   ```sh
   herdr-cron init         # writes config.toml and a Hello world crontab
   herdr-cron check        # displays configured jobs and their upcoming run schedule
   ```

   `init` writes to `~/.config/herdr-cron/` (or `$XDG_CONFIG_HOME/herdr-cron/`), and it will not touch existing files.

3. **Start it at login**

   ```sh
   herdr-cron daemon install
   ```

   This installs a LaunchAgent that runs while you're logged in at the macOS desktop. Once finished, `herdr-cron doctor`
   should give you the all clear, and herdr-cron will execute the crontab as defined.

   Use `herdr-cron history` to list recent runs.

## Daily use

| Task | Command |
|---|---|
| See scheduler status | `herdr-cron status` |
| Recent runs and output | `herdr-cron history` |
| Run health checks | `herdr-cron doctor` |
| Pause herdr-cron (will restart on a new login) | `herdr-cron daemon stop` |
| Apply `config.toml` changes or an upgrade | `herdr-cron daemon restart` |
| Uninstall herdr-cron daemon, stopping it completely | `herdr-cron daemon uninstall` |
| Agent manual | `herdr-cron --skill` |

`doctor` checks your settings, whether the agent starts at login, and whether it is running now. It suggests fixes without changing anything.
If you're having problems, start there.

### Adding new jobs

To add new jobs edit `~/.config/herdr-cron/crontab`, then preview it:

```sh
herdr-cron check
```

The scheduler reloads the crontab when it is edited. If the crontab has errors, it keeps the last valid version and logs a warning until they are fixed.

If you'd rather an agent do the work for you, point them at `herdr-cron --skill`, which contains everything an agent needs to work with herdr-cron.

### Scheduling agents

herdr-cron's core value prop is making it easy to schedule agents by leveraging herdr core. It includes two helper subcommands that encapsulate
common `hc` usage patterns for working with agents: `fresh` and `send`. Use these two in your crontab (or directly from a shell) to drive agents:

- **`herdr-cron fresh`** starts a **new** agent/terminal for each run (from an `hc` template or command).
  - **Context:** fresh every time.
  - **Lifecycle:** waits, records output in `history`, and cleans up on `done`/`idle` by default (`fresh_mode = "wait"`, keeping it open if `blocked`/`error`), or leaves the new tab open (`--detach` / `fresh_mode = "open"`).
  - **Use cases:** periodic independent tasks where you want a clean context—morning commit review, nightly audit, scheduled report, one-shot `pi -p` checks.

- **`herdr-cron send`** messages an **existing** long-lived agent in place.
  - **Context:** persistent across runs (remembers prior turns, files, and findings).
  - **Lifecycle:** targets an open terminal (`--agent`, `--space`, `--label`); fails `not_found` if you closed it (unless `--ensure <template>` is passed), and never `--force`s a `blocked` agent.
  - **Use cases:** ongoing roles you keep open in a space—CI/triage monitor ("recheck CI and only flag *new* failures"), PR watcher, or periodic nudges to an active work agent.

**Rule of thumb:** clean slate per run → `fresh`; ongoing memory/continuity → `send`.

```cron
# name: Morning commit review
0 8 * * 1-5 herdr-cron fresh --template reviewer --space work --cwd /Users/you/repo "Review yesterday's commits"

# name: CI triage nudge
*/30 * * * * herdr-cron send --space work --agent triage "Check CI failures and summarize"
```

Run `herdr-cron --skill` for the full agent manual (templates, space resolution, `--json` contracts, and safety rules).

### Stopping and starting the daemon

```sh
herdr-cron daemon stop      # stop scheduling; jobs already running continue
herdr-cron daemon restart   # start it again
```

`daemon stop` leaves the LaunchAgent installed and enabled, so the scheduler also starts again with `daemon install` or at the next desktop login. To keep it off across logins, uninstall it.

### Upgrading herdr-cron

```sh
git pull
mise run install
herdr-cron daemon restart
```

### Uninstalling

```sh
herdr-cron daemon uninstall
rm ~/.local/bin/herdr-cron
```

`daemon uninstall` stops and removes the agent but keeps your config, run history, and logs.

To remove everything, including your crontab, run `mise run uninstall` from the repository. It lists what it will delete and asks first; `mise run uninstall --yes` skips the question. It deletes `~/.local/bin/herdr-cron`, `~/.config/herdr-cron`, `~/.local/state/herdr-cron`, and `~/Library/Logs/herdr-cron`. Paths set in `config.toml` are only reported.

## Configuration and runtime behavior

### Settings

`config.toml` can set any of these:

```toml
crontab   = "crontab"                # The name of the crontab file, default: "crontab"
cwd       = "/Users/you/Work"        # Job CWD, default: your home directory, can be overridden
state_dir = "/Users/you/cron-state"  # Where cron state is stored, default: $XDG_STATE_HOME/herdr-cron or ~/.local/state/herdr-cron
timezone  = "America/New_York"       # Cron timezone, default: TZ or system timezone
hc        = "/absolute/path/to/hc"   # Which hc to use, default: `which hc` on PATH
fresh_mode = "wait"                  # Agent fresh mode, default: "wait"
history_keep_per_job = 200           # Max completed runs kept per job (0 = unlimited)
history_max_days = 30                # Max age in days for completed runs (0 = unlimited)
log_max_bytes = 5242880              # Rotate daemon.log at 5 MiB (minimum 4096 bytes)
log_backups = 3                      # Number of rotated daemon.log.1..N backups to keep

[spaces]
work = "sp2a3e089871ad2f6351e351596bbca352" # Map friendly names to Herdr space IDs for offline resolution
```

Relative paths in the file resolve from its directory. Set `hc_session` or `hc_socket` to use a non-default Core. Settings take precedence over environment defaults (`HERDR_CRON_HC`, `HC_SESSION`, `HC_SOCKET`, and `TZ`). Explicit manual CLI options take precedence over the file.

The LaunchAgent uses the resolved `hc` path, your home, and the relevant XDG and Core settings. It doesn't activate mise or read a shell profile. If the scheduler starts Core, jobs may get only the `hc` directory and standard macOS directories on `PATH`. Use absolute tool paths or set `PATH` in your job scripts.

Run `daemon restart` to pick up changes to `config.toml`. It checks the crontab first; if the crontab has errors, the running scheduler is left alone. The LaunchAgent also records the `hc` path and Core settings. If `doctor` reports that the LaunchAgent does not match your settings (for example, after changing `hc`, `hc_session`, or `hc_socket`), run `herdr-cron daemon install` again. An unchanged install leaves a running scheduler alone. Run `daemon install` from the installed copy in `~/.local/bin`, not from a build directory.

### Crontab rules

- Five time fields followed by a `/bin/sh -c` command. Blank lines and full-line comments are ignored. A `# name: <label>` comment immediately above a job line gives it a display name in `check` and the Herdr sidebar mod (blank lines or other comments reset it; duplicate names are rejected; renaming preserves job identity and history). Lists, ranges, steps, month and weekday names, and Sunday as `0` or `7` are supported. When both day fields are restricted, either may match.
- Timezone comes from `--timezone`, `config.toml`, `TZ`, then the system timezone. Use an IANA name such as `America/New_York`. A skipped local time never fires. A repeated local time can fire twice, once per UTC instant, subject to overlap policy.
- No special `@` schedules, crontab environment assignments, or unescaped `%` stdin syntax. Use `\%` for a literal `%`. Identical job lines are rejected. A job's schedule fields and command define its identity, independent of line order. Editing either creates a new job identity.
- Edits apply while the scheduler runs (see quick start step 5). Deleting the crontab leaves the running scheduler with no jobs; it won't start again until the crontab exists.
- Jobs start in `$HOME` unless `cwd` or `serve --cwd` is set, and inherit Herdr Core’s environment. Keep credentials out of commands: command text appears in supervisor logs and local history.

### Runs and recovery

- Different jobs may run concurrently. A job is skipped if its previous terminal is still live (non-waiting commands like `fresh --detach` or `send` without `--wait` exit immediately, so they do not block later ticks). Missed runs (for example while the machine is asleep or the scheduler is stopped) are skipped and not caught up when it wakes. If Core cannot be reached, dispatch pauses until it can inspect existing runs again.
- State lives in `$XDG_STATE_HOME/herdr-cron` or `~/.local/state/herdr-cron`. Use `--state-dir` for an independent schedule and keep it pointed at the same Core session when restarting. `serve` holds an exclusive OS file lock on `serve.lock` in that directory. A second supervisor exits with an error. The OS releases the lock when the supervisor exits, even after a crash.
- The supervisor records each launch before asking Core to start the job. On restart, it matches labelled terminals to the ledger. A launch that may have happened but cannot be confirmed is marked `unknown`, never reissued.
- Supervisor logs go to stderr and prefix each line with a UTC timestamp, `herdr-cron`, and a level. Run messages show the command, scheduled time (UTC), terminal ID, and exit status. Job output stays in `history`. For manual `serve`, set `RUST_LOG` to change the default level (`info`).
- `history` shows the terminal ID, exit result and output tail (up to 1,000 scrollback lines plus the screen, capped at 64 KiB). It is not a raw stdout/stderr log. The supervisor removes finished terminals only after saving the result. Completed runs are pruned automatically on startup and every 24 hours according to `history_keep_per_job` (default 200) and `history_max_days` (default 30), or on demand with `herdr-cron history prune`. Daemon logs rotate automatically at `log_max_bytes` (default 5 MiB, keeping `log_backups` = 3 backups).

## Linux

On Linux with `systemd --user`, `herdr-cron` supports the same login service workflow as macOS:

```sh
herdr-cron daemon install     # writes ~/.config/systemd/user/herdr-cron.service and starts it
herdr-cron doctor             # checks config, systemd unit, lingering, and Core
herdr-cron daemon stop        # stop scheduling; jobs already running continue
herdr-cron daemon restart     # start/restart with current config.toml and crontab
herdr-cron daemon uninstall   # disable and remove the managed systemd unit
```

Daemon logs on Linux rotate at `~/.local/state/herdr-cron/daemon.log` (or `$XDG_STATE_HOME/herdr-cron/daemon.log`). To keep jobs running after you log out, enable systemd lingering once:

```sh
sudo loginctl enable-linger "$USER"
```

Without `systemd --user` (for example in a container), run `serve` manually inside an `hc` terminal:

```sh
hc run --bg --no-parent --name herdr-cron -- herdr-cron serve
```

`serve` stays in the foreground and reloads the crontab when it changes. Restart it to apply `config.toml` changes. Jobs already started survive a supervisor exit. `hc --keep` does not rerun programs. Both `check` and `serve` also accept an explicit crontab path.

Only one scheduler can use a state directory at a time; stop the login service before running manual `serve` against the same state directory.

## Herdr app mod

A read-only sidebar section for [Herdr.app](https://herdr.dev) lives in `mod/` (`mod/mods/herdr-cron`, `mod/RECIPE.md`, `mod/preview.png`). It shows scheduler status, live `herdr-cron` jobs (click to peek), the crontab schedule, the next run of each job, and the last 5 runs with expandable output tails.

### Install the mod

1. Install the latest `herdr-cron` binary (`mise run install`).
2. Copy (or symlink for development) the mod folder into Herdr's mods directory:

   ```sh
   ln -s "$PWD/mod/mods/herdr-cron" ~/.config/herdr-app/mods/herdr-cron
   herdr-app check ~/.config/herdr-app/mods/herdr-cron
   ```

3. Clone the shipped `main` layout if you haven't already:

   ```sh
   herdr-app do layout.clone '{"name":"main","as":"main-copy"}'
   ```

4. Add the `cron` block as the last child of `sidebar-lists` (directly above `sidebar-footer`) in `~/.config/herdr-app/layouts/main-copy.json`:

   ```json
   { "id": "cron", "type": "block", "size": { "px": 37 }, "content": { "mod": "herdr-cron" } }
   ```

## Development

```sh
mise run build          # target/debug/herdr-cron
mise run build-release  # target/release/herdr-cron
mise run test           # Unit, CLI, clippy, and fmt on current host (also test:macos, test:linux, test:all)
mise run e2e            # Slow e2e tests on current host (also e2e:macos, e2e:linux, e2e:all)
mise run verify         # Full host verification (also verify:macos, verify:linux, verify:all)
mise run linux:setup    # Bootstrap the OrbStack Ubuntu VM for Linux testing
mise run mod-check      # Run mod JS unit tests and validate the Herdr app mod
```

The real Core test creates and stops its own instance with a private socket and scratch state.
