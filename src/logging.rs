//! Log `serve` diagnostics to stderr, including when launchd redirects it to a file.

use std::io::Write as _;

pub fn init() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .target(env_logger::Target::Stderr)
        .format(|buf, record| {
            let timestamp = buf.timestamp_millis();
            let level = record.level();
            for line in record.args().to_string().lines() {
                writeln!(buf, "{timestamp} herdr-cron {level}: {line}")?;
            }
            Ok(())
        })
        .init();
}
