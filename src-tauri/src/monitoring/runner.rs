use super::{
    log::log_monitoring_runner_event,
    parse::build_runner_event,
    state::{HookLifecycleEvent, LifecycleIngestResponse, MonitoringState},
};
use crate::{
    fsutil::{lock_unpoisoned, now_millis, write_file_atomic},
    pty::PtyManager,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone, Default)]
pub(crate) struct MonitoringManager {
    pub(crate) state: Arc<Mutex<MonitoringState>>,
    pub(crate) runner_started: Arc<AtomicBool>,
    pub(crate) stop_requested: Arc<AtomicBool>,
}

pub(crate) const RUNNER_MAX_READ_BYTES_PER_FILE: u64 = 4 * 1024 * 1024;
pub(crate) const RUNNER_MAX_PENDING_LINE_BYTES: usize = 1024 * 1024;

#[derive(Default)]
pub(crate) struct MonitoringRunnerCursor {
    pub(crate) offsets: HashMap<String, u64>,
    pub(crate) pending: HashMap<String, Vec<u8>>,
    pub(crate) history_skipped: bool,
}

impl MonitoringRunnerCursor {
    /// Pending bytes live only in memory, so a restart has to read them again.
    fn resume_offsets(&self) -> HashMap<String, u64> {
        self.offsets
            .iter()
            .map(|(key, offset)| {
                let pending = self.pending.get(key).map_or(0, Vec::len);
                (key.clone(), offset.saturating_sub(pending as u64))
            })
            .collect()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct MonitoringRunnerOffsets {
    pub(crate) files: HashMap<String, u64>,
}

pub(crate) fn collect_codex_log_files(root: &Path, out: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_codex_log_files(&path, out);
            continue;
        }
        if !path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("jsonl"))
            .unwrap_or(false)
        {
            continue;
        }
        out.push(path);
    }
}

pub(crate) fn read_runner_offsets(path: &Path) -> MonitoringRunnerOffsets {
    if let Ok(bytes) = fs::read(path) {
        if let Ok(offsets) = serde_json::from_slice::<MonitoringRunnerOffsets>(&bytes) {
            return offsets;
        }
    }
    MonitoringRunnerOffsets::default()
}

pub(crate) fn write_runner_offsets(
    path: &Path,
    offsets: &MonitoringRunnerOffsets,
) -> Result<(), String> {
    let body = serde_json::to_vec_pretty(offsets)
        .map_err(|e| format!("serialize runner offsets failed: {e}"))?;
    write_file_atomic(path, &body).map_err(|e| format!("write runner offsets failed: {e}"))
}

pub(crate) fn retry_delay_ms(attempt: u32) -> u64 {
    let capped = attempt.min(6);
    500 * (1_u64 << capped)
}

pub(crate) fn monitoring_input_dir(cockpit_root: &Path) -> PathBuf {
    std::env::var("COCKPIT_MONITORING_INPUT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| cockpit_root.join("logs/codex"))
}

pub(crate) fn monitoring_offsets_file(cockpit_root: &Path) -> PathBuf {
    std::env::var("COCKPIT_MONITORING_OFFSETS_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| cockpit_root.join("logs/monitoring/runner-offsets.json"))
}

fn is_enabled_flag(value: Option<&str>) -> bool {
    value.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

fn monitoring_ignore_logs_dir() -> bool {
    is_enabled_flag(
        std::env::var("COCKPIT_MONITORING_IGNORE_LOGS_DIR")
            .ok()
            .as_deref(),
    )
}

impl MonitoringManager {
    pub(crate) fn request_stop(&self) {
        self.stop_requested.store(true, Ordering::Relaxed);
    }

    pub(crate) fn start_runner_if_needed(&self, app: &AppHandle, cockpit_root: &Path) {
        if self.stop_requested.load(Ordering::Relaxed)
            || self.runner_started.swap(true, Ordering::Relaxed)
        {
            return;
        }
        if monitoring_ignore_logs_dir() {
            log_monitoring_runner_event(serde_json::json!({
                "event": "runner_disabled",
                "reason": "COCKPIT_MONITORING_IGNORE_LOGS_DIR=true",
            }));
            return;
        }
        let manager = self.clone();
        let app = app.clone();
        let cockpit_root = cockpit_root.to_path_buf();
        thread::spawn(move || {
            manager.run_runner_loop(app, &cockpit_root);
        });
    }

    pub(crate) fn sleep_unless_stopped(&self, total_ms: u64) -> bool {
        let step_ms = 100_u64;
        let mut elapsed = 0_u64;
        while elapsed < total_ms {
            if self.stop_requested.load(Ordering::Relaxed) {
                return false;
            }
            let slice = (total_ms - elapsed).min(step_ms);
            thread::sleep(Duration::from_millis(slice));
            elapsed = elapsed.saturating_add(slice);
        }
        !self.stop_requested.load(Ordering::Relaxed)
    }

    pub(crate) fn run_runner_loop(&self, app: AppHandle, cockpit_root: &Path) {
        let input_dir = monitoring_input_dir(cockpit_root);
        let offsets_path = monitoring_offsets_file(cockpit_root);
        let persisted = read_runner_offsets(&offsets_path);
        let mut cursor = MonitoringRunnerCursor {
            offsets: persisted.files,
            ..MonitoringRunnerCursor::default()
        };

        log_monitoring_runner_event(serde_json::json!({
            "event": "runner_started",
            "cockpit_root": cockpit_root.to_string_lossy(),
            "input_dir": input_dir.to_string_lossy(),
            "offsets_path": offsets_path.to_string_lossy(),
        }));

        let mut attempt: u32 = 0;
        while !self.stop_requested.load(Ordering::Relaxed) {
            match self.run_runner_cycle(&app, &input_dir, &offsets_path, &mut cursor) {
                Ok(processed) => {
                    if attempt > 0 {
                        log_monitoring_runner_event(serde_json::json!({
                            "event": "runner_recovered",
                            "attempt": attempt,
                            "processed_events": processed,
                        }));
                    }
                    attempt = 0;
                }
                Err(error) => {
                    attempt = attempt.saturating_add(1);
                    let delay_ms = retry_delay_ms(attempt);
                    log_monitoring_runner_event(serde_json::json!({
                        "event": "runner_retry",
                        "attempt": attempt,
                        "delay_ms": delay_ms,
                        "error": error,
                    }));
                    if !self.sleep_unless_stopped(delay_ms) {
                        break;
                    }
                    continue;
                }
            }
            if !self.sleep_unless_stopped(1000) {
                break;
            }
        }
    }

    pub(crate) fn run_runner_cycle(
        &self,
        app: &AppHandle,
        input_dir: &Path,
        offsets_path: &Path,
        cursor: &mut MonitoringRunnerCursor,
    ) -> Result<usize, String> {
        self.run_runner_cycle_with_emit(
            input_dir,
            offsets_path,
            cursor,
            |lifecycle| {
                let _ = app.emit("monitoring-lifecycle", lifecycle);
            },
            |hook| {
                app.state::<PtyManager>()
                    .apply_hook(&hook.task_id, &hook.member, hook.hook_event);
                let _ = app.emit("monitoring-hook", hook);
            },
        )
    }

    pub(crate) fn run_runner_cycle_with_emit(
        &self,
        input_dir: &Path,
        offsets_path: &Path,
        cursor: &mut MonitoringRunnerCursor,
        mut emit_lifecycle: impl FnMut(&LifecycleIngestResponse),
        mut emit_hook: impl FnMut(&HookLifecycleEvent),
    ) -> Result<usize, String> {
        let mut files = Vec::new();
        collect_codex_log_files(input_dir, &mut files);
        files.sort();

        let existing_keys: HashSet<String> = files
            .iter()
            .map(|file| file.to_string_lossy().to_string())
            .collect();
        cursor.offsets.retain(|key, _| existing_keys.contains(key));
        cursor.pending.retain(|key, _| existing_keys.contains(key));

        let mut processed_events = 0_usize;
        for file in files {
            let key = file.to_string_lossy().to_string();
            let metadata = match fs::metadata(&file) {
                Ok(meta) => meta,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    cursor.offsets.remove(&key);
                    cursor.pending.remove(&key);
                    log_monitoring_runner_event(serde_json::json!({
                        "event": "runner_file_missing",
                        "file": key,
                    }));
                    continue;
                }
                Err(error) => {
                    return Err(format!("metadata failed for {}: {error}", file.display()));
                }
            };

            // Only the first cycle skips existing contents; a file that appears later is all new.
            if !cursor.offsets.contains_key(&key) && !cursor.history_skipped {
                cursor.pending.remove(&key);
                cursor.offsets.insert(key.clone(), metadata.len());
                log_monitoring_runner_event(serde_json::json!({
                    "event": "runner_file_seeded",
                    "file": key,
                    "offset": metadata.len(),
                }));
                continue;
            }

            let mut previous_offset = *cursor.offsets.get(&key).unwrap_or(&0);
            if previous_offset > metadata.len() {
                previous_offset = 0;
                cursor.pending.remove(&key);
                log_monitoring_runner_event(serde_json::json!({
                    "event": "runner_file_truncated",
                    "file": key,
                }));
            }

            let mut file_handle = match File::open(&file) {
                Ok(handle) => handle,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    cursor.offsets.remove(&key);
                    cursor.pending.remove(&key);
                    log_monitoring_runner_event(serde_json::json!({
                        "event": "runner_file_missing",
                        "file": key,
                    }));
                    continue;
                }
                Err(error) => {
                    return Err(format!("open failed for {}: {error}", file.display()));
                }
            };
            file_handle
                .seek(SeekFrom::Start(previous_offset))
                .map_err(|e| format!("seek failed for {}: {e}", file.display()))?;

            let mut bytes = Vec::new();
            file_handle
                .take(RUNNER_MAX_READ_BYTES_PER_FILE)
                .read_to_end(&mut bytes)
                .map_err(|e| format!("read failed for {}: {e}", file.display()))?;

            let next_offset = previous_offset.saturating_add(bytes.len() as u64);
            let mut buffer = cursor.pending.remove(&key).unwrap_or_default();
            let pending_len = buffer.len();
            let buffer_base_offset = previous_offset.saturating_sub(pending_len as u64);
            buffer.extend(bytes);

            let mut start = 0_usize;
            for (idx, byte) in buffer.iter().enumerate() {
                if *byte != b'\n' {
                    continue;
                }
                let raw_slice = &buffer[start..idx];
                let line_offset = buffer_base_offset + start as u64;
                start = idx + 1;

                let Ok(raw_line) = std::str::from_utf8(raw_slice) else {
                    log_monitoring_runner_event(serde_json::json!({
                        "event": "runner_line_skipped",
                        "reason": "invalid_utf8",
                        "file": key,
                        "offset": line_offset,
                    }));
                    continue;
                };
                let line = raw_line.trim_end_matches('\r');
                if line.trim().is_empty() {
                    continue;
                }
                let parsed_event = match build_runner_event(&file, line_offset, line) {
                    Ok(event) => event,
                    Err(error) => {
                        log_monitoring_runner_event(serde_json::json!({
                            "event": "runner_line_skipped",
                            "reason": "parse_error",
                            "file": key,
                            "offset": line_offset,
                            "error": error,
                        }));
                        continue;
                    }
                };
                if let Some(event) = parsed_event {
                    let now = now_millis();
                    let (response, hook_payload) = {
                        let mut state = lock_unpoisoned(&self.state);
                        state.ingest_runner_event(event, now)
                    };
                    emit_lifecycle(&response);
                    if let Some(hook_payload) = hook_payload {
                        emit_hook(&hook_payload);
                    }
                    processed_events = processed_events.saturating_add(1);
                }
            }

            if start < buffer.len() {
                let remaining = &buffer[start..];
                if remaining.len() <= RUNNER_MAX_PENDING_LINE_BYTES {
                    cursor.pending.insert(key.clone(), remaining.to_vec());
                } else {
                    log_monitoring_runner_event(serde_json::json!({
                        "event": "runner_line_skipped",
                        "reason": "pending_line_too_long",
                        "file": key,
                        "bytes": remaining.len(),
                    }));
                }
            }
            cursor.offsets.insert(key, next_offset);
        }

        cursor.history_skipped = true;
        write_runner_offsets(
            offsets_path,
            &MonitoringRunnerOffsets {
                files: cursor.resume_offsets(),
            },
        )?;
        Ok(processed_events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        monitoring::state::{HookLifecycleEventKind, TaskLifecycleState},
        test_support::TempDirGuard,
    };
    use std::{fs::OpenOptions, io::Write};

    #[test]
    fn runner_offsets_roundtrip() {
        let root = TempDirGuard::new("con90-offsets");
        let path = root.join("logs/monitoring/runner-offsets.json");
        let mut files = HashMap::new();
        files.insert("/tmp/a.jsonl".to_string(), 123_u64);
        write_runner_offsets(
            &path,
            &MonitoringRunnerOffsets {
                files: files.clone(),
            },
        )
        .unwrap();
        let loaded = read_runner_offsets(&path);
        assert_eq!(loaded.files, files);
    }

    #[test]
    fn runner_collects_codex_jsonl_files() {
        let root = TempDirGuard::new("con90-collect");
        let target = root.join("a/logs/codex/CON-90");
        fs::create_dir_all(&target).unwrap();
        let file = target.join("20260307-000001.jsonl");
        let mut handle = File::create(&file).unwrap();
        writeln!(handle, "{{\"type\":\"sent\"}}").unwrap();

        let mut files = Vec::new();
        collect_codex_log_files(&root, &mut files);
        assert!(files.iter().any(|p| p == &file));
    }

    #[test]
    fn run_runner_cycle_seeds_recovers_from_poison_pill_tracks_split_lines_and_prunes_deleted() {
        let root = TempDirGuard::new("p04-runner-cycle");
        let input_dir = root.join("logs/codex");
        let task_a_dir = input_dir.join("CON-201");
        let task_b_dir = input_dir.join("CON-202");
        fs::create_dir_all(&task_a_dir).unwrap();
        fs::create_dir_all(&task_b_dir).unwrap();
        let offsets_path = root.join("logs/monitoring/runner-offsets.json");

        let file_a = task_a_dir.join("session.jsonl");
        let file_b = task_b_dir.join("session.jsonl");
        // Pre-existing historical Done line must be seeded and ignored on first sight.
        fs::write(
            &file_a,
            r#"{"task_id":"CON-201","member":"MemberA","state":"done"}"#.to_string() + "\n",
        )
        .unwrap();
        let seeded_len = fs::metadata(&file_a).unwrap().len();
        fs::write(&file_b, "").unwrap();

        let manager = MonitoringManager::default();
        let mut cursor = MonitoringRunnerCursor::default();
        let mut lifecycles = Vec::new();
        let mut hooks = Vec::new();

        // Cycle 1: seed both files
        let c1 = manager
            .run_runner_cycle_with_emit(
                &input_dir,
                &offsets_path,
                &mut cursor,
                |e| lifecycles.push((e.task_id.clone(), e.current_state, e.event_key.clone())),
                |h| hooks.push((h.task_id.clone(), h.hook_event)),
            )
            .unwrap();
        assert_eq!(c1, 0);
        assert!(lifecycles.is_empty());

        // Cycle 2: append broken JSON + invalid UTF-8 + first half of a split CRLF line to file_a,
        // and a valid event to file_b (proving poison pill in file_a does not block file_b).
        let split_line_part1 =
            b"{\"source\":\"claude_hook\",\"task_id\":\"CON-201\",\"member\":\"MemberA\",";
        let split_line_part2 = b"\"state\":\"tool_running\",\"hook_event\":\"PreToolUse\"}\r\n";
        let broken_prefix = b"{malformed_json\n\xff\xfe\n";
        {
            let mut f = OpenOptions::new().append(true).open(&file_a).unwrap();
            f.write_all(broken_prefix).unwrap();
            f.write_all(split_line_part1).unwrap();
        }
        {
            let mut f = OpenOptions::new().append(true).open(&file_b).unwrap();
            writeln!(
                f,
                r#"{{"task_id":"CON-202","member":"MemberB","state":"ack"}}"#
            )
            .unwrap();
        }

        let c2 = manager
            .run_runner_cycle_with_emit(
                &input_dir,
                &offsets_path,
                &mut cursor,
                |e| lifecycles.push((e.task_id.clone(), e.current_state, e.event_key.clone())),
                |h| hooks.push((h.task_id.clone(), h.hook_event)),
            )
            .unwrap();
        assert_eq!(c2, 1);
        assert_eq!(lifecycles.len(), 1);
        assert_eq!(lifecycles[0].0, "CON-202");
        assert_eq!(lifecycles[0].1, TaskLifecycleState::Ack);

        // Cycle 3: flush part 2 of the split line in file_a and verify exact line-start offset!
        {
            let mut f = OpenOptions::new().append(true).open(&file_a).unwrap();
            f.write_all(split_line_part2).unwrap();
        }
        let expected_split_offset = seeded_len + broken_prefix.len() as u64;
        let c3 = manager
            .run_runner_cycle_with_emit(
                &input_dir,
                &offsets_path,
                &mut cursor,
                |e| lifecycles.push((e.task_id.clone(), e.current_state, e.event_key.clone())),
                |h| hooks.push((h.task_id.clone(), h.hook_event)),
            )
            .unwrap();
        assert_eq!(c3, 1);
        assert_eq!(lifecycles.len(), 2);
        assert_eq!(lifecycles[1].0, "CON-201");
        assert_eq!(lifecycles[1].1, TaskLifecycleState::InProgress);
        assert_eq!(
            lifecycles[1].2,
            format!("{}:{expected_split_offset}", file_a.to_string_lossy())
        );
        assert_eq!(
            hooks,
            vec![("CON-201".to_string(), HookLifecycleEventKind::ToolRunning)]
        );

        // Cycle 4: truncate file_a and write Stop hook; remove file_b and verify offset pruning!
        fs::write(
            &file_a,
            r#"{"source":"claude_hook","task_id":"CON-201","member":"MemberA","state":"human_turn","hook_event":"Stop"}"#.to_string()
                + "\n",
        )
        .unwrap();
        let file_b_key = file_b.to_string_lossy().to_string();
        assert!(cursor.offsets.contains_key(&file_b_key));
        fs::remove_file(&file_b).unwrap();

        let c4 = manager
            .run_runner_cycle_with_emit(
                &input_dir,
                &offsets_path,
                &mut cursor,
                |e| lifecycles.push((e.task_id.clone(), e.current_state, e.event_key.clone())),
                |h| hooks.push((h.task_id.clone(), h.hook_event)),
            )
            .unwrap();
        assert_eq!(c4, 1);
        assert!(!cursor.offsets.contains_key(&file_b_key));
        assert_eq!(
            hooks.last(),
            Some(&("CON-201".to_string(), HookLifecycleEventKind::InputWait))
        );
    }

    #[test]
    fn runner_reads_files_created_after_startup_from_the_beginning() {
        let root = TempDirGuard::new("runner-new-file");
        let input_dir = root.join("logs/codex");
        let offsets_path = root.join("logs/monitoring/runner-offsets.json");
        let manager = MonitoringManager::default();
        let mut cursor = MonitoringRunnerCursor::default();
        let mut cycle = || {
            manager
                .run_runner_cycle_with_emit(&input_dir, &offsets_path, &mut cursor, |_| {}, |_| {})
                .unwrap()
        };
        assert_eq!(cycle(), 0);
        fs::create_dir_all(input_dir.join("CON-1")).unwrap();
        fs::write(
            input_dir.join("CON-1/new.jsonl"),
            "{\"member\":\"MemberA\",\"state\":\"sent\"}\n",
        )
        .unwrap();
        assert_eq!(cycle(), 1);
        assert_eq!(cycle(), 0);
    }

    fn run_after_restart(input_dir: &Path, offsets_path: &Path) -> usize {
        let mut cursor = MonitoringRunnerCursor {
            offsets: read_runner_offsets(offsets_path).files,
            ..MonitoringRunnerCursor::default()
        };
        MonitoringManager::default()
            .run_runner_cycle_with_emit(input_dir, offsets_path, &mut cursor, |_| {}, |_| {})
            .unwrap()
    }

    #[test]
    fn restart_resumes_at_the_start_of_a_partially_read_line() {
        let padding = "x".repeat(1000);
        let line =
            format!("{{\"member\":\"MemberA\",\"state\":\"sent\",\"text\":\"{padding}\"}}\n");
        let backlog_lines = RUNNER_MAX_READ_BYTES_PER_FILE as usize / line.len() + 1;
        let backlog = line.repeat(backlog_lines);
        for (first_write, second_write, total) in [
            (&line[..10], &line[10..], 1),
            (backlog.as_str(), "", backlog_lines),
        ] {
            let root = TempDirGuard::new("runner-restart");
            let input_dir = root.join("logs/codex");
            let offsets_path = root.join("logs/monitoring/runner-offsets.json");
            let file = input_dir.join("CON-1/session.jsonl");
            fs::create_dir_all(input_dir.join("CON-1")).unwrap();
            fs::write(&file, "").unwrap();
            assert_eq!(run_after_restart(&input_dir, &offsets_path), 0);

            let mut handle = OpenOptions::new().append(true).open(&file).unwrap();
            handle.write_all(first_write.as_bytes()).unwrap();
            let before_restart = run_after_restart(&input_dir, &offsets_path);
            assert_eq!(before_restart, total - 1);
            handle.write_all(second_write.as_bytes()).unwrap();
            assert_eq!(run_after_restart(&input_dir, &offsets_path), 1);
            assert_eq!(run_after_restart(&input_dir, &offsets_path), 0);
        }
    }

    #[test]
    fn restart_does_not_reread_a_discarded_long_line() {
        let root = TempDirGuard::new("runner-long-line");
        let input_dir = root.join("logs/codex");
        let offsets_path = root.join("logs/monitoring/runner-offsets.json");
        let file = input_dir.join("session.jsonl");
        fs::create_dir_all(&input_dir).unwrap();
        fs::write(&file, "").unwrap();
        run_after_restart(&input_dir, &offsets_path);

        let long_line = vec![b'x'; RUNNER_MAX_PENDING_LINE_BYTES + 1];
        fs::write(&file, &long_line).unwrap();
        assert_eq!(run_after_restart(&input_dir, &offsets_path), 0);
        assert_eq!(
            read_runner_offsets(&offsets_path).files[&file.to_string_lossy().to_string()],
            long_line.len() as u64
        );
    }

    #[test]
    fn runner_is_only_disabled_by_an_explicit_flag() {
        assert!(!is_enabled_flag(None));
        for value in ["", "0", "false", "off"] {
            assert!(!is_enabled_flag(Some(value)), "{value}");
        }
        for value in ["1", "true", " YES ", "on"] {
            assert!(is_enabled_flag(Some(value)), "{value}");
        }
    }
}
