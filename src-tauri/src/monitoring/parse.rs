use super::{
    log::log_monitoring_runner_event,
    state::{HookLifecycleEventKind, LifecycleIngestRequest, TaskLifecycleState},
};
use crate::claude_hooks::COCKPIT_HOOK_SOURCE;
use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Clone)]
pub(crate) struct MonitoringRunnerEvent {
    pub(crate) request: LifecycleIngestRequest,
    pub(crate) hook_event: Option<HookLifecycleEventEnvelope>,
}

#[derive(Debug, Clone)]
pub(crate) struct HookLifecycleEventEnvelope {
    pub(crate) kind: HookLifecycleEventKind,
    pub(crate) raw_hook_event: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MonitoringRunnerIgnoreReason {
    NonLifecyclePayload,
    MissingTaskId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MonitoringRunnerParseError {
    InvalidJson(String),
}

impl std::fmt::Display for MonitoringRunnerParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidJson(message) => write!(f, "invalid runner event json: {message}"),
        }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct CodexEventEnvelope {
    #[serde(rename = "type")]
    pub(crate) event_type: String,
    #[serde(default)]
    pub(crate) item: Option<CodexEventItem>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CodexEventItem {
    #[serde(rename = "type")]
    pub(crate) item_type: String,
    #[serde(default)]
    pub(crate) text: Option<String>,
}

pub(crate) fn monitoring_member_fallback() -> String {
    std::env::var("COCKPIT_MONITORING_MEMBER").unwrap_or_else(|_| "MemberA".to_string())
}

pub(crate) fn normalize_lifecycle_state(value: &str) -> Option<TaskLifecycleState> {
    match value.trim().to_ascii_lowercase().as_str() {
        "sent" | "queued" => Some(TaskLifecycleState::Sent),
        "ack" | "acknowledged" | "sessionstart" | "stop" | "waiting" | "human_turn"
        | "human-turn" => Some(TaskLifecycleState::Ack),
        "in_progress" | "in-progress" | "running" | "executing" | "userpromptsubmit"
        | "pretooluse" | "posttooluse" | "tool_running" | "tool-running" => {
            Some(TaskLifecycleState::InProgress)
        }
        "done" | "completed" | "complete" | "finished" | "success" | "succeeded"
        | "taskcompleted" => Some(TaskLifecycleState::Done),
        "failed" | "error" | "posttoolusefailure" => Some(TaskLifecycleState::Failed),
        _ => None,
    }
}

pub(crate) fn tokenize_report_words(text: &str) -> Vec<String> {
    text.to_ascii_lowercase()
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))
        .filter(|token| !token.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

pub(crate) fn classify_leading_report_tokens(tokens: &[String]) -> Option<TaskLifecycleState> {
    let first = tokens.first()?.as_str();
    match first {
        "blocked" | "failed" | "fail" | "error" => Some(TaskLifecycleState::Failed),
        "in_review" | "in-review" | "in_progress" | "in-progress" => {
            Some(TaskLifecycleState::InProgress)
        }
        "in" if matches!(
            tokens.get(1).map(String::as_str),
            Some("progress" | "review")
        ) =>
        {
            Some(TaskLifecycleState::InProgress)
        }
        "done" | "completed" | "complete" => Some(TaskLifecycleState::Done),
        "ack" | "acknowledged" => Some(TaskLifecycleState::Ack),
        _ => None,
    }
}

pub(crate) fn parse_state_from_leader_report(body: &str) -> Option<TaskLifecycleState> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Strip optional leading CON-<id> token and check the explicit headline status first.
    let remainder = if let Some((first, rest)) = trimmed.split_once(char::is_whitespace) {
        let cleaned = first
            .trim_matches(|c: char| matches!(c, ',' | '.' | ':' | ';' | '(' | ')' | '[' | ']'));
        if cleaned.to_ascii_uppercase().starts_with("CON-") {
            rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '-' | ','))
        } else {
            trimmed
        }
    } else {
        trimmed
    };

    let headline = remainder
        .split(['.', ';', '\n'])
        .next()
        .unwrap_or(remainder);
    let headline_tokens = tokenize_report_words(headline);
    if let Some(leading) = classify_leading_report_tokens(&headline_tokens) {
        return Some(leading);
    }

    // Fallback scan across full report tokens with failure-first precedence and strict word boundaries.
    let tokens = tokenize_report_words(remainder);
    if tokens
        .iter()
        .any(|t| matches!(t.as_str(), "blocked" | "failed" | "fail" | "error"))
    {
        return Some(TaskLifecycleState::Failed);
    }
    for (idx, token) in tokens.iter().enumerate() {
        if matches!(
            token.as_str(),
            "in_review" | "in-review" | "in_progress" | "in-progress"
        ) {
            return Some(TaskLifecycleState::InProgress);
        }
        if token == "in"
            && matches!(
                tokens.get(idx + 1).map(String::as_str),
                Some("progress" | "review")
            )
        {
            return Some(TaskLifecycleState::InProgress);
        }
    }
    if tokens
        .iter()
        .any(|t| matches!(t.as_str(), "done" | "completed" | "complete"))
    {
        return Some(TaskLifecycleState::Done);
    }
    if tokens
        .iter()
        .any(|t| matches!(t.as_str(), "ack" | "acknowledged"))
    {
        return Some(TaskLifecycleState::Ack);
    }
    None
}

pub(crate) fn parse_task_id_from_leader_report(body: &str) -> Option<String> {
    let mut parts = body.split_whitespace();
    let raw = parts.next()?;
    let task_id = raw
        .trim_matches(|c: char| matches!(c, ',' | '.' | ':' | ';' | '(' | ')' | '[' | ']'))
        .to_ascii_uppercase();
    if task_id.starts_with("CON-") {
        return Some(task_id);
    }
    None
}

pub(crate) fn json_string(value: &serde_json::Value, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(raw) = value.get(*key) {
            if let Some(s) = raw.as_str() {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

pub(crate) fn extract_task_id(path: &Path, value: &serde_json::Value) -> Option<String> {
    if let Some(task_id) = json_string(value, &["task_id", "taskId", "issue_id", "issueId"]) {
        return Some(task_id);
    }

    let mut components = path.components().peekable();
    while let Some(component) = components.next() {
        if component.as_os_str() == "codex" {
            if let Some(task_id) = components.next() {
                let task_id = task_id.as_os_str().to_string_lossy().trim().to_string();
                if !task_id.is_empty() {
                    return Some(task_id);
                }
            }
        }
    }
    None
}

pub(crate) fn extract_member(value: &serde_json::Value) -> String {
    json_string(value, &["member", "agent", "delegate", "assignee", "owner"])
        .unwrap_or_else(monitoring_member_fallback)
}

pub(crate) fn normalize_hook_lifecycle_event_kind(value: &str) -> Option<HookLifecycleEventKind> {
    match value.trim().to_ascii_lowercase().as_str() {
        "sessionstart" | "stop" | "human_turn" | "human-turn" | "waiting" | "input_wait"
        | "input-wait" => Some(HookLifecycleEventKind::InputWait),
        "userpromptsubmit" | "pretooluse" | "posttooluse" | "tool_running" | "tool-running"
        | "running" | "executing" => Some(HookLifecycleEventKind::ToolRunning),
        "taskcompleted" | "done" | "completed" | "complete" | "finished" | "success"
        | "succeeded" => Some(HookLifecycleEventKind::Completed),
        "posttoolusefailure" | "failed" | "error" => Some(HookLifecycleEventKind::Error),
        _ => None,
    }
}

pub(crate) fn extract_hook_lifecycle_event(
    payload: &serde_json::Value,
) -> Option<HookLifecycleEventEnvelope> {
    for key in [
        "hook_event_name",
        "hookEventName",
        "hook_event",
        "hookEvent",
    ] {
        if let Some(raw) = payload.get(key).and_then(|value| value.as_str()) {
            let kind = normalize_hook_lifecycle_event_kind(raw)?;
            return Some(HookLifecycleEventEnvelope {
                kind,
                raw_hook_event: Some(raw.trim().to_string()),
            });
        }
    }
    None
}

pub(crate) fn extract_state(value: &serde_json::Value) -> Option<TaskLifecycleState> {
    if let Some(raw) = json_string(value, &["hook_event_name", "hookEventName"]) {
        if let Some(state) = normalize_lifecycle_state(&raw) {
            return Some(state);
        }
    }
    for key in [
        "state",
        "lifecycle_state",
        "lifecycleState",
        "status",
        "hook_event",
        "hookEvent",
        "event",
        "type",
    ] {
        if let Some(raw) = value.get(key).and_then(|v| v.as_str()) {
            if let Some(state) = normalize_lifecycle_state(raw) {
                return Some(state);
            }
        }
    }
    None
}

pub(crate) fn build_runner_event(
    path: &Path,
    offset: u64,
    line: &str,
) -> Result<Option<MonitoringRunnerEvent>, String> {
    let payload: serde_json::Value = serde_json::from_str(line)
        .map_err(|e| MonitoringRunnerParseError::InvalidJson(e.to_string()).to_string())?;
    if let Ok(envelope) = serde_json::from_value::<CodexEventEnvelope>(payload.clone()) {
        if envelope.event_type == "item.completed" {
            if let Some(item) = envelope.item {
                if item.item_type == "agent_message" {
                    if let Some(text) = item.text {
                        if let Some(body) = text.trim().strip_prefix("@Leader:") {
                            let body = body.trim();
                            if let (Some(task_id), Some(state)) = (
                                parse_task_id_from_leader_report(body),
                                parse_state_from_leader_report(body),
                            ) {
                                let member = monitoring_member_fallback();
                                let dedupe_key =
                                    Some(format!("{}:{offset}", path.to_string_lossy()));
                                return Ok(Some(MonitoringRunnerEvent {
                                    request: LifecycleIngestRequest {
                                        task_id,
                                        member,
                                        state,
                                        message_id: Some(dedupe_key.clone().unwrap_or_default()),
                                        dedupe_key,
                                        source: Some("backend_runner".to_string()),
                                    },
                                    hook_event: None,
                                }));
                            }
                        }
                    }
                }
            }
        }
    }

    let state = match extract_state(&payload) {
        Some(state) => state,
        None => {
            log_monitoring_runner_event(serde_json::json!({
                "event": "runner_event_ignored",
                "reason": format!("{:?}", MonitoringRunnerIgnoreReason::NonLifecyclePayload),
                "path": path.to_string_lossy(),
                "offset": offset,
            }));
            return Ok(None);
        }
    };
    let task_id = match extract_task_id(path, &payload) {
        Some(task_id) => task_id,
        None => {
            log_monitoring_runner_event(serde_json::json!({
                "event": "runner_event_ignored",
                "reason": format!("{:?}", MonitoringRunnerIgnoreReason::MissingTaskId),
                "path": path.to_string_lossy(),
                "offset": offset,
            }));
            return Ok(None);
        }
    };
    let member = extract_member(&payload);
    let source = json_string(&payload, &["source"]).unwrap_or_else(|| "backend_runner".to_string());
    let message_id = json_string(&payload, &["id", "event_id", "message_id", "messageId"]);
    let dedupe_key = Some(format!("{}:{offset}", path.to_string_lossy()));
    let hook_event = if source == COCKPIT_HOOK_SOURCE {
        extract_hook_lifecycle_event(&payload)
    } else {
        None
    };

    Ok(Some(MonitoringRunnerEvent {
        request: LifecycleIngestRequest {
            task_id,
            member,
            state,
            message_id,
            dedupe_key,
            source: Some(source),
        },
        hook_event,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn prop_parsers_never_panic(raw in ".*") {
            let _ = parse_state_from_leader_report(&raw);
            let _ = build_runner_event(Path::new("/tmp/logs/codex/CON-1/a.jsonl"), 0, &raw);
        }
    }

    #[test]
    fn runner_event_parses_state_from_payload() {
        let path = Path::new("/tmp/logs/codex/CON-90/20260307-000001.jsonl");
        let line = r#"{"type":"posttooluse","member":"MemberA","id":"evt-1"}"#;
        let event = build_runner_event(path, 32, line)
            .expect("parse should succeed")
            .expect("event should be produced");

        assert_eq!(event.request.task_id, "CON-90");
        assert_eq!(event.request.member, "MemberA");
        assert_eq!(event.request.state, TaskLifecycleState::InProgress);
        assert_eq!(event.request.message_id.as_deref(), Some("evt-1"));
    }

    #[test]
    fn runner_event_parses_codex_member_report() {
        let path = Path::new("/tmp/logs/codex/CON-90/20260307-000001.jsonl");
        let line = r#"{"type":"item.completed","item":{"type":"agent_message","text":"@Leader: CON-90 in_review. commit=abc"}} "#;
        let event = build_runner_event(path, 44, line)
            .expect("parse should succeed")
            .expect("event should be produced");

        assert_eq!(event.request.task_id, "CON-90");
        assert_eq!(event.request.state, TaskLifecycleState::InProgress);
        assert_eq!(event.request.source.as_deref(), Some("backend_runner"));
    }

    #[test]
    fn runner_event_parses_claude_hook_states() {
        let path = Path::new("/tmp/logs/codex/CON-76/20260307-000001.jsonl");
        let cases = [
            (
                r#"{"task_id":"CON-76","member":"MemberA","source":"claude_hook","hook_event_name":"Stop","id":"evt-human"}"#,
                TaskLifecycleState::Ack,
                HookLifecycleEventKind::InputWait,
            ),
            (
                r#"{"task_id":"CON-76","member":"MemberA","source":"claude_hook","hook_event_name":"PreToolUse","id":"evt-tool"}"#,
                TaskLifecycleState::InProgress,
                HookLifecycleEventKind::ToolRunning,
            ),
            (
                r#"{"task_id":"CON-76","member":"MemberA","source":"claude_hook","hook_event_name":"TaskCompleted","id":"evt-done"}"#,
                TaskLifecycleState::Done,
                HookLifecycleEventKind::Completed,
            ),
            (
                r#"{"task_id":"CON-76","member":"MemberA","source":"claude_hook","hook_event_name":"PostToolUseFailure","id":"evt-fail"}"#,
                TaskLifecycleState::Failed,
                HookLifecycleEventKind::Error,
            ),
        ];

        for (line, expected, expected_hook) in cases {
            let event = build_runner_event(path, 18, line)
                .expect("parse should succeed")
                .expect("event should be produced");
            assert_eq!(event.request.task_id, "CON-76");
            assert_eq!(event.request.member, "MemberA");
            assert_eq!(event.request.state, expected);
            assert_eq!(
                event.hook_event.as_ref().map(|value| value.kind),
                Some(expected_hook)
            );
            assert!(event
                .hook_event
                .as_ref()
                .and_then(|value| value.raw_hook_event.as_deref())
                .is_some());
        }
    }

    #[test]
    fn runner_event_does_not_emit_hook_metadata_for_non_hook_source() {
        let path = Path::new("/tmp/logs/codex/CON-76/20260307-000001.jsonl");
        let line = r#"{"task_id":"CON-76","member":"MemberA","source":"backend_runner","hook_event_name":"PreToolUse","id":"evt-tool"}"#;
        let event = build_runner_event(path, 18, line)
            .expect("parse should succeed")
            .expect("event should be produced");
        assert_eq!(event.request.state, TaskLifecycleState::InProgress);
        assert!(event.hook_event.is_none());
    }

    #[test]
    fn runner_event_returns_error_on_invalid_json() {
        let path = Path::new("/tmp/logs/codex/CON-90/20260307-000001.jsonl");
        let err = build_runner_event(path, 91, "{invalid").unwrap_err();

        assert!(err.contains("invalid runner event json"));
    }

    #[test]
    fn runner_event_ignores_non_lifecycle_payload() {
        let path = Path::new("/tmp/logs/codex/CON-90/20260307-000001.jsonl");
        let line = r#"{"type":"trace.span","id":"evt-1"}"#;
        let event = build_runner_event(path, 32, line).expect("parse should succeed");

        assert!(event.is_none());
    }

    #[test]
    fn leader_report_parser_respects_word_boundaries_and_failure_precedence() {
        assert_eq!(
            parse_state_from_leader_report("CON-90 blocked. step 1 done, step 2 failed"),
            Some(TaskLifecycleState::Failed)
        );
        assert_eq!(
            parse_state_from_leader_report("blocked. step 1 done, step 2 failed"),
            Some(TaskLifecycleState::Failed)
        );
        assert_eq!(
            parse_state_from_leader_report("step 1 done, step 2 failed"),
            Some(TaskLifecycleState::Failed)
        );
        assert_eq!(
            parse_state_from_leader_report("CON-90 done. fixed error handling for failed tasks"),
            Some(TaskLifecycleState::Done)
        );
        assert_eq!(
            parse_state_from_leader_report("CON-90 in progress. updating parser"),
            Some(TaskLifecycleState::InProgress)
        );
        assert_eq!(
            parse_state_from_leader_report("CON-90 ack. starting implementation"),
            Some(TaskLifecycleState::Ack)
        );
        assert_eq!(parse_state_from_leader_report("CON-90 task undone"), None);
    }
}
