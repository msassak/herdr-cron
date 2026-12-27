# Run history retention and log rotation

Goal: keep `runs.sqlite3` and `daemon.log` bounded on disk without root privileges or external daemons, on both macOS and Linux.

## Problem

Two files grow unbounded today:
1. **`runs.sqlite3`** (`~/.local/state/herdr-cron/runs.sqlite3`): stores up to 64 KiB of terminal output per run and is never pruned.
2. **`daemon.log`** (`~/Library/Logs/herdr-cron/daemon.log` on macOS): opened once by launchd via `StandardOutPath`/`StandardErrorPath` in append mode. Externally renaming or deleting the file does not free space until `serve` restarts.

## Decisions

### 1. Run history retention (`runs.sqlite3`)
- **Automatic retention in `serve`:**
  - `config.toml` settings:
    - `history_keep_per_job`: max completed runs kept per `job_id` (default `200`; `0` = unlimited).
    - `history_max_days`: optional max age in days for completed runs (default `30`; `0` = unlimited).
  - `serve` prunes opportunistically (e.g. once every 24 h and at startup), never deleting `launching` or `running` rows.
  - Enable `PRAGMA auto_vacuum = INCREMENTAL` and run `PRAGMA incremental_vacuum` after pruning so the SQLite file actually shrinks on disk.
- **Manual CLI subcommand:**
  - `herdr-cron history prune [--keep-per-job N] [--older-than <days>] [--json]` for on-demand cleanup (returns deleted count in plain text and `--json`).

### 2. Daemon log rotation (`daemon.log`)
- **Self-rotating log writer in `herdr-cron serve`:**
  - `logging.rs` writes directly to the configured log file (`--log-file` or `log_file` in `config.toml`; LaunchAgent passes `~/Library/Logs/herdr-cron/daemon.log`).
  - Rotate when the file exceeds a size cap (default `5 MiB`, keeping `3` backups: `daemon.log.1`..`daemon.log.3`). Configurable via `log_max_bytes` / `log_backups` if needed.
  - Keep LaunchAgent `StandardErrorPath` pointed at a small crash/panic log (or `daemon.log` only for pre-init panics) so panics are never lost, while normal `serve` logs go through the rotating writer.
  - Avoids `newsyslog` (requires root `/etc/newsyslog.d/`) and works identically on macOS and Linux.

## Tests

- **Unit (`ledger`):** pruning respects `keep_per_job`, `older_than`, never deletes `launching`/`running` rows, and preserves newest runs per job.
- **Unit (`logging`):** rotating writer rolls over at size limit, keeps at most `N` backups, and writes cleanly across rotations.
- **CLI (`tests/cli.rs`):** `history prune` (plain + `--json`) deletes expected rows and reports count.

## Out of scope

- `newsyslog` / `logrotate` integration.
- Compression of rotated log files.
