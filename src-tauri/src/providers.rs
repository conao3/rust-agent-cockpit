use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    env, fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderRequest {
    session_id: Option<String>,
}

#[derive(Serialize, Default)]
pub(crate) struct ProviderSnapshot {
    samples: Vec<Sample>,
    sessions: Vec<Session>,
    events: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Sample {
    provider: String,
    binary: String,
    period: String,
    label: String,
    remaining: f64,
    observed: String,
    start: Option<String>,
    reset: Option<String>,
}

#[derive(Deserialize)]
struct Metadata {
    pid: u32,
    cwd: String,
    start_ticks: Option<u64>,
}

#[derive(Serialize)]
struct Session {
    id: String,
    cwd: String,
    pid: u32,
    status: &'static str,
}

fn absolute(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn session_root() -> Option<PathBuf> {
    if env::var_os("CAGENT_SESSION_DIR").is_some_and(|s| !s.is_empty()) {
        return absolute("CAGENT_SESSION_DIR");
    }
    let home = absolute("HOME");
    let root = absolute("XDG_RUNTIME_DIR")
        .or_else(|| absolute("XDG_STATE_HOME"))
        .or_else(|| home.as_ref().map(|p| p.join(".local/state")))
        .map(|p| p.join("cagent/session"));
    root.filter(|p| p.exists()).or_else(|| {
        let legacy = home?.join(".cagent");
        let sessions = legacy.join("sessions");
        Some(if sessions.exists() { sessions } else { legacy })
    })
}

pub(crate) fn snapshot(req: ProviderRequest) -> ProviderSnapshot {
    let quota = absolute("COCKPIT_QUOTA_FILE")
        .or_else(|| absolute("HOME").map(|p| p.join(".llm-quota/history.jsonl")));
    ProviderSnapshot {
        samples: quota.as_deref().map(read_quota).unwrap_or_default(),
        ..session_root()
            .as_deref()
            .map(|root| sessions(root, req.session_id.as_deref()))
            .unwrap_or_default()
    }
}

fn tail(path: &Path, limit: u64) -> Option<Vec<u8>> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let offset = len.saturating_sub(limit);
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut data = Vec::new();
    file.take(limit).read_to_end(&mut data).ok()?;
    if offset > 0 {
        let newline = data.iter().position(|b| *b == b'\n')?;
        data.drain(..=newline);
    }
    Some(data)
}

fn sample(report: &Value, window: &Value, observed: &str) -> Option<Sample> {
    let remaining = window["RemainingPercent"].as_f64()?;
    if !(0.0..=100.0).contains(&remaining) {
        return None;
    }
    Some(Sample {
        provider: report["Provider"].as_str()?.into(),
        binary: report["Binary"].as_str()?.into(),
        period: window["PeriodType"].as_str()?.into(),
        label: window["Label"].as_str()?.into(),
        remaining,
        observed: observed.into(),
        start: window["PeriodStart"].as_str().map(String::from),
        reset: window["ResetsAt"].as_str().map(String::from),
    })
}

fn read_quota(path: &Path) -> Vec<Sample> {
    let data = tail(path, 1024 * 1024).unwrap_or_default();
    let mut samples = Vec::new();
    let mut collect = |value: Value| {
        let Some(observed) = value["ObservedAt"].as_str() else {
            return;
        };
        let reports = value["Results"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(std::slice::from_ref(&value));
        for report in reports {
            if let Some(windows) = report["Windows"].as_array() {
                samples.extend(windows.iter().filter_map(|w| sample(report, w, observed)));
            }
        }
    };
    if let Ok(value) = serde_json::from_slice(&data) {
        collect(value);
    } else {
        for line in data.split(|b| *b == b'\n') {
            if let Ok(value) = serde_json::from_slice(line) {
                collect(value);
            }
        }
    }
    samples
}

#[cfg(target_os = "linux")]
fn status(meta: &Metadata) -> &'static str {
    let stat = match fs::read_to_string(format!("/proc/{}/stat", meta.pid)) {
        Ok(stat) => stat,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return "stale",
        Err(_) => return "unknown",
    };
    let Some((_, fields)) = stat.rsplit_once(')') else {
        return "unknown";
    };
    let mut fields = fields.split_whitespace();
    if matches!(fields.next(), Some("Z" | "X"))
        || meta
            .start_ticks
            .is_some_and(|ticks| fields.nth(18).and_then(|s| s.parse().ok()) != Some(ticks))
    {
        "stale"
    } else {
        "running"
    }
}

#[cfg(not(target_os = "linux"))]
fn status(meta: &Metadata) -> &'static str {
    let _ = meta.start_ticks;
    #[cfg(unix)]
    if let Ok(output) = std::process::Command::new("/bin/ps")
        .args(["-p", &meta.pid.to_string(), "-o", "stat="])
        .output()
    {
        return match output.status.code() {
            Some(0) if !output.stdout.starts_with(b"Z") => "running",
            Some(0 | 1) => "stale",
            _ => "unknown",
        };
    }
    "unknown"
}

fn events(dir: &Path) -> Vec<String> {
    let data = tail(&dir.join("output.jsonl"), 64 * 1024).unwrap_or_default();
    data.split(|b| *b == b'\n')
        .rev()
        .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
        .take(20)
        .map(|event| event.to_string())
        .collect()
}

fn sessions(root: &Path, selected: Option<&str>) -> ProviderSnapshot {
    let mut result = ProviderSnapshot::default();
    if !root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return result;
    }
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let Ok(id) = entry.file_name().into_string() else {
            continue;
        };
        let dir = entry.path();
        let Some(meta) = tail(&dir.join("meta.json"), 16384)
            .and_then(|data| serde_json::from_slice::<Metadata>(&data).ok())
        else {
            continue;
        };
        if !(2..=i32::MAX as u32).contains(&meta.pid) {
            continue;
        }
        if selected == Some(&id) {
            result.events = events(&dir);
        }
        result.sessions.push(Session {
            id,
            status: status(&meta),
            cwd: meta.cwd,
            pid: meta.pid,
        });
    }
    result
        .sessions
        .sort_by(|a, b| (a.status, &a.id).cmp(&(b.status, &b.id)));
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDirGuard;
    use serde_json::json;

    #[test]
    fn quota_accepts_pretty_reports_batches_and_partial_history() {
        let dir = TempDirGuard::new("quota");
        let path = dir.join("history.jsonl");
        assert!(read_quota(&path).is_empty());
        let report = json!({
            "ObservedAt":"2026-01-01T00:00:00Z","Provider":"codex","Binary":"codex.work",
            "Windows":[{"Label":"Daily","PeriodType":"day","RemainingPercent":39.5,
            "ResetsAt":"2026-01-02T00:00:00Z"},
            {"Label":"Bad","PeriodType":"bad","RemainingPercent":101}]
        });
        fs::write(&path, serde_json::to_string_pretty(&report).unwrap()).unwrap();
        let samples = read_quota(&path);
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].remaining, 39.5);
        let batch =
            json!({"ObservedAt":"2026-01-01T01:00:00Z","Results":[{"Status":"error"}, report]});
        fs::write(&path, format!("{report}\ninvalid\n{batch}\n{{")).unwrap();
        let samples = read_quota(&path);
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[1].observed, "2026-01-01T01:00:00Z");
        assert_eq!(samples[1].binary, "codex.work");
    }

    #[test]
    fn discovery_and_selected_log_follow_rotation() {
        let root = TempDirGuard::new("sessions");
        let dir = root.join("worker");
        let log = dir.join("output.jsonl");
        assert!(sessions(&dir, None).sessions.is_empty());
        fs::create_dir(&dir).unwrap();
        let path = dir.join("meta.json");
        fs::write(&path, "{").unwrap();
        assert!(sessions(&root, None).sessions.is_empty());
        let mut meta = json!({"pid":std::process::id(),"cwd":"/work"});
        fs::write(&path, meta.to_string()).unwrap();
        let mut lines = "x".repeat(70000);
        for n in 0..25 {
            lines.push_str(&format!("\n{n}"));
        }
        fs::write(&log, format!("{lines}\n{{")).unwrap();
        let snapshot = sessions(&root, None);
        assert!(snapshot.events.is_empty());
        assert_eq!(snapshot.sessions[0].cwd, "/work");
        #[cfg(unix)]
        assert_eq!(snapshot.sessions[0].status, "running");
        assert!(sessions(&root, Some("../worker")).events.is_empty());
        let recent = sessions(&root, Some("worker")).events;
        assert_eq!(recent.len(), 20);
        assert_eq!(recent[0], "24");
        assert_eq!(recent[19], "5");
        fs::write(log, "{\"type\":\"done\"}\n").unwrap();
        assert_eq!(
            sessions(&root, Some("worker")).events,
            ["{\"type\":\"done\"}"]
        );
        meta["start_ticks"] = json!(u64::MAX);
        fs::write(path, meta.to_string()).unwrap();
        #[cfg(target_os = "linux")]
        assert_eq!(sessions(&root, None).sessions[0].status, "stale");
    }

    #[cfg(unix)]
    #[test]
    fn ignores_linked_session_directories_and_logs() {
        use std::os::unix::fs::symlink;
        let root = TempDirGuard::new("links");
        let dir = root.join("real");
        fs::create_dir(&dir).unwrap();
        let path = dir.join("meta.json");
        fs::write(&path, r#"{"pid":123,"cwd":"test"}"#).unwrap();
        symlink(&dir, root.join("alias")).unwrap();
        symlink(path, dir.join("output.jsonl")).unwrap();
        let snapshot = sessions(&root, Some("real"));
        assert_eq!(snapshot.sessions.len(), 1);
        assert!(snapshot.events.is_empty());
    }
}
