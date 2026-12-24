use crate::{
    cockpit::{cockpit_state_dir, cockpits_dir_path, load_cockpit, CockpitDocument},
    fsutil::{lock_unpoisoned, now_millis, write_file_atomic, write_file_if_changed},
    monitoring::log::emit_monitoring_jsonl_log,
    pty::{DeliverError, NodeKey, PtyManager},
};
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    thread,
    time::Duration,
};

const SEND_SCRIPT_RELATIVE_PATH: &str = ".agent-cockpit/bin/cockpit-send";
const MESSAGES_FILE_NAME: &str = "messages.json";
const OUTBOX_DIR_NAME: &str = "outbox";
const OUTBOX_EXTENSION: &str = "msg";
const MAX_BODY_BYTES: usize = 16 * 1024;
const MAX_PENDING_PER_COCKPIT: usize = 200;
const MAX_FINISHED_PER_COCKPIT: usize = 500;
const DISPATCH_INTERVAL: Duration = Duration::from_millis(500);

const SEND_SCRIPT: &str = r#"#!/bin/sh
set -eu
if [ "$#" -lt 2 ]; then
  echo "usage: cockpit-send <node-id> <message...>  (use - to read the message from stdin)" >&2
  exit 64
fi
if [ -z "${COCKPIT_OUTBOX:-}" ]; then
  echo "cockpit-send: COCKPIT_OUTBOX is not set; run this inside an agent-cockpit terminal" >&2
  exit 64
fi
target="$1"
shift
case "$target" in
  ''|*[!A-Za-z0-9._-]*)
    echo "cockpit-send: invalid node id: $target" >&2
    exit 64
    ;;
esac
mkdir -p "$COCKPIT_OUTBOX"
draft="$(mktemp "$COCKPIT_OUTBOX/$(date +%s)-XXXXXX")"
{
  printf '%s\n' "$target"
  if [ "$*" = "-" ]; then cat; else printf '%s' "$*"; fi
} > "$draft"
mv "$draft" "$draft.msg"
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MessageStatus {
    Pending,
    Delivering,
    Delivered,
    Rejected,
    Failed,
    Cancelled,
}

impl MessageStatus {
    fn is_finished(self) -> bool {
        !matches!(self, Self::Pending | Self::Delivering)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CockpitMessage {
    pub(crate) id: String,
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) body: String,
    pub(crate) status: MessageStatus,
    pub(crate) reason: Option<String>,
    pub(crate) created_at_ms: u64,
    pub(crate) updated_at_ms: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MessageDocument {
    messages: Vec<CockpitMessage>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MessageSendRequest {
    pub(crate) cockpit_id: String,
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) body: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MessageListRequest {
    pub(crate) cockpit_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MessageActionRequest {
    pub(crate) cockpit_id: String,
    pub(crate) message_id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MessagesChangedEvent {
    pub(crate) cockpit_id: String,
}

type MessageEmitter = Box<dyn Fn(MessagesChangedEvent) + Send + Sync>;

#[derive(Clone, Default)]
pub(crate) struct MessageBroker {
    documents: Arc<Mutex<HashMap<String, MessageDocument>>>,
    next_id: Arc<AtomicU64>,
    emitter: Arc<OnceLock<MessageEmitter>>,
    dispatcher_started: Arc<AtomicBool>,
    stop_requested: Arc<AtomicBool>,
}

pub(crate) fn outbox_dir_path(cockpit_root: &Path, cockpit_id: &str, node_id: &str) -> PathBuf {
    cockpits_dir_path(cockpit_root)
        .join(cockpit_id)
        .join(OUTBOX_DIR_NAME)
        .join(node_id)
}

pub(crate) fn ensure_send_script(cockpit_root: &Path) -> Result<PathBuf, String> {
    let path = cockpit_root.join(SEND_SCRIPT_RELATIVE_PATH);
    write_file_if_changed(&path, SEND_SCRIPT.as_bytes())?;
    #[cfg(unix)]
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("chmod failed for {}: {e}", path.display()))?;
    Ok(path)
}

/// Keeps text, line feeds and spacing. Every other control character is
/// dropped so that a body can neither signal the terminal nor submit input.
pub(crate) fn sanitize_body(raw: &str) -> Result<String, String> {
    let unified = raw.replace("\r\n", "\n").replace('\r', "\n");
    let cleaned: String = unified
        .replace('\t', "    ")
        .chars()
        .filter(|ch| *ch == '\n' || !ch.is_control())
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        return Err("message body must not be empty".to_string());
    }
    if cleaned.len() > MAX_BODY_BYTES {
        return Err(format!(
            "message body must not exceed {MAX_BODY_BYTES} bytes"
        ));
    }
    Ok(cleaned.to_string())
}

fn authorize(cockpit: &CockpitDocument, from: &str, to: &str) -> Result<(), String> {
    cockpit.node(from)?;
    cockpit.node(to)?;
    if cockpit.has_edge(from, to) {
        return Ok(());
    }
    Err(format!("no connection from {from} to {to}"))
}

fn messages_path(cockpit_root: &Path, cockpit_id: &str) -> Result<PathBuf, String> {
    Ok(cockpit_state_dir(cockpit_root, cockpit_id)?.join(MESSAGES_FILE_NAME))
}

fn read_messages(path: &Path) -> Result<MessageDocument, String> {
    if !path.exists() {
        return Ok(MessageDocument::default());
    }
    let body =
        fs::read(path).map_err(|e| format!("read messages failed for {}: {e}", path.display()))?;
    let mut document: MessageDocument = serde_json::from_slice(&body)
        .map_err(|e| format!("parse messages failed for {}: {e}", path.display()))?;
    for message in &mut document.messages {
        if message.status == MessageStatus::Delivering {
            message.status = MessageStatus::Failed;
            message.reason = Some("agent-cockpit stopped during delivery".to_string());
        }
    }
    Ok(document)
}

fn write_messages(path: &Path, document: &mut MessageDocument) -> Result<(), String> {
    let finished = document
        .messages
        .iter()
        .filter(|message| message.status.is_finished())
        .count();
    let mut excess = finished.saturating_sub(MAX_FINISHED_PER_COCKPIT);
    document.messages.retain(|message| {
        let drop = excess > 0 && message.status.is_finished();
        if drop {
            excess -= 1;
        }
        !drop
    });
    let body = serde_json::to_vec_pretty(document)
        .map_err(|e| format!("serialize messages failed: {e}"))?;
    write_file_atomic(path, &body)
}

impl MessageBroker {
    pub(crate) fn set_emitter(&self, emitter: MessageEmitter) {
        let _ = self.emitter.set(emitter);
    }

    /// Runs `edit` on the messages of a cockpit and stores the result on disk.
    /// A failed edit or write leaves the previous messages in place.
    fn update<T>(
        &self,
        cockpit_root: &Path,
        cockpit_id: &str,
        edit: impl FnOnce(&mut Vec<CockpitMessage>) -> Result<T, String>,
    ) -> Result<T, String> {
        let path = messages_path(cockpit_root, cockpit_id)?;
        let result = {
            let mut documents = lock_unpoisoned(&self.documents);
            if !documents.contains_key(cockpit_id) {
                documents.insert(cockpit_id.to_string(), read_messages(&path)?);
            }
            let current = documents.entry(cockpit_id.to_string()).or_default();
            let mut next = MessageDocument {
                messages: current.messages.clone(),
            };
            let result = edit(&mut next.messages)?;
            write_messages(&path, &mut next)?;
            *current = next;
            result
        };
        if let Some(emitter) = self.emitter.get() {
            emitter(MessagesChangedEvent {
                cockpit_id: cockpit_id.to_string(),
            });
        }
        Ok(result)
    }

    pub(crate) fn list(
        &self,
        cockpit_root: &Path,
        cockpit_id: &str,
    ) -> Result<Vec<CockpitMessage>, String> {
        let path = messages_path(cockpit_root, cockpit_id)?;
        let mut documents = lock_unpoisoned(&self.documents);
        if !documents.contains_key(cockpit_id) {
            documents.insert(cockpit_id.to_string(), read_messages(&path)?);
        }
        Ok(documents[cockpit_id].messages.clone())
    }

    fn push(
        &self,
        cockpit_root: &Path,
        cockpit_id: &str,
        message: CockpitMessage,
    ) -> Result<CockpitMessage, String> {
        self.update(cockpit_root, cockpit_id, |messages| {
            if let Some(known) = messages.iter().find(|known| known.id == message.id) {
                return Ok(known.clone());
            }
            let pending = messages
                .iter()
                .filter(|known| !known.status.is_finished())
                .count();
            if message.status == MessageStatus::Pending && pending >= MAX_PENDING_PER_COCKPIT {
                return Err(format!(
                    "message queue is full ({MAX_PENDING_PER_COCKPIT} pending)"
                ));
            }
            messages.push(message.clone());
            Ok(message)
        })
        .inspect(|message| log_message(cockpit_id, message))
    }

    pub(crate) fn send(
        &self,
        cockpit_root: &Path,
        req: MessageSendRequest,
    ) -> Result<CockpitMessage, String> {
        let cockpit = load_cockpit(cockpit_root, &req.cockpit_id)?;
        authorize(&cockpit, &req.from, &req.to)?;
        let now = now_millis();
        let message = CockpitMessage {
            id: format!("{now}-{}", self.next_id.fetch_add(1, Ordering::Relaxed)),
            from: req.from,
            to: req.to,
            body: sanitize_body(&req.body)?,
            status: MessageStatus::Pending,
            reason: None,
            created_at_ms: now,
            updated_at_ms: now,
        };
        self.push(cockpit_root, &cockpit.id, message)
    }

    pub(crate) fn cancel(
        &self,
        cockpit_root: &Path,
        req: &MessageActionRequest,
    ) -> Result<CockpitMessage, String> {
        self.transition(
            cockpit_root,
            &req.cockpit_id,
            &req.message_id,
            MessageStatus::Pending,
            MessageStatus::Cancelled,
            None,
        )
    }

    /// Delivers one pending message without waiting for the target to report
    /// that it waits for input.
    pub(crate) fn deliver_now(
        &self,
        cockpit_root: &Path,
        pty: &PtyManager,
        req: &MessageActionRequest,
    ) -> Result<CockpitMessage, String> {
        let cockpit = load_cockpit(cockpit_root, &req.cockpit_id)?;
        let message = self.deliver(cockpit_root, pty, &cockpit, &req.message_id, true)?;
        if message.status == MessageStatus::Pending {
            return Err(format!("node {} has no running terminal", message.to));
        }
        Ok(message)
    }

    fn transition(
        &self,
        cockpit_root: &Path,
        cockpit_id: &str,
        message_id: &str,
        expected: MessageStatus,
        next: MessageStatus,
        reason: Option<String>,
    ) -> Result<CockpitMessage, String> {
        self.update(cockpit_root, cockpit_id, |messages| {
            let message = messages
                .iter_mut()
                .find(|message| message.id == message_id)
                .ok_or_else(|| format!("message not found: {message_id}"))?;
            if message.status != expected {
                return Err(format!("message {message_id} is no longer pending"));
            }
            message.status = next;
            message.reason = reason;
            message.updated_at_ms = now_millis();
            Ok(message.clone())
        })
        .inspect(|message| log_message(cockpit_id, message))
    }

    /// The stored status leaves `pending` before the terminal is touched, so an
    /// interrupted delivery is reported as failed and never repeated.
    fn deliver(
        &self,
        cockpit_root: &Path,
        pty: &PtyManager,
        cockpit: &CockpitDocument,
        message_id: &str,
        force: bool,
    ) -> Result<CockpitMessage, String> {
        let settle = |expected, next, reason| {
            self.transition(
                cockpit_root,
                &cockpit.id,
                message_id,
                expected,
                next,
                reason,
            )
        };
        let message = settle(MessageStatus::Pending, MessageStatus::Delivering, None)?;
        if let Err(reason) = authorize(cockpit, &message.from, &message.to) {
            return settle(
                MessageStatus::Delivering,
                MessageStatus::Rejected,
                Some(reason),
            );
        }
        let target = NodeKey {
            cockpit_id: cockpit.id.clone(),
            node_id: message.to.clone(),
        };
        let text = format!("[message from {}] {}", message.from, message.body);
        match pty.deliver(&target, &text, force) {
            Ok(()) => settle(MessageStatus::Delivering, MessageStatus::Delivered, None),
            Err(DeliverError::NotReady) => {
                settle(MessageStatus::Delivering, MessageStatus::Pending, None)
            }
            Err(DeliverError::Failed(reason)) => settle(
                MessageStatus::Delivering,
                MessageStatus::Failed,
                Some(reason),
            ),
        }
    }

    pub(crate) fn forget(&self, cockpit_root: &Path, cockpit_id: &str) -> Result<(), String> {
        let dir = cockpit_state_dir(cockpit_root, cockpit_id)?;
        let mut documents = lock_unpoisoned(&self.documents);
        documents.remove(cockpit_id);
        match fs::remove_dir_all(&dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("remove failed for {}: {e}", dir.display()))
            }
            _ => Ok(()),
        }
    }

    fn collect_outboxes(&self, cockpit_root: &Path, cockpit: &CockpitDocument) {
        for node in &cockpit.nodes {
            let dir = outbox_dir_path(cockpit_root, &cockpit.id, &node.id);
            for path in outbox_files(&dir) {
                match self.accept_outbox_file(cockpit_root, cockpit, &node.id, &path) {
                    Ok(()) => {
                        let _ = fs::remove_file(&path);
                    }
                    Err(error) => log_dispatch_error(&cockpit.id, &error),
                }
            }
        }
    }

    fn accept_outbox_file(
        &self,
        cockpit_root: &Path,
        cockpit: &CockpitDocument,
        from: &str,
        path: &Path,
    ) -> Result<(), String> {
        let (to, body) = read_outbox_file(path)?;
        let checked = authorize(cockpit, from, &to).and_then(|()| sanitize_body(&body));
        let now = now_millis();
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let (body, status, reason) = match checked {
            Ok(body) => (body, MessageStatus::Pending, None),
            Err(reason) => (
                sanitize_body(&body).unwrap_or_default(),
                MessageStatus::Rejected,
                Some(reason),
            ),
        };
        self.push(
            cockpit_root,
            &cockpit.id,
            CockpitMessage {
                id: format!("{from}-{name}"),
                from: from.to_string(),
                to,
                body,
                status,
                reason,
                created_at_ms: now,
                updated_at_ms: now,
            },
        )
        .map(|_| ())
    }

    /// Accepts agent outboxes, then offers each target its oldest pending message.
    pub(crate) fn dispatch(&self, cockpit_root: &Path, pty: &PtyManager) {
        for cockpit_id in cockpits_with_state(cockpit_root) {
            if let Err(error) = self.dispatch_cockpit(cockpit_root, pty, &cockpit_id) {
                log_dispatch_error(&cockpit_id, &error);
            }
        }
    }

    fn dispatch_cockpit(
        &self,
        cockpit_root: &Path,
        pty: &PtyManager,
        cockpit_id: &str,
    ) -> Result<(), String> {
        let Ok(cockpit) = load_cockpit(cockpit_root, cockpit_id) else {
            return Ok(());
        };
        self.collect_outboxes(cockpit_root, &cockpit);
        let mut offered = HashSet::new();
        for message in self.list(cockpit_root, cockpit_id)? {
            if message.status != MessageStatus::Pending || !offered.insert(message.to.clone()) {
                continue;
            }
            let target = NodeKey {
                cockpit_id: cockpit.id.clone(),
                node_id: message.to.clone(),
            };
            if authorize(&cockpit, &message.from, &message.to).is_ok()
                && !pty.is_waiting_for_input(&target)
            {
                continue;
            }
            self.deliver(cockpit_root, pty, &cockpit, &message.id, false)?;
        }
        Ok(())
    }

    pub(crate) fn start_dispatcher(&self, cockpit_root: PathBuf, pty: PtyManager) {
        if self.dispatcher_started.swap(true, Ordering::Relaxed) {
            return;
        }
        let broker = self.clone();
        thread::spawn(move || {
            while !broker.stop_requested.load(Ordering::Relaxed) {
                broker.dispatch(&cockpit_root, &pty);
                thread::sleep(DISPATCH_INTERVAL);
            }
        });
    }

    pub(crate) fn request_stop(&self) {
        self.stop_requested.store(true, Ordering::Relaxed);
    }
}

fn cockpits_with_state(cockpit_root: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(cockpits_dir_path(cockpit_root)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}

fn outbox_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == OUTBOX_EXTENSION))
        .filter_map(|path| {
            let metadata = fs::symlink_metadata(&path).ok()?;
            metadata.is_file().then(|| (metadata.modified().ok(), path))
        })
        .collect();
    files.sort();
    files.into_iter().map(|(_, path)| path).collect()
}

fn read_outbox_file(path: &Path) -> Result<(String, String), String> {
    let describe = |e: std::io::Error| format!("read outbox failed for {}: {e}", path.display());
    let size = fs::metadata(path).map_err(describe)?.len();
    if size > (MAX_BODY_BYTES * 4) as u64 {
        fs::remove_file(path).map_err(describe)?;
        return Err(format!(
            "discarded oversized outbox file {}",
            path.display()
        ));
    }
    let bytes = fs::read(path).map_err(describe)?;
    let text = String::from_utf8_lossy(&bytes);
    let (target, body) = text.split_once('\n').unwrap_or((&text, ""));
    let target = target.chars().filter(|ch| !ch.is_control()).collect();
    Ok((target, body.to_string()))
}

fn log_message(cockpit_id: &str, message: &CockpitMessage) {
    emit_monitoring_jsonl_log(
        "messaging",
        "messaging.jsonl",
        serde_json::json!({
            "event": "message",
            "cockpit_id": cockpit_id,
            "message_id": message.id,
            "from": message.from,
            "to": message.to,
            "status": message.status,
            "reason": message.reason,
        }),
    );
}

fn log_dispatch_error(cockpit_id: &str, error: &str) {
    emit_monitoring_jsonl_log(
        "messaging",
        "messaging.jsonl",
        serde_json::json!({
            "event": "dispatch_error",
            "cockpit_id": cockpit_id,
            "error": error,
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cockpit::{save_cockpit, DEFAULT_COCKPIT_ID},
        monitoring::state::HookLifecycleEventKind,
        pty::{make_pty_size, PtyLaunch},
        test_support::TempDirGuard,
    };
    use proptest::prelude::*;
    use std::process::Command;

    fn send(broker: &MessageBroker, root: &Path, to: &str, body: &str) -> CockpitMessage {
        broker
            .send(
                root,
                MessageSendRequest {
                    cockpit_id: DEFAULT_COCKPIT_ID.to_string(),
                    from: "leader".to_string(),
                    to: to.to_string(),
                    body: body.to_string(),
                },
            )
            .unwrap()
    }

    fn statuses(broker: &MessageBroker, root: &Path) -> Vec<MessageStatus> {
        broker
            .list(root, DEFAULT_COCKPIT_ID)
            .unwrap()
            .iter()
            .map(|message| message.status)
            .collect()
    }

    fn action(message: &CockpitMessage) -> MessageActionRequest {
        MessageActionRequest {
            cockpit_id: DEFAULT_COCKPIT_ID.to_string(),
            message_id: message.id.clone(),
        }
    }

    fn start_member(pty: &PtyManager, root: &Path, received: &Path) {
        let node = NodeKey {
            cockpit_id: DEFAULT_COCKPIT_ID.to_string(),
            node_id: "member-a".to_string(),
        };
        pty.attach_or_create(&node.clone(), make_pty_size(200, 24).unwrap(), || {
            Ok(PtyLaunch {
                node,
                program: "sh".to_string(),
                args: vec![
                    "-c".to_string(),
                    "while read -r line; do printf '%s\n' \"$line\" >> \"$OUT\"; done".to_string(),
                ],
                cwd: root.to_path_buf(),
                env: vec![("OUT".to_string(), received.to_string_lossy().to_string())],
                task_id: "CON-1".to_string(),
                member: "MemberA".to_string(),
            })
        })
        .unwrap();
    }

    fn wait_for_lines(path: &Path, count: usize) -> Vec<String> {
        for _ in 0..500 {
            let text = fs::read_to_string(path).unwrap_or_default();
            if text.lines().count() >= count {
                return text.lines().map(str::to_string).collect();
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("{} never received {count} lines", path.display());
    }

    #[test]
    fn sending_requires_a_directed_connection() {
        let root = TempDirGuard::new("msg-edge");
        let broker = MessageBroker::default();
        send(&broker, &root, "member-a", "allowed");
        for (from, to) in [
            ("member-a", "leader"),
            ("member-a", "member-b"),
            ("leader", "ghost"),
        ] {
            let result = broker.send(
                &root,
                MessageSendRequest {
                    cockpit_id: DEFAULT_COCKPIT_ID.to_string(),
                    from: from.to_string(),
                    to: to.to_string(),
                    body: "no".to_string(),
                },
            );
            assert!(result.is_err(), "{from} -> {to}");
        }
        assert_eq!(statuses(&broker, &root), vec![MessageStatus::Pending]);
    }

    #[cfg(unix)]
    #[test]
    fn messages_are_held_until_input_wait_and_delivered_once_in_order() {
        let root = TempDirGuard::new("msg-order");
        let received = root.join("received.txt");
        let broker = MessageBroker::default();
        let pty = PtyManager::default();
        send(&broker, &root, "member-a", "one");
        send(&broker, &root, "member-a", "two");
        broker.dispatch(&root, &pty);
        start_member(&pty, &root, &received);
        broker.dispatch(&root, &pty);
        assert_eq!(statuses(&broker, &root), vec![MessageStatus::Pending; 2]);

        pty.apply_hook("CON-1", "MemberA", HookLifecycleEventKind::InputWait);
        broker.dispatch(&root, &pty);
        broker.dispatch(&root, &pty);
        assert_eq!(
            statuses(&broker, &root),
            vec![MessageStatus::Delivered, MessageStatus::Pending]
        );
        assert_eq!(wait_for_lines(&received, 1), ["[message from leader] one"]);

        let restarted = MessageBroker::default();
        pty.apply_hook("CON-1", "MemberA", HookLifecycleEventKind::InputWait);
        restarted.dispatch(&root, &pty);
        assert_eq!(
            statuses(&restarted, &root),
            vec![MessageStatus::Delivered; 2]
        );
        assert_eq!(
            wait_for_lines(&received, 2),
            ["[message from leader] one", "[message from leader] two"]
        );
        pty.shutdown_all();
    }

    #[cfg(unix)]
    #[test]
    fn operator_can_deliver_now_or_cancel() {
        let root = TempDirGuard::new("msg-operator");
        let received = root.join("received.txt");
        let broker = MessageBroker::default();
        let pty = PtyManager::default();
        let first = send(&broker, &root, "member-a", "now");
        assert!(broker
            .deliver_now(&root, &pty, &action(&first))
            .unwrap_err()
            .contains("no running terminal"));
        assert_eq!(statuses(&broker, &root), vec![MessageStatus::Pending]);

        start_member(&pty, &root, &received);
        broker.deliver_now(&root, &pty, &action(&first)).unwrap();
        assert_eq!(wait_for_lines(&received, 1), ["[message from leader] now"]);
        assert!(broker.deliver_now(&root, &pty, &action(&first)).is_err());

        let second = send(&broker, &root, "member-a", "never");
        broker.cancel(&root, &action(&second)).unwrap();
        assert!(broker.deliver_now(&root, &pty, &action(&second)).is_err());
        pty.shutdown_all();
    }

    #[test]
    fn removed_connection_rejects_held_messages() {
        let root = TempDirGuard::new("msg-revoked");
        let broker = MessageBroker::default();
        send(&broker, &root, "member-a", "held");
        let mut cockpit = load_cockpit(&root, DEFAULT_COCKPIT_ID).unwrap();
        cockpit.edges.clear();
        save_cockpit(&root, cockpit).unwrap();
        broker.dispatch(&root, &PtyManager::default());
        assert_eq!(statuses(&broker, &root), vec![MessageStatus::Rejected]);
    }

    #[test]
    fn interrupted_delivery_is_failed_after_restart() {
        let root = TempDirGuard::new("msg-interrupted");
        let broker = MessageBroker::default();
        let message = send(&broker, &root, "member-a", "half");
        broker
            .transition(
                &root,
                DEFAULT_COCKPIT_ID,
                &message.id,
                MessageStatus::Pending,
                MessageStatus::Delivering,
                None,
            )
            .unwrap();
        assert_eq!(
            statuses(&MessageBroker::default(), &root),
            vec![MessageStatus::Failed]
        );
    }

    #[test]
    fn unreadable_messages_are_reported_and_left_on_disk() {
        let root = TempDirGuard::new("msg-corrupt");
        let path = messages_path(&root, DEFAULT_COCKPIT_ID).unwrap();
        write_file_atomic(&path, b"{broken").unwrap();
        let broker = MessageBroker::default();
        assert!(broker.list(&root, DEFAULT_COCKPIT_ID).is_err());
        broker.dispatch(&root, &PtyManager::default());
        assert_eq!(fs::read(&path).unwrap(), b"{broken");
    }

    #[cfg(unix)]
    #[test]
    fn agents_send_through_their_outbox() {
        let root = TempDirGuard::new("msg-outbox");
        let broker = MessageBroker::default();
        let script = ensure_send_script(&root).unwrap();
        let run = |node: &str, args: &[&str]| {
            for attempt in 0..20 {
                match Command::new(&script)
                    .args(args)
                    .env(
                        "COCKPIT_OUTBOX",
                        outbox_dir_path(&root, DEFAULT_COCKPIT_ID, node),
                    )
                    .stdin(std::process::Stdio::null())
                    .status()
                {
                    Ok(status) => return status.success(),
                    Err(err)
                        if err.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 19 =>
                    {
                        std::thread::sleep(std::time::Duration::from_millis(25));
                    }
                    Err(err) => panic!("failed to run {}: {err}", script.display()),
                }
            }
            unreachable!()
        };
        assert!(run("leader", &["member-a", "build", "it\nnow \u{1b}[31m"]));
        assert!(run("member-a", &["leader", "not connected"]));
        assert!(!run("leader", &["../x", "bad target"]));

        broker.dispatch(&root, &PtyManager::default());
        broker.dispatch(&root, &PtyManager::default());
        let messages = broker.list(&root, DEFAULT_COCKPIT_ID).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].body, "build it\nnow [31m");
        assert_eq!(messages[0].status, MessageStatus::Pending);
        assert_eq!(messages[1].from, "member-a");
        assert_eq!(messages[1].status, MessageStatus::Rejected);
        assert!(outbox_files(&outbox_dir_path(&root, DEFAULT_COCKPIT_ID, "leader")).is_empty());
    }

    #[test]
    fn stored_history_is_bounded_without_dropping_pending_messages() {
        let root = TempDirGuard::new("msg-bounded");
        let path = root.join(MESSAGES_FILE_NAME);
        let message = |index: usize, status| CockpitMessage {
            id: index.to_string(),
            from: "a".to_string(),
            to: "b".to_string(),
            body: "x".to_string(),
            status,
            reason: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        };
        let mut document = MessageDocument {
            messages: vec![message(0, MessageStatus::Pending)],
        };
        document.messages.extend(
            (1..=MAX_FINISHED_PER_COCKPIT + 5)
                .map(|index| message(index, MessageStatus::Delivered)),
        );
        write_messages(&path, &mut document).unwrap();
        let kept = read_messages(&path).unwrap().messages;
        assert_eq!(kept.len(), MAX_FINISHED_PER_COCKPIT + 1);
        assert_eq!(kept[0].status, MessageStatus::Pending);
        assert_eq!(kept[1].id, "6");
    }

    proptest! {
        #[test]
        fn prop_sanitized_body_has_no_terminal_controls(raw in "(.|[\\x00-\\x1f\\x7f-\\u{9f}]){0,64}") {
            if let Ok(body) = sanitize_body(&raw) {
                prop_assert!(body.chars().all(|ch| ch == '\n' || !ch.is_control()));
                prop_assert_eq!(sanitize_body(&body).unwrap(), body);
            }
        }
    }
}
