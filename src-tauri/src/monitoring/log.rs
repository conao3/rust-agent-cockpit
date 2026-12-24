use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::OnceLock,
};

static MONITORING_LOG_ROOT: OnceLock<PathBuf> = OnceLock::new();

pub(crate) fn configure_monitoring_log_root(cockpit_root: &Path) {
    let _ = MONITORING_LOG_ROOT.set(cockpit_root.to_path_buf());
}

pub(crate) const MONITORING_LOG_MAX_BYTES: u64 = 10 * 1024 * 1024;

pub(crate) fn rotated_log_path(path: &Path) -> PathBuf {
    let mut raw = path.as_os_str().to_os_string();
    raw.push(".1");
    PathBuf::from(raw)
}

pub(crate) fn append_jsonl_event_to_path(
    path: &Path,
    max_bytes: u64,
    value: &serde_json::Value,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    if let Ok(metadata) = fs::metadata(path) {
        if metadata.len() >= max_bytes {
            let _ = fs::rename(path, rotated_log_path(path));
        }
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{value}")
}

pub(crate) fn resolve_monitoring_log_path(file_name: &str) -> Option<PathBuf> {
    if let Ok(custom_dir) = std::env::var("COCKPIT_MONITORING_LOG_DIR") {
        let trimmed = custom_dir.trim();
        if trimmed.is_empty() {
            return None;
        }
        return Some(PathBuf::from(trimmed).join(file_name));
    }
    if cfg!(test) {
        return None;
    }
    MONITORING_LOG_ROOT
        .get()
        .map(|root| root.join("logs/monitoring").join(file_name))
}

pub(crate) fn emit_monitoring_jsonl_log(tag: &str, file_name: &str, value: serde_json::Value) {
    if !cfg!(test) {
        eprintln!("[{tag}] {value}");
    }
    if let Some(path) = resolve_monitoring_log_path(file_name) {
        let _ = append_jsonl_event_to_path(&path, MONITORING_LOG_MAX_BYTES, &value);
    }
}

pub(crate) fn log_monitoring_event(value: serde_json::Value) {
    emit_monitoring_jsonl_log("monitoring", "lifecycle.jsonl", value);
}

pub(crate) fn log_monitoring_runner_event(value: serde_json::Value) {
    emit_monitoring_jsonl_log("monitoring-runner", "runner.jsonl", value);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDirGuard;

    #[test]
    fn append_jsonl_event_to_path_rotates_when_exceeding_max_bytes() {
        let dir = TempDirGuard::new("p04-log-rotate");
        let log_path = dir.join("runner.jsonl");
        let rotated_path = dir.join("runner.jsonl.1");

        append_jsonl_event_to_path(
            &log_path,
            48,
            &serde_json::json!({"event":"first","padding":"012345678901234567890123456789"}),
        )
        .unwrap();
        assert!(log_path.exists());
        assert!(!rotated_path.exists());

        append_jsonl_event_to_path(&log_path, 48, &serde_json::json!({"event":"second"})).unwrap();
        assert!(rotated_path.exists());
        let rotated_text = fs::read_to_string(&rotated_path).unwrap();
        let current_text = fs::read_to_string(&log_path).unwrap();
        assert!(rotated_text.contains("\"first\""));
        assert!(current_text.contains("\"second\""));
        assert!(!current_text.contains("\"first\""));
    }
}
