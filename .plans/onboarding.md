# Onboarding and installation

Goal: a new macOS user installs herdr-cron, sees a test job succeed, and adds their own jobs by following a short procedure. Each command says what to run next.

## Decisions

- Install `herdr-cron` to `~/.local/bin`, next to `hc`.
- No prebuilt binaries or Homebrew for now. Users build from source with mise.
- The macOS login service is the main setup. On Linux, `serve` is the only option and must be started manually.

## Problems in the current setup

1. `cargo install` writes to `~/.cargo/bin`, which may not be on `PATH`, so `herdr-cron` is not found.
2. The README describes manual `serve` in an `hc` terminal before the login service.
3. The README says "macOS or Linux," but `daemon` and `doctor` are macOS-only.
4. `daemon install` saves the path of the binary that ran it. Running `./target/release/herdr-cron daemon install` ties the service to a build folder that `cargo clean` or a rebuild can break.
5. Applying crontab edits needs a long `launchctl kickstart` command. Upgrades also need a restart, which the README does not mention.
6. No step confirms the first run: when the test job runs and how to check that it succeeded.
7. Commands don't print the next step.
8. No link to `hc` installation. No list of files to delete for a full uninstall.

## User procedure (macOS)

Requirements: macOS desktop login, `hc` installed (`hc --version` works), and mise.

1. **Install**
   ```sh
   git clone https://github.com/msassak/herdr-cron && cd herdr-cron
   mise install
   mise run install        # installs to ~/.local/bin
   herdr-cron --version
   ```
2. **Create a test schedule**
   ```sh
   herdr-cron init         # writes config.toml and a Hello world crontab
   herdr-cron check        # shows when it runs next
   ```
3. **Start it at login**
   ```sh
   herdr-cron daemon install
   herdr-cron doctor       # expect no errors
   ```
4. **Confirm the first run.** After the time shown by `check` (up to 5 minutes):
   ```sh
   herdr-cron history --limit 1   # "succeeded" with "Hello world" output
   ```
5. **Add your own jobs.** Edit `~/.config/herdr-cron/crontab`, then:
   ```sh
   herdr-cron check
   herdr-cron daemon restart
   ```

Daily use:

| Task | Command |
|---|---|
| Recent runs and output | `herdr-cron history` |
| Scheduler log | `tail -f ~/Library/Logs/herdr-cron/daemon.log` |
| Watch a running job | `hc attach <terminal>` (Ctrl+\ detaches) |
| Health check | `herdr-cron doctor` |

Upgrade: `git pull && mise run install && herdr-cron daemon restart`.

Uninstall: `herdr-cron daemon uninstall`, then delete `~/.local/bin/herdr-cron`. Optionally delete `~/.config/herdr-cron`, `~/.local/state/herdr-cron`, and `~/Library/Logs/herdr-cron`.

## Changes

1. **`mise run install`:** build the release binary, copy it to a temporary file in `~/.local/bin`, then rename it to `herdr-cron`. Renaming replaces the file in one step, so a running scheduler keeps the old file until restart. Avoid `cargo install`, which leaves `.crates.toml` and `.crates2.json` in `~/.local`. Print a warning if `~/.local/bin` is not on `PATH`.
2. **`herdr-cron daemon restart`:** restart the loaded agent with `launchctl kickstart -k`. Apply the same ownership checks as install and uninstall. Never restart a foreign service. If the agent is not loaded, say so and suggest `daemon install`.
3. **Stable executable path:** `daemon install` refuses to run from a Cargo `target/` directory and tells the user to run `mise run install` first.
4. **Next steps in output:**
   - `init` → `herdr-cron check`, then `herdr-cron daemon install`.
   - `daemon install` → `herdr-cron doctor`.
   - A clean `doctor` → when the next run is due and to check `herdr-cron history` after it.
5. **README:**
   - Put the five-step quick start first, followed by daily use, upgrade, and uninstall.
   - Link to `hc` installation.
   - Move manual `serve` to a section for Linux and testing.
   - Keep settings, crontab rules, and recovery details after the quick start.
6. **`mise run uninstall`:** for development and testing, remove the LaunchAgent (with `daemon uninstall`), then delete the binary and the default config, state, and log directories. Ask first unless `--yes` is given. Report, but don't delete, paths set in `config.toml`.
7. **Tests:**
   - Unit tests for `daemon restart` with mocked launchctl: loaded, not loaded, foreign, and no GUI session.
   - Unit tests for rejecting a `target/` path.
   - A CLI test for the `init` → `check` → `doctor` next-step messages.
   - Verify the install task in a temporary `--root`.

## Out of scope

- Prebuilt binaries, Homebrew, and other package managers.
- A Linux login service.
- Reloading the crontab automatically when the file changes.
