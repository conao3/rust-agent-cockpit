use super::{log::log_monitoring_event, parse::MonitoringRunnerEvent};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};

pub(crate) const MAX_SEEN_EVENT_KEYS: usize = 10_000;

#[derive(Debug, Clone)]
pub(crate) struct BoundedDedupeSet {
    pub(crate) cap: usize,
    pub(crate) set: HashSet<String>,
    pub(crate) order: VecDeque<String>,
}

impl Default for BoundedDedupeSet {
    fn default() -> Self {
        Self::with_capacity(MAX_SEEN_EVENT_KEYS)
    }
}

impl BoundedDedupeSet {
    pub(crate) fn with_capacity(cap: usize) -> Self {
        let cap = cap.max(1);
        Self {
            cap,
            set: HashSet::new(),
            order: VecDeque::new(),
        }
    }

    pub(crate) fn contains(&self, key: &str) -> bool {
        self.set.contains(key)
    }

    pub(crate) fn insert(&mut self, key: String) -> bool {
        if self.set.contains(&key) {
            return false;
        }
        while self.set.len() >= self.cap {
            if let Some(oldest) = self.order.pop_front() {
                self.set.remove(&oldest);
            } else {
                break;
            }
        }
        self.order.push_back(key.clone());
        self.set.insert(key);
        true
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.set.len()
    }
}

#[derive(Default)]
pub(crate) struct MonitoringState {
    pub(crate) task_states: HashMap<String, TaskLifecycleRecord>,
    pub(crate) hook_states: HashMap<String, HookLifecycleEvent>,
    pub(crate) task_definitions: HashMap<String, TaskDefinitionRecord>,
    pub(crate) seen_event_keys: BoundedDedupeSet,
}

#[derive(Debug, Clone)]
pub(crate) struct TaskLifecycleRecord {
    pub(crate) task_id: String,
    pub(crate) member: String,
    pub(crate) state: TaskLifecycleState,
    pub(crate) last_event_id: Option<String>,
    pub(crate) updated_at_ms: u64,
    pub(crate) history_len: usize,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct TaskDefinitionRecord {
    pub(crate) title: Option<String>,
    pub(crate) dedupe_key: Option<String>,
    pub(crate) auto_registered: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TaskLifecycleState {
    Sent,
    Ack,
    InProgress,
    Done,
    Failed,
}

impl TaskLifecycleState {
    pub(crate) fn rank(self) -> u8 {
        match self {
            Self::Sent => 0,
            Self::Ack => 1,
            Self::InProgress => 2,
            Self::Done | Self::Failed => 3,
        }
    }

    pub(crate) fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Failed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LifecycleDecision {
    Applied,
    Duplicate,
    Stale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HookLifecycleEventKind {
    InputWait,
    ToolRunning,
    Completed,
    Error,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LifecycleIngestRequest {
    pub(crate) task_id: String,
    pub(crate) member: String,
    pub(crate) state: TaskLifecycleState,
    pub(crate) message_id: Option<String>,
    pub(crate) dedupe_key: Option<String>,
    pub(crate) source: Option<String>,
}

impl LifecycleIngestRequest {
    pub(crate) fn event_key(&self) -> String {
        if let Some(dedupe_key) = self
            .dedupe_key
            .as_deref()
            .map(str::trim)
            .filter(|key| !key.is_empty())
        {
            return dedupe_key.to_string();
        }
        format!(
            "{}:{}:{:?}:{}",
            self.task_id,
            self.member,
            self.state,
            self.message_id.clone().unwrap_or_default()
        )
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LifecycleIngestResponse {
    pub(crate) decision: LifecycleDecision,
    pub(crate) task_id: String,
    pub(crate) member: String,
    pub(crate) current_state: TaskLifecycleState,
    pub(crate) event_key: String,
    pub(crate) updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HookLifecycleEvent {
    pub(crate) task_id: String,
    pub(crate) member: String,
    pub(crate) hook_event: HookLifecycleEventKind,
    pub(crate) current_state: TaskLifecycleState,
    pub(crate) source: String,
    pub(crate) event_key: String,
    pub(crate) updated_at_ms: u64,
    pub(crate) message_id: Option<String>,
    pub(crate) raw_hook_event: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LifecycleStateQueryRequest {
    pub(crate) task_id: String,
    pub(crate) member: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LifecycleStateResponse {
    pub(crate) task_id: String,
    pub(crate) member: String,
    pub(crate) state: TaskLifecycleState,
    pub(crate) last_event_id: Option<String>,
    pub(crate) updated_at_ms: u64,
    pub(crate) history_len: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskRegistrationRequest {
    pub(crate) task_id: String,
    pub(crate) member: String,
    pub(crate) title: Option<String>,
    pub(crate) dedupe_key: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskLifecycleTransitionRequest {
    pub(crate) task_id: String,
    pub(crate) member: String,
    pub(crate) state: TaskLifecycleState,
    pub(crate) message_id: Option<String>,
    pub(crate) dedupe_key: Option<String>,
    pub(crate) source: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskLifecycleLookupRequest {
    pub(crate) task_id: String,
    pub(crate) member: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TaskLifecycleSnapshot {
    pub(crate) task_id: String,
    pub(crate) member: String,
    pub(crate) title: Option<String>,
    pub(crate) dedupe_key: Option<String>,
    pub(crate) state: Option<TaskLifecycleState>,
    pub(crate) last_event_id: Option<String>,
    pub(crate) updated_at_ms: Option<u64>,
    pub(crate) history_len: usize,
}

pub(crate) fn lifecycle_key(task_id: &str, member: &str) -> String {
    format!("{}::{}", task_id.trim(), member.trim())
}

pub(crate) fn validate_monitoring_identity(task_id: &str, member: &str) -> Result<(), String> {
    if task_id.trim().is_empty() {
        return Err("task_id must not be empty".to_string());
    }
    if member.trim().is_empty() {
        return Err("member must not be empty".to_string());
    }
    Ok(())
}

/// The single transition rule: a task may skip states forward, may repeat its
/// current state, never moves backward, and never leaves a terminal state.
/// `formal/TaskLifecycle.lean` specifies the same rule.
pub(crate) fn is_valid_transition(
    from: Option<TaskLifecycleState>,
    to: TaskLifecycleState,
) -> bool {
    match from {
        None => true,
        Some(from) => !from.is_terminal() && (from == to || from.rank() < to.rank()),
    }
}

impl MonitoringState {
    pub(crate) fn register_definition(
        &mut self,
        req: TaskRegistrationRequest,
    ) -> Result<TaskLifecycleSnapshot, String> {
        validate_monitoring_identity(&req.task_id, &req.member)?;
        let key = lifecycle_key(&req.task_id, &req.member);
        let definition = self.task_definitions.entry(key.clone()).or_default();

        if req.title.is_some() {
            definition.title = req.title;
        }
        if req.dedupe_key.is_some() {
            definition.dedupe_key = req.dedupe_key;
        }
        definition.auto_registered = false;

        let lifecycle = self.task_states.get(&key);
        Ok(TaskLifecycleSnapshot {
            task_id: req.task_id.trim().to_string(),
            member: req.member.trim().to_string(),
            title: definition.title.clone(),
            dedupe_key: definition.dedupe_key.clone(),
            state: lifecycle.map(|record| record.state),
            last_event_id: lifecycle.and_then(|record| record.last_event_id.clone()),
            updated_at_ms: lifecycle.map(|record| record.updated_at_ms),
            history_len: lifecycle.map_or(0, |record| record.history_len),
        })
    }

    pub(crate) fn transition_registered(
        &mut self,
        req: TaskLifecycleTransitionRequest,
        now: u64,
    ) -> Result<TaskLifecycleSnapshot, String> {
        validate_monitoring_identity(&req.task_id, &req.member)?;
        let task_id = req.task_id.trim().to_string();
        let member = req.member.trim().to_string();
        let key = lifecycle_key(&task_id, &member);
        let definition = self.task_definitions.get(&key).cloned().ok_or_else(|| {
            format!(
                "task registration not found for task_id={} member={}",
                task_id, member
            )
        })?;

        let current_state = self.task_states.get(&key).map(|record| record.state);
        if !is_valid_transition(current_state, req.state) {
            return Err(format!(
                "invalid lifecycle transition for task_id={} member={} to {:?}",
                task_id, member, req.state
            ));
        }

        let dedupe_key = req.dedupe_key.clone().or_else(|| {
            definition
                .dedupe_key
                .as_ref()
                .map(|base| format!("{base}:{:?}:{now}", req.state))
        });
        let message_id = req.message_id.clone().or_else(|| dedupe_key.clone());
        let response = self.ingest(
            LifecycleIngestRequest {
                task_id: task_id.clone(),
                member: member.clone(),
                state: req.state,
                message_id,
                dedupe_key,
                source: req.source,
            },
            now,
        );

        if response.decision == LifecycleDecision::Stale {
            return Err(format!(
                "invalid lifecycle transition for task_id={} member={} to {:?}",
                task_id, member, req.state
            ));
        }

        let lifecycle = self.task_states.get(&key);
        Ok(TaskLifecycleSnapshot {
            task_id,
            member,
            title: definition.title.clone(),
            dedupe_key: definition.dedupe_key.clone(),
            state: lifecycle.map(|record| record.state),
            last_event_id: lifecycle.and_then(|record| record.last_event_id.clone()),
            updated_at_ms: lifecycle.map(|record| record.updated_at_ms),
            history_len: lifecycle.map_or(0, |record| record.history_len),
        })
    }

    pub(crate) fn get_registered_lifecycle(
        &self,
        req: TaskLifecycleLookupRequest,
    ) -> Result<TaskLifecycleSnapshot, String> {
        validate_monitoring_identity(&req.task_id, &req.member)?;
        let task_id = req.task_id.trim().to_string();
        let member = req.member.trim().to_string();
        let key = lifecycle_key(&task_id, &member);
        let definition = self.task_definitions.get(&key).ok_or_else(|| {
            format!(
                "task registration not found for task_id={} member={}",
                task_id, member
            )
        })?;
        let lifecycle = self.task_states.get(&key);

        Ok(TaskLifecycleSnapshot {
            task_id,
            member,
            title: definition.title.clone(),
            dedupe_key: definition.dedupe_key.clone(),
            state: lifecycle.map(|record| record.state),
            last_event_id: lifecycle.and_then(|record| record.last_event_id.clone()),
            updated_at_ms: lifecycle.map(|record| record.updated_at_ms),
            history_len: lifecycle.map_or(0, |record| record.history_len),
        })
    }

    pub(crate) fn ingest(
        &mut self,
        mut req: LifecycleIngestRequest,
        now: u64,
    ) -> LifecycleIngestResponse {
        req.task_id = req.task_id.trim().to_string();
        req.member = req.member.trim().to_string();
        let event_key = req.event_key();
        if req.task_id.is_empty() || req.member.is_empty() {
            return LifecycleIngestResponse {
                decision: LifecycleDecision::Stale,
                task_id: req.task_id,
                member: req.member,
                current_state: req.state,
                event_key,
                updated_at_ms: now,
            };
        }

        let key = lifecycle_key(&req.task_id, &req.member);
        self.task_definitions
            .entry(key.clone())
            .or_insert_with(|| TaskDefinitionRecord {
                title: None,
                dedupe_key: None,
                auto_registered: true,
            });

        if self.seen_event_keys.contains(&event_key) {
            let fallback_state = req.state;
            let (current_state, updated_at_ms) = self
                .task_states
                .get(&key)
                .map(|record| (record.state, record.updated_at_ms))
                .unwrap_or((fallback_state, now));
            return LifecycleIngestResponse {
                decision: LifecycleDecision::Duplicate,
                task_id: req.task_id,
                member: req.member,
                current_state,
                event_key,
                updated_at_ms,
            };
        }

        self.seen_event_keys.insert(event_key.clone());
        let mut previous_state: Option<TaskLifecycleState> = None;
        let mut decision = LifecycleDecision::Applied;
        let record = self
            .task_states
            .entry(key)
            .or_insert_with(|| TaskLifecycleRecord {
                task_id: req.task_id.clone(),
                member: req.member.clone(),
                state: req.state,
                last_event_id: req.message_id.clone(),
                updated_at_ms: now,
                history_len: 0,
            });

        if record.history_len > 0 {
            previous_state = Some(record.state);
            if !is_valid_transition(previous_state, req.state) {
                decision = LifecycleDecision::Stale;
            }
        }

        if decision == LifecycleDecision::Applied {
            record.state = req.state;
            record.last_event_id = req.message_id.clone();
            record.updated_at_ms = now;
        }
        record.history_len += 1;

        log_monitoring_event(serde_json::json!({
            "event": "lifecycle_ingest",
            "registration_mode": self
                .task_definitions
                .get(&lifecycle_key(&record.task_id, &record.member))
                .map(|definition| if definition.auto_registered { "auto" } else { "manual" })
                .unwrap_or("unknown"),
            "decision": decision,
            "task_id": req.task_id,
            "member": req.member,
            "source": req.source.unwrap_or_else(|| "backend".to_string()),
            "message_id": req.message_id,
            "event_key": event_key,
            "previous_state": previous_state,
            "current_state": record.state,
            "updated_at_ms": record.updated_at_ms,
            "history_len": record.history_len,
        }));

        LifecycleIngestResponse {
            decision,
            task_id: record.task_id.clone(),
            member: record.member.clone(),
            current_state: record.state,
            event_key,
            updated_at_ms: record.updated_at_ms,
        }
    }

    pub(crate) fn ingest_runner_event(
        &mut self,
        mut event: MonitoringRunnerEvent,
        now: u64,
    ) -> (LifecycleIngestResponse, Option<HookLifecycleEvent>) {
        event.request.task_id = event.request.task_id.trim().to_string();
        event.request.member = event.request.member.trim().to_string();
        let source = event
            .request
            .source
            .clone()
            .unwrap_or_else(|| "backend".to_string());
        let message_id = event.request.message_id.clone();
        let hook_event = event.hook_event.take();
        let event_key = event.request.event_key();
        let already_seen = self.seen_event_keys.contains(&event_key);
        let valid_identity = !event.request.task_id.is_empty() && !event.request.member.is_empty();

        let response = self.ingest(event.request, now);
        if !valid_identity || already_seen {
            return (response, None);
        }

        let hook_payload = hook_event.map(|hook_env| {
            let payload = HookLifecycleEvent {
                task_id: response.task_id.clone(),
                member: response.member.clone(),
                hook_event: hook_env.kind,
                current_state: response.current_state,
                source,
                event_key: response.event_key.clone(),
                updated_at_ms: now,
                message_id,
                raw_hook_event: hook_env.raw_hook_event,
            };
            let key = lifecycle_key(&response.task_id, &response.member);
            self.hook_states.insert(key, payload.clone());
            payload
        });

        (response, hook_payload)
    }

    pub(crate) fn get_state(&self, task_id: &str, member: &str) -> Option<LifecycleStateResponse> {
        let key = lifecycle_key(task_id, member);
        self.task_states
            .get(&key)
            .map(|record| LifecycleStateResponse {
                task_id: record.task_id.clone(),
                member: record.member.clone(),
                state: record.state,
                last_event_id: record.last_event_id.clone(),
                updated_at_ms: record.updated_at_ms,
                history_len: record.history_len,
            })
    }

    #[cfg(test)]
    pub(crate) fn get_hook_state(&self, task_id: &str, member: &str) -> Option<HookLifecycleEvent> {
        let key = lifecycle_key(task_id, member);
        self.hook_states.get(&key).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{fsutil::now_millis, monitoring::parse::build_runner_event};
    use proptest::prelude::*;
    use std::path::Path;

    fn request(
        task_id: &str,
        member: &str,
        state: TaskLifecycleState,
        dedupe_key: &str,
    ) -> LifecycleIngestRequest {
        LifecycleIngestRequest {
            task_id: task_id.to_string(),
            member: member.to_string(),
            state,
            message_id: Some(dedupe_key.to_string()),
            dedupe_key: Some(dedupe_key.to_string()),
            source: Some("test".to_string()),
        }
    }

    fn registration_req() -> TaskRegistrationRequest {
        TaskRegistrationRequest {
            task_id: "CON-94".to_string(),
            member: "MemberB".to_string(),
            title: Some("Task definition".to_string()),
            dedupe_key: Some("CON-94:MemberB".to_string()),
        }
    }

    fn arb_lifecycle_state() -> impl Strategy<Value = TaskLifecycleState> {
        prop_oneof![
            Just(TaskLifecycleState::Sent),
            Just(TaskLifecycleState::Ack),
            Just(TaskLifecycleState::InProgress),
            Just(TaskLifecycleState::Done),
            Just(TaskLifecycleState::Failed),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn prop_lifecycle_state_machine_monotonic_terminal_and_idempotent(
            events in prop::collection::vec((arb_lifecycle_state(), 0_u8..8, 1_u64..10_000), 1..40),
        ) {
            let mut monitoring = MonitoringState::default();
            let mut prev_rank: Option<u8> = None;
            let mut locked_terminal: Option<TaskLifecycleState> = None;

            for (state, key_id, ts) in events {
                let dedupe_key = format!("evt-{key_id}");
                let before = monitoring.get_state("CON-PBT", "MemberA");
                let res = monitoring.ingest(
                    request("CON-PBT", "MemberA", state, &dedupe_key),
                    ts,
                );
                let after = monitoring
                    .get_state("CON-PBT", "MemberA")
                    .expect("state must exist after non-empty ingest");

                if let Some(prev) = prev_rank {
                    prop_assert!(after.state.rank() >= prev);
                }
                if let Some(term) = locked_terminal {
                    prop_assert_eq!(after.state, term);
                }
                if res.decision == LifecycleDecision::Duplicate {
                    if let Some(before) = before {
                        prop_assert_eq!(after.state, before.state);
                        prop_assert_eq!(after.history_len, before.history_len);
                        prop_assert_eq!(after.updated_at_ms, before.updated_at_ms);
                    }
                }
                prev_rank = Some(after.state.rank());
                if after.state.is_terminal() {
                    locked_terminal = Some(after.state);
                }
            }
        }
    }

    #[test]
    fn applies_monotonic_transitions() {
        let mut monitoring = MonitoringState::default();
        let task_id = "CON-93";
        let member = "MemberA";

        let sent = monitoring.ingest(
            request(task_id, member, TaskLifecycleState::Sent, "event-1"),
            10,
        );
        let ack = monitoring.ingest(
            request(task_id, member, TaskLifecycleState::Ack, "event-2"),
            20,
        );
        let in_progress = monitoring.ingest(
            request(task_id, member, TaskLifecycleState::InProgress, "event-3"),
            30,
        );
        let done = monitoring.ingest(
            request(task_id, member, TaskLifecycleState::Done, "event-4"),
            40,
        );

        assert_eq!(sent.decision, LifecycleDecision::Applied);
        assert_eq!(ack.decision, LifecycleDecision::Applied);
        assert_eq!(in_progress.decision, LifecycleDecision::Applied);
        assert_eq!(done.decision, LifecycleDecision::Applied);
        assert_eq!(done.current_state, TaskLifecycleState::Done);
        assert_eq!(
            monitoring.get_state(task_id, member),
            Some(LifecycleStateResponse {
                task_id: task_id.to_string(),
                member: member.to_string(),
                state: TaskLifecycleState::Done,
                last_event_id: Some("event-4".to_string()),
                updated_at_ms: 40,
                history_len: 4,
            })
        );
    }

    #[test]
    fn ignores_stale_or_out_of_order_transition() {
        let mut monitoring = MonitoringState::default();
        let task_id = "CON-93";
        let member = "MemberA";

        let _ = monitoring.ingest(
            request(task_id, member, TaskLifecycleState::Sent, "event-1"),
            10,
        );
        let _ = monitoring.ingest(
            request(task_id, member, TaskLifecycleState::InProgress, "event-2"),
            20,
        );
        let stale = monitoring.ingest(
            request(task_id, member, TaskLifecycleState::Ack, "event-3"),
            30,
        );

        assert_eq!(stale.decision, LifecycleDecision::Stale);
        let record = monitoring
            .get_state(task_id, member)
            .expect("state should exist");
        assert_eq!(record.state, TaskLifecycleState::InProgress);
        assert_eq!(record.updated_at_ms, 20);
        assert_eq!(record.history_len, 3);
    }

    #[test]
    fn handles_duplicate_events_idempotently() {
        let mut monitoring = MonitoringState::default();
        let task_id = "CON-93";
        let member = "MemberA";

        let first = monitoring.ingest(
            request(task_id, member, TaskLifecycleState::Sent, "event-1"),
            10,
        );
        let duplicate = monitoring.ingest(
            request(task_id, member, TaskLifecycleState::Sent, "event-1"),
            20,
        );

        assert_eq!(first.decision, LifecycleDecision::Applied);
        assert_eq!(duplicate.decision, LifecycleDecision::Duplicate);
        let record = monitoring
            .get_state(task_id, member)
            .expect("state should exist");
        assert_eq!(record.updated_at_ms, 10);
        assert_eq!(record.history_len, 1);
    }

    #[test]
    fn blocks_transition_after_terminal_state() {
        let mut monitoring = MonitoringState::default();
        let task_id = "CON-93";
        let member = "MemberA";

        let _ = monitoring.ingest(
            request(task_id, member, TaskLifecycleState::Sent, "event-1"),
            10,
        );
        let _ = monitoring.ingest(
            request(task_id, member, TaskLifecycleState::Done, "event-2"),
            20,
        );
        let stale = monitoring.ingest(
            request(task_id, member, TaskLifecycleState::Failed, "event-3"),
            30,
        );

        assert_eq!(stale.decision, LifecycleDecision::Stale);
        let record = monitoring
            .get_state(task_id, member)
            .expect("state should exist");
        assert_eq!(record.state, TaskLifecycleState::Done);
        assert_eq!(record.history_len, 3);
    }

    #[test]
    fn registration_starts_without_lifecycle_state() {
        let mut monitoring = MonitoringState::default();
        let snapshot = monitoring.register_definition(registration_req()).unwrap();

        assert_eq!(snapshot.state, None);
        assert_eq!(snapshot.history_len, 0);
        assert_eq!(snapshot.title.as_deref(), Some("Task definition"));
    }

    #[test]
    fn registered_lifecycle_accepts_monotonic_progression() {
        let mut monitoring = MonitoringState::default();
        monitoring.register_definition(registration_req()).unwrap();

        for state in [
            TaskLifecycleState::Sent,
            TaskLifecycleState::Ack,
            TaskLifecycleState::InProgress,
            TaskLifecycleState::Done,
        ] {
            let snapshot = monitoring
                .transition_registered(
                    TaskLifecycleTransitionRequest {
                        task_id: "CON-94".to_string(),
                        member: "MemberB".to_string(),
                        state,
                        message_id: None,
                        dedupe_key: None,
                        source: Some("test".to_string()),
                    },
                    now_millis(),
                )
                .unwrap();
            assert_eq!(snapshot.state, Some(state));
        }
    }

    fn transition(
        state: TaskLifecycleState,
        dedupe_key: Option<&str>,
    ) -> TaskLifecycleTransitionRequest {
        TaskLifecycleTransitionRequest {
            task_id: "CON-94".to_string(),
            member: "MemberB".to_string(),
            state,
            message_id: None,
            dedupe_key: dedupe_key.map(str::to_string),
            source: Some("test".to_string()),
        }
    }

    #[test]
    fn registered_lifecycle_accepts_skips_and_rejects_backward_transition() {
        let mut monitoring = MonitoringState::default();
        monitoring.register_definition(registration_req()).unwrap();
        monitoring
            .transition_registered(transition(TaskLifecycleState::Sent, None), 1)
            .unwrap();
        let skipped = monitoring
            .transition_registered(transition(TaskLifecycleState::InProgress, None), 2)
            .unwrap();
        assert_eq!(skipped.state, Some(TaskLifecycleState::InProgress));
        let err = monitoring
            .transition_registered(transition(TaskLifecycleState::Ack, None), 3)
            .unwrap_err();
        assert!(err.contains("invalid lifecycle transition"));
    }

    #[test]
    fn both_transition_paths_match_the_verified_table() {
        let state = |name: &str| -> TaskLifecycleState {
            serde_json::from_value(serde_json::Value::String(name.to_string())).unwrap()
        };
        let table = include_str!("../../../formal/task-lifecycle-transitions.tsv");
        assert_eq!(table.lines().count(), 30);
        for line in table.lines() {
            let columns: Vec<&str> = line.split('\t').collect();
            let [from, to, expected] = columns[..] else {
                panic!("malformed row: {line}");
            };
            let mut ingested = MonitoringState::default();
            let mut registered = MonitoringState::default();
            registered.register_definition(registration_req()).unwrap();
            if from != "none" {
                for monitoring in [&mut ingested, &mut registered] {
                    monitoring.ingest(request("CON-94", "MemberB", state(from), "seed"), 1);
                }
            }
            let accepted = expected == "accept";
            let decision = ingested
                .ingest(request("CON-94", "MemberB", state(to), "next"), 2)
                .decision;
            assert_eq!(decision == LifecycleDecision::Applied, accepted, "{line}");
            let transitioned =
                registered.transition_registered(transition(state(to), Some("next")), 2);
            assert_eq!(transitioned.is_ok(), accepted, "{line}");
        }
    }

    #[test]
    fn registered_lifecycle_rejects_transition_from_terminal_state() {
        let mut monitoring = MonitoringState::default();
        monitoring.register_definition(registration_req()).unwrap();
        for state in [
            TaskLifecycleState::Sent,
            TaskLifecycleState::Ack,
            TaskLifecycleState::InProgress,
            TaskLifecycleState::Done,
        ] {
            monitoring
                .transition_registered(
                    TaskLifecycleTransitionRequest {
                        task_id: "CON-94".to_string(),
                        member: "MemberB".to_string(),
                        state,
                        message_id: None,
                        dedupe_key: None,
                        source: Some("test".to_string()),
                    },
                    now_millis(),
                )
                .unwrap();
        }

        let err = monitoring
            .transition_registered(
                TaskLifecycleTransitionRequest {
                    task_id: "CON-94".to_string(),
                    member: "MemberB".to_string(),
                    state: TaskLifecycleState::Sent,
                    message_id: None,
                    dedupe_key: None,
                    source: Some("test".to_string()),
                },
                now_millis(),
            )
            .unwrap_err();
        assert!(err.contains("invalid lifecycle transition"));
    }

    #[test]
    fn registered_lifecycle_lookup_fails_for_unknown_task() {
        let monitoring = MonitoringState::default();
        let err = monitoring
            .get_registered_lifecycle(TaskLifecycleLookupRequest {
                task_id: "CON-94".to_string(),
                member: "MemberB".to_string(),
            })
            .unwrap_err();

        assert!(err.contains("task registration not found"));
    }

    #[test]
    fn monitoring_event_auto_registers_task_definition() {
        let mut monitoring = MonitoringState::default();
        let _ = monitoring.ingest(
            request("CON-91", "MemberB", TaskLifecycleState::Sent, "event-1"),
            10,
        );

        let snapshot = monitoring
            .get_registered_lifecycle(TaskLifecycleLookupRequest {
                task_id: "CON-91".to_string(),
                member: "MemberB".to_string(),
            })
            .expect("task should be auto-registered");

        assert_eq!(snapshot.task_id, "CON-91");
        assert_eq!(snapshot.member, "MemberB");
        assert_eq!(snapshot.state, Some(TaskLifecycleState::Sent));
        assert_eq!(snapshot.history_len, 1);
        assert_eq!(snapshot.title, None);
        assert_eq!(snapshot.dedupe_key, None);
    }

    #[test]
    fn hook_activity_state_updates_bidirectionally_on_stop_after_pre_tool_use() {
        let mut monitoring = MonitoringState::default();
        let path = Path::new("/tmp/logs/codex/CON-76/claude-hooks.jsonl");

        let pre_tool = build_runner_event(
            path,
            0,
            r#"{"source":"claude_hook","task_id":"CON-76","member":"MemberA","state":"tool_running","hook_event":"PreToolUse"}"#,
        )
        .unwrap()
        .unwrap();
        let (first_lifecycle, first_hook) = monitoring.ingest_runner_event(pre_tool, 100);
        assert_eq!(first_lifecycle.decision, LifecycleDecision::Applied);
        assert_eq!(
            first_lifecycle.current_state,
            TaskLifecycleState::InProgress
        );
        assert_eq!(
            first_hook.as_ref().map(|h| h.hook_event),
            Some(HookLifecycleEventKind::ToolRunning)
        );

        let stop_event = build_runner_event(
            path,
            120,
            r#"{"source":"claude_hook","task_id":"CON-76","member":"MemberA","state":"human_turn","hook_event":"Stop"}"#,
        )
        .unwrap()
        .unwrap();
        let (second_lifecycle, second_hook) =
            monitoring.ingest_runner_event(stop_event.clone(), 250);
        // Task progress remains InProgress monotonically, while live hook activity updates to InputWait.
        assert_eq!(
            second_lifecycle.current_state,
            TaskLifecycleState::InProgress
        );
        let second_hook = second_hook.expect("Stop hook event must not be dropped as stale");
        assert_eq!(second_hook.hook_event, HookLifecycleEventKind::InputWait);
        assert_eq!(second_hook.updated_at_ms, 250);
        assert_eq!(
            monitoring
                .get_hook_state("CON-76", "MemberA")
                .map(|h| (h.hook_event, h.updated_at_ms)),
            Some((HookLifecycleEventKind::InputWait, 250))
        );

        // Duplicate replay does not re-emit hook event.
        let (dup_lifecycle, dup_hook) = monitoring.ingest_runner_event(stop_event, 300);
        assert_eq!(dup_lifecycle.decision, LifecycleDecision::Duplicate);
        assert!(dup_hook.is_none());
    }

    #[test]
    fn ingest_trims_task_id_and_member_and_rejects_blank() {
        let mut monitoring = MonitoringState::default();
        let blank = monitoring.ingest(
            request("   ", "MemberA", TaskLifecycleState::Sent, "evt-blank"),
            10,
        );
        assert_eq!(blank.decision, LifecycleDecision::Stale);
        assert!(monitoring.task_states.is_empty());

        let res = monitoring.ingest(
            request(
                "  CON-99 ",
                " MemberA  ",
                TaskLifecycleState::Sent,
                "evt-trim",
            ),
            20,
        );
        assert_eq!(res.decision, LifecycleDecision::Applied);
        assert_eq!(res.task_id, "CON-99");
        assert_eq!(res.member, "MemberA");
        assert!(monitoring.get_state("CON-99", "MemberA").is_some());
    }

    #[test]
    fn bounded_dedupe_set_evicts_oldest_entries_at_capacity() {
        let mut cache = BoundedDedupeSet::with_capacity(3);
        assert!(cache.insert("k1".to_string()));
        assert!(cache.insert("k2".to_string()));
        assert!(cache.insert("k3".to_string()));
        assert!(!cache.insert("k2".to_string()));
        assert_eq!(cache.len(), 3);

        assert!(cache.insert("k4".to_string()));
        assert_eq!(cache.len(), 3);
        assert!(!cache.contains("k1"));
        assert!(cache.contains("k2"));
        assert!(cache.contains("k3"));
        assert!(cache.contains("k4"));
    }
}
