# Reload the crontab automatically

Goal: a running scheduler picks up crontab edits without `daemon restart`. A valid edit replaces the schedule. An invalid edit is logged at WARN and the scheduler keeps the last valid schedule. Startup is unchanged: an invalid crontab stops `serve` from starting.

Applies to `serve` in general, so the LaunchAgent and manual Linux runs both get it.

## Decisions

- **Detect by polling contents.** The loop already wakes at least every 10 s and at each minute boundary. On each wake, before dispatch, read the crontab and compare its bytes with the last bytes seen. No file-watch dependency. Comparing contents, not mtime, handles editors that save by rename, symlinked crontabs (dotfiles), and coarse mtime.
- **Check before dispatch.** The minute-boundary wake rereads first, so an edit saved before minute M is used for M. Up to 10 s delay is fine; `daemon restart` applies an edit immediately.
- **Partial saves.** When the bytes change, wait briefly (about 200 ms) and read again. Act only if both reads match. Otherwise treat as unchanged and retry next wake. Prevents loading a half-written file that happens to parse.
- **Invalid or unreadable crontab:** WARN and keep the last valid schedule. Repeat the WARN on every wake (about every 10 s) until the crontab is fixed, so it is not lost in the log.
- **Deleted crontab:** zero jobs, logged at WARN once. Startup still fails without a crontab. An empty or comment-only file is valid and means zero jobs.
- **Valid change:** INFO with the job count and how many job identities were added and removed. Job identity is already schedule fields + command, so unchanged lines keep identity and overlap protection.
- **Running jobs are not affected.** Reconciliation reads the ledger, not the job list, so runs of removed jobs are still collected. A minute already dispatched is not dispatched again; a job added after its minute was dispatched first runs at its next occurrence.
- **Back to valid:** after a WARN, the next valid content reloads normally and logs INFO.
- **Scope: crontab only.** `config.toml` (timezone, cwd, hc, state dir, crontab path) still needs `daemon restart`. `daemon restart` stays for that and for upgrades.

## Design

Keep the decision pure and the I/O at the edge.

1. `schedule` / `config`: split `Settings::jobs` into reading bytes and parsing, so the supervisor can parse bytes it already read. Error text still names the crontab path.
2. `supervisor`: a `Schedule` value holding the last seen bytes, the last error message, and the parsed jobs.
3. A function `review(schedule, first, second) -> Review` that depends only on its inputs. `first` is a read result; `second` is called only when `first` differs from the current contents:
   - `Unchanged`: same contents as the served schedule, or the two reads differ.
   - `Replaced(Schedule)`: new valid contents or a deleted file.
   - `Rejected(message)`: bad content or read error.
   The loop logs and keeps or swaps the schedule. A rejected crontab is reviewed again on the next wake, so the WARN repeats.
4. `serve` takes a crontab source (a function returning `io::Result<Vec<u8>>`) plus the jobs parsed at startup. `main` passes a reader for `settings.crontab`. Tests pass fakes.
5. `Dispatch` stops borrowing a fixed `&[Job]`; `minute` takes the current jobs as an argument.

## Docs and messages

- README: quick start step 5 becomes "edit the crontab; `herdr-cron check` to preview; the scheduler applies it within about 10 seconds. Check the daemon log for `reloaded crontab` or a warning." Daily-use table: `daemon restart` applies `config.toml` changes and upgrades. Update the `serve` note ("reads the crontab once") and the settings section.
- `daemon restart` help and output: unchanged behavior; help text says it rereads settings.
- `doctor`: for an invalid crontab, the hint says a running scheduler keeps its last valid crontab.

## Tests

- Unit (`review`): unchanged bytes; valid change with added/removed counts; invalid change keeps old jobs and is rejected again on the next review; read error keeps old jobs; deleted file gives zero jobs; invalid then valid reloads; two reads differing is `Unchanged`.
- Unit (refresh + dispatch with fake core and fake source): an edit dispatches the new job at the next minute; a removed job does not dispatch.
- CLI: existing tests for startup failure on an invalid crontab and `daemon restart` refusal stay as they are.
- CLI (slow, ignored by default, run by `tests-e2e`): `serve` with a fake `hc`; write an invalid crontab, expect repeated WARNs; fix it, expect the reload INFO and no more WARNs.

## Out of scope

- Reloading `config.toml`.
- Filesystem event APIs (FSEvents, inotify).
- A `reload` command or signal (SIGHUP). Possible later if polling proves too slow.
