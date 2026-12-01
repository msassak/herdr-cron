# Future plans

Notes for work after the [MVP](herdr-cron.md).

## Write a complete README

Start with the [onboarding and installation plan](onboarding.md).

- **Installation:** Walk through installing Herdr Core and `hc`, setting up Rust with mise, installing `herdr-cron`, and verifying it is on `PATH`.
- **Getting started:** Create a crontab, preview the next run with `check`, start `serve`, attach to a job, and inspect its result with `history`.
- **How it works:** Explain what `herdr-cron` owns versus what Core owns, where state lives, how overlap and missed runs work, and what restart recovery can and cannot guarantee.
- **Development:** Cover mise, the build and lint commands, all three test tasks, and how the end-to-end test isolates Core.

## Run the supervisor at login

Use a per-user OS service for regular use and foreground `serve` for testing. See the [login service and doctor plan](login-service.md).

## Define crontab compatibility

Keep the current five-field format as the baseline. Document the exact supported syntax and decide which gaps are worth closing: environment assignments, `@daily`-style schedules, and `%` input handling. Decide whether features such as per-job working directories or stable names belong in crontab syntax or a separate config. Add compatibility tests for any new syntax.

## Explore a Herdr desktop mod

Start with a read-only view: show upcoming runs, live jobs, and recent results; let users attach to a running terminal. Decide what structured CLI output the mod needs. Keep the scheduler independent of the app so closing the app does not stop scheduling. Defer editing schedules, triggering jobs, or managing the supervisor until the read-only flow is useful.
