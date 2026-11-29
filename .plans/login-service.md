# Run herdr-cron at OS login

## What the user should get

Set up a schedule once, then log in normally. Jobs run without opening a terminal, Herdr.app, or an `hc` pane for the scheduler. Jobs still run in attachable Herdr Core terminals. Closing a terminal, locking the screen, or switching users must not stop scheduling. Logging out ends scheduling; signing in again does not replay missed runs. No `sudo`, system-wide service, or shell startup edits.

For the first version, **macOS login means GUI login**. On Linux, use the first eligible OS login registered with systemd-logind and stop on the last logout. That can include an SSH or console login registered by PAM, but not a new terminal window in an existing desktop session. macOS SSH-only login support is out of scope for this version.

## Setup and daily use

1. Install `hc` and `herdr-cron`. Create a crontab and an optional settings file in `~/.config/herdr-cron` (respect `XDG_CONFIG_HOME`). Preview the schedule with `herdr-cron check`.
2. Run `herdr-cron login install` to install and enable the per-user service and start it if already logged in. Run preflight checks before enabling it. Re-running installation should be safe; do not overwrite an unrelated service with the same name.
3. Run `herdr-cron doctor` to check the configuration, next-login setup, and current service state. Use `herdr-cron history` for job results. Document where to read supervisor logs and how to restart the service after changing the crontab.
4. Run `herdr-cron login uninstall` to stop and remove the user service without deleting the crontab, state, or run history. Manual `serve` remains available for testing.

Use one shared config loader for `serve`, `check`, `doctor`, and the installer. Resolve the crontab path, timezone, job working directory, state directory, `hc` executable, and Core target from the same settings and defaults. Keep explicit CLI paths for manual use. The installed service uses absolute executable/config paths and a deliberate environment; it must not depend on a terminal's `PATH`, mise activation, `HC_TERMINAL_ID`, or shell profile. It must reach the same Core session on each restart, including when the user has a custom `HC_SESSION` or `HC_SOCKET`.

## Platform setup

| | macOS | Linux |
|---|---|---|
| Service | `~/Library/LaunchAgents/<label>.plist`, in the user's `gui/<uid>` domain. Use an Aqua LaunchAgent, not a LaunchDaemon or the generic `user/<uid>` domain. | A `systemd --user` unit with `WantedBy=default.target` in the **user** manager. Require systemd-logind and a login that starts the user manager. |
| Install and start | Check plist syntax; use `launchctl enable` and `bootstrap` in the GUI domain. `RunAtLoad` starts the scheduler. | Reload the user manager and `systemctl --user enable --now herdr-cron.service`. |
| Recovery and logs | Restart unexpected failures with throttling. Write supervisor logs to a documented per-user path. | Use `Restart=on-failure` with a delay. Read logs with `journalctl --user -u herdr-cron.service`. |
| Logout | Let `launchd` stop the agent as the GUI login ends. | The user manager can stay alive briefly after the final logout. Check logind before dispatch so no new job starts during that grace period. If session state cannot be read, pause dispatch. |

**Linux: lingering is incompatible with this setup.** A lingering user manager starts at boot and survives logout. Also check for an infinite user-manager stop delay. Refuse login setup if the user manager is configured to survive logout, and explain the conflict in `doctor`. Never change lingering or system-wide logind settings automatically: other services or Herdr Core may rely on them. Supporting login-only scheduling while the user manager lingers would need a separate session-aware start/stop mechanism. Test whether normal local `hc` startup changes lingering before shipping the Linux setup; if it does, the simple unit is not sufficient.

At login, verify that the service can reach or start Core without Herdr.app already open. Core must run under its own lifecycle, not inside the scheduler’s process group or systemd service cgroup where stopping the scheduler could kill Core and its terminals. Verify this with a cold Core start and a scheduler restart. If Core is not ready, report it and pause dispatch; recover when it is reachable without replaying missed minutes. On logout, stop the **scheduler** and leave the ledger consistent. Don’t stop Core or kill unrelated terminals. Already-started jobs follow Core's own logout behavior; don’t promise that they finish or that they are canceled.

## `herdr-cron doctor`

Read-only. Don't enable or start anything, run a scheduled command, or create or modify the ledger. Report problems together with the next step to fix each one.

- **Config:** Parse the entire effective configuration and crontab with file and line diagnostics. Check timezone, upcoming occurrences, readable inputs, executable paths, working directory, and state/log directory permissions. Check the effective service environment, not just the interactive shell's `PATH`. Don't print secrets or execute jobs to check whether they work.
- **Next login:** Distinguish missing, installed but disabled, enabled, and unverifiable. Check the expected service file, effective launch command and paths, and overrides. On macOS, check the GUI domain and persistent launchd disable state; a plist alone is not proof. On Linux, check effective unit enablement and the logind policy, not just the unit file.
- **Right now:** Separately show running, stopped, failed, or not in a supported login. Check Core reachability without waking it, or report the check as unavailable. A running process doesn't prove login startup is enabled; a logged-out user isn't expected to have a running scheduler.
- Exit nonzero for invalid config or broken/unverifiable login setup. Print warnings separately from errors.

## Acceptance checks

- On macOS and a systemd Linux machine, install once, log out, and log in again. A harmless scheduled job runs without opening Herdr.app or a terminal. On logout, verify from outside the user's session that no new run starts. On Linux, check two concurrent logins and the final-logout grace period; test that lingering is flagged without modifying it.
- Kill the scheduler while logged in. The OS restarts it, Core and its terminals survive, and the scheduler recovers the same state without duplicate launches. Verify clean uninstall and that config and history remain.
- Run `doctor` with valid, invalid, missing, disabled, and stale service configuration. Include an enabled-but-failed service and an enabled service outside a login. Test config parsing and service generation without touching the user's actual launch agents or units.

References: Apple’s [launchd guide](https://developer.apple.com/library/archive/documentation/MacOSX/Conceptual/BPSystemStartup/Chapters/CreatingLaunchdJobs.html), [loginctl](https://www.freedesktop.org/software/systemd/man/latest/loginctl.html), and [logind.conf](https://www.freedesktop.org/software/systemd/man/latest/logind.conf.html#UserStopDelaySec=).
