use router::usage::{UsageLog, UsageLogConfig};
use std::{io, path::Path};

pub const OFFLINE: &str = "http://127.0.0.1:1";

pub fn usage_log(endpoint: &str, directory: &Path) -> io::Result<UsageLog> {
    UsageLog::open(&UsageLogConfig {
        endpoint,
        password: Some("usage-password"),
        directory,
        max_bytes: 1024 * 1024,
    })
}
