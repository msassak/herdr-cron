# Run herdr-cron at macOS login

## What the user should get

Set up a schedule once, then log in normally. Jobs run without opening a terminal, Herdr.app, or an `hc` pane for the scheduler. Jobs still run in attachable Herdr Core terminals. Closing a terminal, locking the screen, or switching users must not stop scheduling. Logging out ends scheduling; signing in again does not replay missed runs. No `sudo`, system-wide service, or shell startup edits.

The service starts at **macOS desktop login**, not SSH login. Existing manual `serve` behavior is unchanged.

## Setup and daily use

1. Install `hc` and `herdr-cron`. Create a crontab and an optional settings file in `~/.config/herdr-cron` (respect `XDG_CONFIG_HOME`). Preview the schedule with `herdr-cron check`.
2. Run `herdr-cron daemon install` to install and enable the per-user service and start it if already logged in. Run preflight checks before enabling it. Re-running installation should be safe; do not overwrite an unrelated service with the same name.
3. Run `herdr-cron doctor` to check the configuration, next-login setup, and current service state. Use `herdr-cron history` for job results. Document where to read supervisor logs and how to restart the service after changing the crontab.
4. Run `herdr-cron daemon uninstall` to stop and remove the user service without deleting the crontab, state, or run history. Manual `serve` remains available for testing.

Use one shared config loader for `serve`, `check`, `doctor`, and the installer. Resolve the crontab path, timezone, job working directory, state directory, `hc` executable, and Core target from the same settings and defaults. Keep explicit CLI paths for manual use. The installed service uses absolute executable/config paths and a deliberate environment; it must not depend on a terminal's `PATH`, mise activation, `HC_TERMINAL_ID`, or shell profile. It must reach the same Core session on each restart, including when the user has a custom `HC_SESSION` or `HC_SOCKET`.

## macOS setup

Use an **Aqua LaunchAgent**: a `launchd` job that runs as the logged-in user in their desktop session (`gui/<uid>`). It starts at desktop login and stops at logout. It does not need a window or an open app. A **LaunchDaemon** runs in the system domain, can start before anyone logs in, and is not stopped by user logout. It can run under a specified user account, but that does not put it in that user’s desktop session. The CLI calls this `daemon` management; it installs a LaunchAgent, not a system LaunchDaemon.

- Generate and check `~/Library/LaunchAgents/<label>.plist` with `RunAtLoad`. Use `launchctl enable` and `bootstrap` in the GUI domain. If no GUI session exists, write the plist for next desktop login and report any enablement that could not be verified.
- Restart unexpected failures with throttling. Set `StandardErrorPath` to the absolute path of `~/Library/Logs/herdr-cron/daemon.log`. Keep job output in `herdr-cron history`.
- Let `launchd` stop the agent at logout. Uninstall with `bootout` when loaded and remove only the managed plist.

At login, verify that the service can reach or start Core without Herdr.app already open. Core must run outside the scheduler’s process group so stopping the scheduler does not kill Core and its terminals. Verify this with a cold Core start and a scheduler restart. If Core is not ready, report it and pause dispatch; recover when it is reachable without replaying missed minutes. On logout, stop the **scheduler** and leave the ledger consistent. Don’t stop Core or kill unrelated terminals. Already-started jobs follow Core's own logout behavior; don’t promise that they finish or that they are canceled.

## `herdr-cron doctor`

Read-only. Don't enable or start anything, run a scheduled command, or create or modify the ledger. Report problems together with the next step to fix each one.

- **Config:** Parse the entire effective configuration and crontab with file and line diagnostics. Check timezone, upcoming occurrences, readable inputs, executable paths, working directory, and state/log directory permissions. Check the effective service environment, not just the interactive shell's `PATH`. Don't print secrets or execute jobs to check whether they work.
- **Next login:** Distinguish missing, installed but disabled, enabled, and unverifiable. Check the plist, effective launch command and paths, GUI domain, and persistent launchd disable state. A plist alone is not proof.
- **Right now:** Separately show running, stopped, failed, or not in a supported login. Check Core reachability without waking it, or report the check as unavailable. A running process doesn't prove login startup is enabled; a logged-out user isn't expected to have a running scheduler.
- Exit nonzero for invalid config or broken/unverifiable login setup. Print warnings separately from errors.

## Acceptance checks

- On macOS, install once, log out, and log in again. A harmless scheduled job runs without opening Herdr.app or a terminal. On logout, verify from outside the user's session that no new run starts.
- Kill the scheduler while logged in. The OS restarts it, Core and its terminals survive, and the scheduler recovers the same state without duplicate launches. Verify clean uninstall and that config and history remain.
- Run `doctor` with valid, invalid, missing, disabled, and stale service configuration. Include an enabled-but-failed service and an enabled service outside a login. Test config parsing and plist generation without touching the user's actual LaunchAgents.

Reference: Apple’s [launchd guide](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html).
