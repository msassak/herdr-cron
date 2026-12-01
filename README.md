# herdr-cron

User-level cron that plays nice with herdr core. herdr-cron runs scheduled commands in attachable hc terminals.
It's a standalone supervisor built on top of hc and outside of system cron, optimized for herdr use cases including
waking agents to perform specific tasks.

## Get started

Requires macOS or Linux, `hc` on `PATH`, and a Rust toolchain and C compiler to build (SQLite is bundled). Tested with `hc` 0.1.22.

```sh
mise install
mise exec -- cargo install --locked --path .
```

```sh
herdr-cron init
herdr-cron check
```

`init` creates `config.toml` and a crontab that echoes "Hello world" every five minutes in `~/.config/herdr-cron/` (or `$XDG_CONFIG_HOME/herdr-cron/`). If either file already exists, it leaves both alone. It does not start the scheduler. Edit the crontab to set your own schedule.

For a manual run, use `herdr-cron serve`. Both `check` and `serve` also accept an explicit crontab path. To attach to the supervisor itself, start it in an `hc` terminal:

```sh
hc run --bg --no-parent --name herdr-cron -- \
  herdr-cron serve "$HOME/.config/herdr-cron/crontab"
```

`serve` stays in the foreground and reads the file once. Restart it to apply changes. Jobs already started survive a supervisor exit. `hc --keep` does not rerun programs.

## Start at macOS login

From your regular user account, with any manual `serve` stopped:

```sh
herdr-cron daemon install
herdr-cron doctor
```

This installs a LaunchAgent that runs while you're logged into the macOS desktop. You don't need an open terminal or Herdr.app. SSH-only login doesn't start it. `doctor` checks your settings, reports whether the agent is enabled for login and whether it is running now, and suggests fixes without changing anything. It uses color in a terminal; set `NO_COLOR=1` for plain text.

Supervisor logs are in `~/Library/Logs/herdr-cron/daemon.log`. Use `herdr-cron history` for job output. After editing the crontab, restart the loaded agent:

```sh
launchctl kickstart -k "gui/$(id -u)/com.github.msassak.herdr-cron"
```

If you change the `hc` executable, login environment, or Core target, run `herdr-cron daemon install` again to refresh the agent. An unchanged install leaves a running scheduler alone. `herdr-cron daemon uninstall` stops and removes the agent but keeps your config, logs, and run history.

### Optional settings

In the same config directory as the default crontab, add `config.toml` to customize any of these settings:

```toml
crontab = "crontab"                 # Default: the sibling crontab file
cwd = "/Users/you/Work"            # Default: your home directory
state_dir = "/Users/you/cron-state" # Default: $XDG_STATE_HOME/herdr-cron or ~/.local/state/herdr-cron
timezone = "America/New_York"     # Default: TZ or system timezone
hc = "/absolute/path/to/hc"        # Default: find hc on PATH
```

Relative paths in the file resolve from its directory. Set `hc_session` or `hc_socket` to use a non-default Core. Settings take precedence over environment defaults (`HERDR_CRON_HC`, `HC_SESSION`, `HC_SOCKET`, and `TZ`). Explicit manual CLI options take precedence over the file.

The LaunchAgent uses the resolved `hc` path, your home, and the relevant XDG and Core settings. It doesn't activate mise or read a shell profile. If the scheduler starts Core, jobs may get only the `hc` directory and standard macOS directories on `PATH`. Use absolute tool paths or set `PATH` in your job scripts.

## Crontab rules

- Five time fields followed by a `/bin/sh -c` command. Blank lines and full-line comments are ignored. Lists, ranges, steps, month and weekday names, and Sunday as `0` or `7` are supported. When both day fields are restricted, either may match.
- Timezone comes from `--timezone`, `config.toml`, `TZ`, then the system timezone. Use an IANA name such as `America/New_York`. A skipped local time never fires. A repeated local time can fire twice, once per UTC instant, subject to overlap policy.
- No special `@` schedules, crontab environment assignments, or unescaped `%` stdin syntax. Use `\%` for a literal `%`. Identical job lines are rejected. A job's schedule fields and command define its identity, independent of line order. Editing either creates a new job identity.
- Jobs start in `$HOME` unless `cwd` or `serve --cwd` is set, and get Herdr Core’s environment. Keep credentials out of commands: command text appears in supervisor logs and local history.

## Runs and recovery

- Different jobs may run concurrently. A job is skipped if its previous terminal is still live. Missed minutes are not replayed. If Core cannot be reached, dispatch pauses until it can inspect existing runs again.
- State lives in `$XDG_STATE_HOME/herdr-cron` or `~/.local/state/herdr-cron`. Use `--state-dir` for an independent schedule and keep it pointed at the same Core session when restarting. `serve` holds an exclusive OS file lock on `serve.lock` in that directory. A second supervisor exits with an error. The OS releases the lock when the supervisor exits, even after a crash.
- The supervisor records each launch before asking Core to start the job. On restart, it matches labelled terminals to the ledger. A launch that may have happened but cannot be confirmed is marked `unknown`, never reissued.
- Supervisor logs go to stderr and prefix each line with a UTC timestamp, `herdr-cron`, and a level. Run messages show the command, scheduled time (UTC), terminal ID, and exit status. Job output stays in `history`. For manual `serve`, set `RUST_LOG` to change the default level (`info`).
- `history` shows the terminal ID, exit result and output tail (up to 1,000 scrollback lines plus the screen, capped at 64 KiB). It is not a raw stdout/stderr log. The supervisor removes finished terminals only after saving the result. Run history is not automatically pruned.

## Local builds

```sh
mise run build          # target/debug/herdr-cron
mise run build-release  # target/release/herdr-cron
```

## Tests

```sh
mise run tests       # Unit and CLI tests
mise run tests-e2e   # Real Core test
mise run tests-all   # Both
```

The real Core test creates and stops its own instance with a private socket and scratch state.
