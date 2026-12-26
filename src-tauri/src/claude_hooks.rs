use crate::{
    fsutil::{shell_quote, write_file_if_changed},
    monitoring::state::validate_monitoring_identity,
    worktree::resolve_managed_dir,
};
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) const COCKPIT_HOOK_SCRIPT_RELATIVE_PATH: &str = ".claude/hooks/cockpit-monitor.sh";
pub(crate) const COCKPIT_CLAUDE_SETTINGS_RELATIVE_PATH: &str = ".claude/settings.json";
pub(crate) const COCKPIT_HOOK_SOURCE: &str = "claude_hook";

pub(crate) struct ClaudeHookSpec {
    pub(crate) event_name: &'static str,
    pub(crate) matcher: Option<&'static str>,
    pub(crate) state: &'static str,
}

pub(crate) const CLAUDE_HOOK_SPECS: [ClaudeHookSpec; 7] = [
    ClaudeHookSpec {
        event_name: "SessionStart",
        matcher: Some("startup|resume|clear"),
        state: "human_turn",
    },
    ClaudeHookSpec {
        event_name: "UserPromptSubmit",
        matcher: None,
        state: "tool_running",
    },
    ClaudeHookSpec {
        event_name: "Stop",
        matcher: None,
        state: "human_turn",
    },
    ClaudeHookSpec {
        event_name: "PreToolUse",
        matcher: None,
        state: "tool_running",
    },
    ClaudeHookSpec {
        event_name: "PostToolUse",
        matcher: None,
        state: "tool_running",
    },
    ClaudeHookSpec {
        event_name: "TaskCompleted",
        matcher: None,
        state: "done",
    },
    ClaudeHookSpec {
        event_name: "PostToolUseFailure",
        matcher: None,
        state: "failed",
    },
];

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClaudeWorktreeHooksRequest {
    pub(crate) worktree_dir: String,
    pub(crate) task_id: String,
    pub(crate) member: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClaudeWorktreeHooksResponse {
    pub(crate) settings_path: String,
    pub(crate) hook_script_path: String,
    pub(crate) log_file_path: String,
}

pub(crate) fn validate_monitoring_token(value: &str, field: &str) -> Result<String, String> {
    crate::cockpit::validate_identifier(value, field)
}

pub(crate) fn monitor_script_path(worktree_dir: &Path) -> PathBuf {
    worktree_dir.join(COCKPIT_HOOK_SCRIPT_RELATIVE_PATH)
}

pub(crate) fn claude_settings_path(worktree_dir: &Path) -> PathBuf {
    worktree_dir.join(COCKPIT_CLAUDE_SETTINGS_RELATIVE_PATH)
}

pub(crate) fn claude_log_file_path(cockpit_root: &Path, task_id: &str) -> PathBuf {
    cockpit_root
        .join("logs")
        .join("codex")
        .join(task_id)
        .join("claude-hooks.jsonl")
}

pub(crate) fn claude_hook_script_body() -> String {
    format!(
        r#"#!/bin/sh
set -eu
if [ "$#" -lt 5 ]; then
  exit 1
fi
log_file="$1"
task_id="${{COCKPIT_TASK_ID:-$2}}"
member="${{COCKPIT_MEMBER:-$3}}"
state="$4"
hook_event="$5"
if [ -z "$log_file" ] || [ -z "$task_id" ] || [ -z "$member" ] || [ -z "$state" ] || [ -z "$hook_event" ]; then
  exit 1
fi
for token in "$task_id" "$member" "$state" "$hook_event"; do
  case "$token" in
    *[!A-Za-z0-9._-]*)
      exit 1
      ;;
  esac
done
mkdir -p "$(dirname "$log_file")"
if [ ! -t 0 ]; then
  cat >/dev/null || true
fi
timestamp="$(date +%s 2>/dev/null || true)"
case "$timestamp" in
  ''|*[!0-9]*)
    exit 1
    ;;
esac
printf '{{"source":"{}","task_id":"%s","member":"%s","state":"%s","hook_event":"%s","timestamp":%s}}\n' \
  "$task_id" "$member" "$state" "$hook_event" "$timestamp" >> "$log_file"
"#,
        COCKPIT_HOOK_SOURCE
    )
}

pub(crate) fn command_for_hook(
    script_path: &Path,
    log_file_path: &Path,
    task_id: &str,
    member: &str,
    spec: &ClaudeHookSpec,
) -> String {
    format!(
        "{} {} {} {} {}",
        shell_quote(script_path.to_string_lossy().as_ref()),
        shell_quote(log_file_path.to_string_lossy().as_ref()),
        shell_quote(task_id),
        shell_quote(member),
        shell_quote(spec.state),
    ) + &format!(" {}", shell_quote(spec.event_name))
}

pub(crate) fn is_cockpit_hook_entry(value: &serde_json::Value) -> bool {
    value
        .get("hooks")
        .and_then(|raw| raw.as_array())
        .map(|hooks| {
            hooks.iter().any(|hook| {
                let hook_type = hook.get("type").and_then(|v| v.as_str());
                let command = hook.get("command").and_then(|v| v.as_str());
                hook_type == Some("command")
                    && command
                        .map(|cmd| cmd.contains(COCKPIT_HOOK_SCRIPT_RELATIVE_PATH))
                        .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

pub(crate) fn upsert_claude_settings(
    settings_path: &Path,
    script_path: &Path,
    log_file_path: &Path,
    task_id: &str,
    member: &str,
) -> Result<(), String> {
    let existing = if settings_path.exists() {
        let bytes = fs::read(settings_path)
            .map_err(|e| format!("read settings failed for {}: {e}", settings_path.display()))?;
        serde_json::from_slice::<serde_json::Value>(&bytes)
            .map_err(|e| format!("parse settings failed for {}: {e}", settings_path.display()))?
    } else {
        serde_json::json!({})
    };

    let root = existing
        .as_object()
        .cloned()
        .ok_or_else(|| format!("{} must be a JSON object", settings_path.display()))?;
    let mut root = serde_json::Map::from_iter(root);
    let hooks = root
        .entry("hooks".to_string())
        .or_insert_with(|| serde_json::json!({}));
    let hooks_obj = hooks
        .as_object_mut()
        .ok_or_else(|| format!("{} hooks must be an object", settings_path.display()))?;

    for spec in CLAUDE_HOOK_SPECS {
        let entry = hooks_obj
            .entry(spec.event_name.to_string())
            .or_insert_with(|| serde_json::json!([]));
        let events = entry.as_array_mut().ok_or_else(|| {
            format!(
                "{} hooks.{} must be an array",
                settings_path.display(),
                spec.event_name
            )
        })?;
        events.retain(|item| !is_cockpit_hook_entry(item));
        let mut hook_entry = serde_json::json!({
            "hooks": [
                {
                    "type": "command",
                    "command": command_for_hook(script_path, log_file_path, task_id, member, &spec),
                }
            ]
        });
        if let Some(matcher) = spec.matcher {
            hook_entry["matcher"] = matcher.into();
        }
        events.push(hook_entry);
    }

    let body = serde_json::to_vec_pretty(&serde_json::Value::Object(root))
        .map_err(|e| format!("serialize settings failed: {e}"))?;
    let mut body_with_newline = body;
    body_with_newline.push(b'\n');
    write_file_if_changed(settings_path, &body_with_newline)
}

pub(crate) fn ensure_claude_worktree_hooks(
    worktree_dir: &Path,
    task_id: &str,
    member: &str,
    cockpit_root: &Path,
) -> Result<ClaudeWorktreeHooksResponse, String> {
    validate_monitoring_identity(task_id, member)?;
    let task_id = validate_monitoring_token(task_id, "task_id")?;
    let member = validate_monitoring_token(member, "member")?;
    resolve_managed_dir(worktree_dir, cockpit_root)?;

    let script_path = monitor_script_path(worktree_dir);
    let settings_path = claude_settings_path(worktree_dir);
    let log_file_path = claude_log_file_path(cockpit_root, &task_id);

    write_file_if_changed(&script_path, claude_hook_script_body().as_bytes())?;
    #[cfg(unix)]
    {
        fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("chmod failed for {}: {e}", script_path.display()))?;
    }
    upsert_claude_settings(
        &settings_path,
        &script_path,
        &log_file_path,
        &task_id,
        &member,
    )?;

    Ok(ClaudeWorktreeHooksResponse {
        settings_path: settings_path.to_string_lossy().to_string(),
        hook_script_path: script_path.to_string_lossy().to_string(),
        log_file_path: log_file_path.to_string_lossy().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDirGuard;
    use std::process::Command;

    #[test]
    fn monitoring_tokens_reject_leading_dots() {
        for token in [".", "..", " .hidden ", "..task", "../escape"] {
            assert!(
                validate_monitoring_token(token, "task_id").is_err(),
                "{token}"
            );
        }
        assert_eq!(
            validate_monitoring_token(" task.1 ", "task_id").unwrap(),
            "task.1"
        );
    }

    #[cfg(unix)]
    #[test]
    fn worktree_hooks_reject_outside_paths_and_script_rejects_bad_tokens() {
        let root = TempDirGuard::new("p03-hook-boundary");
        let outside = TempDirGuard::new("p03-hook-outside");
        let inside = root.join(".wt/con-105");
        fs::create_dir_all(&inside).unwrap();

        let err_abs =
            ensure_claude_worktree_hooks(&outside, "CON-105", "MemberA", &root).unwrap_err();
        assert!(err_abs.contains("outside managed repository"), "{err_abs}");
        assert!(!outside.join(".claude").exists());

        let traversal = root.join("..").join(outside.file_name().unwrap());
        let err_rel =
            ensure_claude_worktree_hooks(&traversal, "CON-105", "MemberA", &root).unwrap_err();
        assert!(err_rel.contains("outside managed repository"), "{err_rel}");

        let symlink_escape = root.join(".wt/escape");
        std::os::unix::fs::symlink(&outside, &symlink_escape).unwrap();
        let err_sym =
            ensure_claude_worktree_hooks(&symlink_escape, "CON-105", "MemberA", &root).unwrap_err();
        assert!(err_sym.contains("outside managed repository"), "{err_sym}");

        let ok_res = ensure_claude_worktree_hooks(&inside, "CON-105", "MemberA", &root).unwrap();
        let log_file = root.join("logs/codex/CON-105/claude-hooks.jsonl");

        let bad_run = Command::new("sh")
            .arg(&ok_res.hook_script_path)
            .arg(&log_file)
            .arg("CON-105\",\"injected\":1")
            .arg("MemberA")
            .arg("human_turn")
            .arg("Stop")
            .output()
            .unwrap();
        assert!(!bad_run.status.success());
        assert!(!log_file.exists());

        let good_run = Command::new("sh")
            .arg(&ok_res.hook_script_path)
            .arg(&log_file)
            .arg("CON-105")
            .arg("MemberA")
            .arg("human_turn")
            .arg("Stop")
            .output()
            .unwrap();
        assert!(good_run.status.success());
        let logged = fs::read_to_string(&log_file).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(logged.trim()).unwrap();
        assert_eq!(parsed["task_id"], "CON-105");
        assert_eq!(parsed["member"], "MemberA");
        assert_eq!(parsed["hook_event"], "Stop");
    }

    #[cfg(unix)]
    #[test]
    fn hook_script_reports_the_identity_of_the_running_terminal() {
        let root = TempDirGuard::new("hook-identity");
        let hooks = ensure_claude_worktree_hooks(&root, "CON-1", "MemberA", &root).unwrap();
        let log_file = root.join("events.jsonl");
        let status = Command::new("sh")
            .arg(&hooks.hook_script_path)
            .arg(&log_file)
            .args(["CON-1", "MemberA", "human_turn", "Stop"])
            .env("COCKPIT_TASK_ID", "CON-2")
            .env("COCKPIT_MEMBER", "MemberB")
            .stdin(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        let event: serde_json::Value =
            serde_json::from_str(fs::read_to_string(&log_file).unwrap().trim()).unwrap();
        assert_eq!(event["task_id"], "CON-2");
        assert_eq!(event["member"], "MemberB");
    }

    #[test]
    fn worktree_hooks_write_project_local_settings_only() {
        let root = TempDirGuard::new("con76-worktree");
        let worktree = root.join(".wt/con-76");
        fs::create_dir_all(&worktree).unwrap();

        let response = ensure_claude_worktree_hooks(&worktree, "CON-76", "MemberA", &root).unwrap();
        let settings_path = worktree.join(".claude/settings.json");
        let script_path = worktree.join(".claude/hooks/cockpit-monitor.sh");

        assert_eq!(response.settings_path, settings_path.to_string_lossy());
        assert_eq!(response.hook_script_path, script_path.to_string_lossy());
        assert!(settings_path.exists());
        assert!(script_path.exists());
        assert_eq!(
            response.log_file_path,
            root.join("logs/codex/CON-76/claude-hooks.jsonl")
                .to_string_lossy()
        );
        assert!(!root.join(".claude/settings.json").exists());
    }

    #[test]
    fn worktree_hooks_preserve_existing_non_cockpit_hooks() {
        let root = TempDirGuard::new("con76-settings");
        let worktree = root.join(".wt/con-76-existing");
        fs::create_dir_all(worktree.join(".claude")).unwrap();
        let settings_path = worktree.join(".claude/settings.json");
        fs::write(
            &settings_path,
            r#"{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "echo keep-me"
          }
        ]
      }
    ]
  }
}"#,
        )
        .unwrap();

        ensure_claude_worktree_hooks(&worktree, "CON-76", "MemberA", &root).unwrap();
        let parsed: serde_json::Value =
            serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();

        let stop_hooks = parsed
            .get("hooks")
            .and_then(|v| v.get("Stop"))
            .and_then(|v| v.as_array())
            .unwrap();
        assert!(
            stop_hooks.iter().any(|entry| {
                entry
                    .get("hooks")
                    .and_then(|v| v.as_array())
                    .map(|hooks| {
                        hooks.iter().any(|hook| {
                            hook.get("command").and_then(|v| v.as_str()) == Some("echo keep-me")
                        })
                    })
                    .unwrap_or(false)
            }),
            "existing non-cockpit hook must be preserved"
        );
        assert!(
            stop_hooks.iter().any(is_cockpit_hook_entry),
            "cockpit hook must be present"
        );
    }
}
