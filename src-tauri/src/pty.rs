use crate::{
    fsutil::{lock_unpoisoned, now_millis},
    monitoring::state::HookLifecycleEventKind,
};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

const SCROLLBACK_MAX_BYTES: usize = 256 * 1024;
const EXIT_GRACE: Duration = Duration::from_secs(2);
const SUBMIT_DELAY: Duration = Duration::from_millis(120);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct NodeKey {
    pub(crate) cockpit_id: String,
    pub(crate) node_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NodeActivityState {
    InputWait,
    Running,
    Error,
    Exited,
}

impl From<HookLifecycleEventKind> for NodeActivityState {
    fn from(kind: HookLifecycleEventKind) -> Self {
        match kind {
            HookLifecycleEventKind::InputWait => Self::InputWait,
            HookLifecycleEventKind::ToolRunning | HookLifecycleEventKind::Completed => {
                Self::Running
            }
            HookLifecycleEventKind::Error => Self::Error,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NodeActivity {
    pub(crate) cockpit_id: String,
    pub(crate) node_id: String,
    pub(crate) pty_id: String,
    pub(crate) state: NodeActivityState,
    /// Whether the process is gone. An error can also come from a live agent.
    pub(crate) ended: bool,
    pub(crate) exit_code: Option<u32>,
    pub(crate) updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PtyOutputEvent {
    pub(crate) id: String,
    pub(crate) seq: u64,
    pub(crate) data: String,
}

#[derive(Debug, Clone)]
pub(crate) enum PtyEvent {
    Output(PtyOutputEvent),
    Activity(NodeActivity),
}

type PtyEmitter = Box<dyn Fn(PtyEvent) + Send + Sync>;
type SharedWriter = Arc<Mutex<Box<dyn Write + Send>>>;

#[derive(Debug, Clone)]
pub(crate) struct PtyLaunch {
    pub(crate) node: NodeKey,
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
    pub(crate) cwd: PathBuf,
    pub(crate) env: Vec<(String, String)>,
    pub(crate) task_id: String,
    pub(crate) member: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DeliverError {
    NotReady,
    Failed(String),
}

#[derive(Clone, Default)]
pub(crate) struct PtyManager {
    next_id: Arc<AtomicU64>,
    state: Arc<Mutex<PtyState>>,
    create_lock: Arc<Mutex<()>>,
    emitter: Arc<OnceLock<PtyEmitter>>,
}

#[derive(Default)]
struct PtyState {
    sessions: HashMap<String, PtySession>,
    nodes: HashMap<NodeKey, String>,
    activities: HashMap<NodeKey, NodeActivity>,
}

struct PtySession {
    node: NodeKey,
    task_id: String,
    member: String,
    cwd: PathBuf,
    master: Box<dyn MasterPty + Send>,
    writer: SharedWriter,
    child: Box<dyn Child + Send + Sync>,
    closed: Arc<AtomicBool>,
    scrollback: Arc<Mutex<Scrollback>>,
}

/// The recent output of a session, numbered so that a client can combine a
/// snapshot with live output without losing or repeating a chunk.
#[derive(Default)]
struct Scrollback {
    text: String,
    seq: u64,
}

impl Scrollback {
    fn push(&mut self, chunk: &str) -> u64 {
        self.text.push_str(chunk);
        if self.text.len() > SCROLLBACK_MAX_BYTES * 2 {
            let mut cut = self.text.len() - SCROLLBACK_MAX_BYTES;
            while !self.text.is_char_boundary(cut) {
                cut += 1;
            }
            cut += self.text[cut..].find('\n').map_or(0, |index| index + 1);
            self.text.drain(..cut);
        }
        self.seq += 1;
        self.seq
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PtyCreateRequest {
    pub(crate) cockpit_id: String,
    pub(crate) node_id: String,
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    pub(crate) cwd: Option<String>,
    pub(crate) task_id: Option<String>,
    pub(crate) member: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PtyCreateResponse {
    pub(crate) id: String,
    pub(crate) scrollback: String,
    pub(crate) seq: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NodeActivityListRequest {
    pub(crate) cockpit_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PtyWriteRequest {
    pub(crate) id: String,
    pub(crate) data: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PtyResizeRequest {
    pub(crate) id: String,
    pub(crate) cols: u16,
    pub(crate) rows: u16,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PtyCloseRequest {
    pub(crate) id: String,
}

pub(crate) fn make_pty_size(cols: u16, rows: u16) -> Result<PtySize, String> {
    if cols == 0 || rows == 0 {
        return Err("terminal dimensions must be greater than zero".to_string());
    }
    Ok(PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    })
}

impl PtyState {
    fn set_activity(
        &mut self,
        node: &NodeKey,
        pty_id: &str,
        state: NodeActivityState,
    ) -> NodeActivity {
        self.record_activity(node, pty_id, state, false, None)
    }

    fn record_activity(
        &mut self,
        node: &NodeKey,
        pty_id: &str,
        state: NodeActivityState,
        ended: bool,
        exit_code: Option<u32>,
    ) -> NodeActivity {
        let activity = NodeActivity {
            cockpit_id: node.cockpit_id.clone(),
            node_id: node.node_id.clone(),
            pty_id: pty_id.to_string(),
            state,
            ended,
            exit_code,
            updated_at_ms: now_millis(),
        };
        self.activities.insert(node.clone(), activity.clone());
        activity
    }

    fn remove_session(&mut self, id: &str) -> Option<PtySession> {
        let session = self.sessions.remove(id)?;
        if self.nodes.get(&session.node).is_some_and(|live| live == id) {
            self.nodes.remove(&session.node);
        }
        Some(session)
    }

    fn attach(&self, node: &NodeKey) -> Option<PtyCreateResponse> {
        let id = self.nodes.get(node)?;
        let scrollback = lock_unpoisoned(&self.sessions.get(id)?.scrollback);
        Some(PtyCreateResponse {
            id: id.clone(),
            scrollback: scrollback.text.clone(),
            seq: scrollback.seq,
        })
    }
}

impl PtyManager {
    pub(crate) fn set_emitter(&self, emitter: PtyEmitter) {
        let _ = self.emitter.set(emitter);
    }

    fn emit(&self, event: PtyEvent) {
        if let Some(emitter) = self.emitter.get() {
            emitter(event);
        }
    }

    /// Returns the live session of a node, or starts the one `launch` resolves to.
    pub(crate) fn attach_or_create(
        &self,
        node: &NodeKey,
        size: PtySize,
        launch: impl FnOnce() -> Result<PtyLaunch, String>,
    ) -> Result<PtyCreateResponse, String> {
        let _creating = lock_unpoisoned(&self.create_lock);
        if let Some(attached) = lock_unpoisoned(&self.state).attach(node) {
            return Ok(attached);
        }
        let launch = launch()?;
        if lock_unpoisoned(&self.state)
            .sessions
            .values()
            .any(|session| session.task_id == launch.task_id && session.member == launch.member)
        {
            return Err(format!(
                "another running node already uses task {} and member {}",
                launch.task_id, launch.member
            ));
        }

        let (session, reader) = spawn_session(launch, size)?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).to_string();
        let closed = Arc::clone(&session.closed);
        let scrollback = Arc::clone(&session.scrollback);
        let activity = {
            let mut state = lock_unpoisoned(&self.state);
            state.nodes.insert(session.node.clone(), id.clone());
            let node = session.node.clone();
            state.sessions.insert(id.clone(), session);
            state.set_activity(&node, &id, NodeActivityState::Running)
        };
        self.emit(PtyEvent::Activity(activity));

        if let Err(error) = self.start_reader(id.clone(), reader, closed, scrollback) {
            let cleanup = self.close_session(&id);
            return Err(match cleanup {
                Err(cleanup) => format!("start output reader failed: {error}; {cleanup}"),
                Ok(()) => format!("start output reader failed: {error}"),
            });
        }
        Ok(PtyCreateResponse {
            id,
            scrollback: String::new(),
            seq: 0,
        })
    }

    fn start_reader(
        &self,
        id: String,
        mut reader: Box<dyn Read + Send>,
        closed: Arc<AtomicBool>,
        scrollback: Arc<Mutex<Scrollback>>,
    ) -> std::io::Result<()> {
        let manager = self.clone();
        thread::Builder::new()
            .name("pty-output".into())
            .spawn(move || {
                let publish = |data: String| {
                    if data.is_empty() {
                        return;
                    }
                    let seq = lock_unpoisoned(&scrollback).push(&data);
                    manager.emit(PtyEvent::Output(PtyOutputEvent {
                        id: id.clone(),
                        seq,
                        data,
                    }));
                };
                let mut buffer = [0_u8; 8192];
                let mut pending = Vec::with_capacity(4);
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(n) if !closed.load(Ordering::Relaxed) => {
                            publish(decode_utf8_stream_chunk(&mut pending, &buffer[..n], false));
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                        _ => break,
                    }
                }
                if !closed.load(Ordering::Relaxed) {
                    publish(decode_utf8_stream_chunk(&mut pending, &[], true));
                }
                manager.finish_exited_session(&id);
            })
            .map(|_| ())
    }

    fn finish_exited_session(&self, id: &str) {
        let Some(mut session) = lock_unpoisoned(&self.state).remove_session(id) else {
            return;
        };
        let exit_code = session.wait_for_exit(EXIT_GRACE);
        let state = match exit_code {
            Some(0) => NodeActivityState::Exited,
            _ => NodeActivityState::Error,
        };
        self.record_end(&session.node, id, state, exit_code);
    }

    fn record_end(&self, node: &NodeKey, id: &str, end: NodeActivityState, exit_code: Option<u32>) {
        let activity = {
            let mut state = lock_unpoisoned(&self.state);
            if state
                .activities
                .get(node)
                .is_some_and(|current| current.pty_id != id)
            {
                return;
            }
            state.record_activity(node, id, end, true, exit_code)
        };
        self.emit(PtyEvent::Activity(activity));
    }

    pub(crate) fn close_session(&self, id: &str) -> Result<(), String> {
        let Some(mut session) = lock_unpoisoned(&self.state).remove_session(id) else {
            return Ok(());
        };
        let stopped = session.stop();
        self.record_end(&session.node, id, NodeActivityState::Exited, None);
        stopped
    }

    fn close_matching(&self, matches: impl Fn(&PtySession) -> bool) -> Result<(), String> {
        let ids: Vec<String> = lock_unpoisoned(&self.state)
            .sessions
            .iter()
            .filter(|(_, session)| matches(session))
            .map(|(id, _)| id.clone())
            .collect();
        ids.iter()
            .map(|id| self.close_session(id))
            .fold(Ok(()), Result::and)
    }

    pub(crate) fn close_sessions_in_dir(&self, dir: &Path) -> Result<(), String> {
        self.close_matching(|session| session.cwd.starts_with(dir))
    }

    /// Ends the sessions of nodes that are no longer part of the cockpit.
    pub(crate) fn retain_nodes(
        &self,
        cockpit_id: &str,
        keep: &HashSet<&str>,
    ) -> Result<(), String> {
        let is_removed =
            |node: &NodeKey| node.cockpit_id == cockpit_id && !keep.contains(node.node_id.as_str());
        let closed = self.close_matching(|session| is_removed(&session.node));
        lock_unpoisoned(&self.state)
            .activities
            .retain(|node, _| !is_removed(node));
        closed
    }

    pub(crate) fn shutdown_all(&self) {
        let drained: Vec<PtySession> = {
            let mut state = lock_unpoisoned(&self.state);
            state.nodes.clear();
            state.sessions.drain().map(|(_, session)| session).collect()
        };
        for mut session in drained {
            let _ = session.stop();
        }
    }

    pub(crate) fn activities(&self, cockpit_id: &str) -> Vec<NodeActivity> {
        let mut activities: Vec<NodeActivity> = lock_unpoisoned(&self.state)
            .activities
            .values()
            .filter(|activity| activity.cockpit_id == cockpit_id)
            .cloned()
            .collect();
        activities.sort_by(|a, b| a.node_id.cmp(&b.node_id));
        activities
    }

    pub(crate) fn apply_hook(&self, task_id: &str, member: &str, kind: HookLifecycleEventKind) {
        let activity = {
            let mut state = lock_unpoisoned(&self.state);
            let Some((id, node)) = state
                .sessions
                .iter()
                .find(|(_, session)| session.task_id == task_id && session.member == member)
                .map(|(id, session)| (id.clone(), session.node.clone()))
            else {
                return;
            };
            state.set_activity(&node, &id, kind.into())
        };
        self.emit(PtyEvent::Activity(activity));
    }

    pub(crate) fn is_waiting_for_input(&self, node: &NodeKey) -> bool {
        let state = lock_unpoisoned(&self.state);
        state.nodes.contains_key(node)
            && state
                .activities
                .get(node)
                .is_some_and(|activity| activity.state == NodeActivityState::InputWait)
    }

    fn writer(&self, id: &str) -> Result<SharedWriter, String> {
        lock_unpoisoned(&self.state)
            .sessions
            .get(id)
            .map(|session| Arc::clone(&session.writer))
            .ok_or_else(|| format!("pty not found: {id}"))
    }

    pub(crate) fn write(&self, id: &str, data: &[u8]) -> Result<(), String> {
        write_all(&self.writer(id)?, data)
    }

    pub(crate) fn resize(&self, id: &str, size: PtySize) -> Result<(), String> {
        lock_unpoisoned(&self.state)
            .sessions
            .get(id)
            .ok_or_else(|| format!("pty not found: {id}"))?
            .master
            .resize(size)
            .map_err(|e| format!("resize failed: {e}"))
    }

    /// Submits `text` to a node. Unless forced, the node must be waiting for
    /// input, and it stops counting as waiting before the first byte is written.
    pub(crate) fn deliver(
        &self,
        node: &NodeKey,
        text: &str,
        force: bool,
    ) -> Result<(), DeliverError> {
        let (id, activity) = {
            let mut state = lock_unpoisoned(&self.state);
            let id = state
                .nodes
                .get(node)
                .cloned()
                .ok_or(DeliverError::NotReady)?;
            let waiting = state
                .activities
                .get(node)
                .is_some_and(|activity| activity.state == NodeActivityState::InputWait);
            if !waiting && !force {
                return Err(DeliverError::NotReady);
            }
            let activity = state.set_activity(node, &id, NodeActivityState::Running);
            (id, activity)
        };
        self.emit(PtyEvent::Activity(activity));
        let paste = if text.contains('\n') {
            format!("\x1b[200~{text}\x1b[201~")
        } else {
            text.to_string()
        };
        let writer = self.writer(&id).map_err(DeliverError::Failed)?;
        write_all(&writer, paste.as_bytes()).map_err(DeliverError::Failed)?;
        thread::sleep(SUBMIT_DELAY);
        write_all(&writer, b"\r").map_err(DeliverError::Failed)
    }
}

fn write_all(writer: &SharedWriter, data: &[u8]) -> Result<(), String> {
    let mut writer = lock_unpoisoned(writer);
    writer
        .write_all(data)
        .and_then(|()| writer.flush())
        .map_err(|e| format!("write failed: {e}"))
}

fn spawn_session(
    launch: PtyLaunch,
    size: PtySize,
) -> Result<(PtySession, Box<dyn Read + Send>), String> {
    let pair = native_pty_system()
        .openpty(size)
        .map_err(|e| format!("openpty failed: {e}"))?;
    let mut command = CommandBuilder::new(&launch.program);
    command.args(&launch.args);
    command.cwd(&launch.cwd);
    for (name, value) in &launch.env {
        command.env(name, value);
    }
    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| format!("reader clone failed: {e}"))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|e| format!("writer failed: {e}"))?;
    let child = pair
        .slave
        .spawn_command(command)
        .map_err(|e| format!("spawn failed: {e}"))?;
    drop(pair.slave);
    let session = PtySession {
        node: launch.node,
        task_id: launch.task_id,
        member: launch.member,
        cwd: launch.cwd,
        master: pair.master,
        writer: Arc::new(Mutex::new(writer)),
        child,
        closed: Arc::new(AtomicBool::new(false)),
        scrollback: Arc::default(),
    };
    Ok((session, reader))
}

impl PtySession {
    fn wait_for_exit(&mut self, grace: Duration) -> Option<u32> {
        let deadline = Instant::now() + grace;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return Some(status.exit_code()),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                _ => {
                    let _ = self.stop();
                    return None;
                }
            }
        }
    }

    fn stop(&mut self) -> Result<(), String> {
        self.closed.store(true, Ordering::Relaxed);
        if self
            .child
            .try_wait()
            .map_err(|e| format!("check child status failed: {e}"))?
            .is_none()
        {
            if let Err(kill_err) = self.child.kill() {
                if self
                    .child
                    .try_wait()
                    .map_err(|e| format!("check child status after kill failed: {e}"))?
                    .is_none()
                {
                    return Err(format!("stop child failed: {kill_err}"));
                }
                return Ok(());
            }
            self.child
                .wait()
                .map_err(|e| format!("reap child failed: {e}"))?;
        }
        Ok(())
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn decode_utf8_stream_chunk(pending: &mut Vec<u8>, incoming: &[u8], flush: bool) -> String {
    pending.extend_from_slice(incoming);
    let mut out = String::new();
    loop {
        match std::str::from_utf8(pending) {
            Ok(valid) => {
                out.push_str(valid);
                pending.clear();
                break;
            }
            Err(error) => {
                let valid_up_to = error.valid_up_to();
                if valid_up_to > 0 {
                    if let Ok(valid_prefix) = std::str::from_utf8(&pending[..valid_up_to]) {
                        out.push_str(valid_prefix);
                    }
                    pending.drain(..valid_up_to);
                }
                match error.error_len() {
                    Some(invalid_len) => {
                        out.push(char::REPLACEMENT_CHARACTER);
                        pending.drain(..invalid_len);
                    }
                    None => {
                        if flush && !pending.is_empty() {
                            out.push_str(&String::from_utf8_lossy(pending));
                            pending.clear();
                        }
                        break;
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[derive(Debug, Clone)]
    struct FailingStopChild;

    impl portable_pty::ChildKiller for FailingStopChild {
        fn kill(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("simulated kill failure"))
        }

        fn clone_killer(&self) -> Box<dyn portable_pty::ChildKiller + Send + Sync> {
            Box::new(self.clone())
        }
    }

    impl portable_pty::Child for FailingStopChild {
        fn try_wait(&mut self) -> std::io::Result<Option<portable_pty::ExitStatus>> {
            Ok(None)
        }

        fn wait(&mut self) -> std::io::Result<portable_pty::ExitStatus> {
            Err(std::io::Error::other("simulated wait failure"))
        }

        fn process_id(&self) -> Option<u32> {
            None
        }
    }

    #[test]
    fn pty_rejects_empty_dimensions() {
        assert!(make_pty_size(80, 0).is_err());
        assert!(make_pty_size(0, 24).is_err());
    }

    #[test]
    fn utf8_stream_decoder_preserves_multibyte_chars_across_boundaries() {
        let text = "日本語テスト🦀🚀罫線─│┌┐完了";
        let bytes = text.as_bytes();

        let mut pending = Vec::new();
        let mut by_single_byte = String::new();
        for &b in bytes {
            by_single_byte.push_str(&decode_utf8_stream_chunk(&mut pending, &[b], false));
        }
        by_single_byte.push_str(&decode_utf8_stream_chunk(&mut pending, &[], true));
        assert_eq!(by_single_byte, text);
        assert!(!by_single_byte.contains(char::REPLACEMENT_CHARACTER));

        // 3-byte character split across an 8192-byte read boundary (byte 8191)
        let mut boundary_payload = vec![b'a'; 8191];
        boundary_payload.extend_from_slice("あ🦀終".as_bytes());
        let mut boundary_pending = Vec::new();
        let first =
            decode_utf8_stream_chunk(&mut boundary_pending, &boundary_payload[..8192], false);
        let second =
            decode_utf8_stream_chunk(&mut boundary_pending, &boundary_payload[8192..], true);
        let combined = format!("{first}{second}");
        assert_eq!(combined.len(), 8191 + "あ🦀終".len());
        assert!(combined.ends_with("あ🦀終"));
        assert!(!combined.contains(char::REPLACEMENT_CHARACTER));

        // Genuine invalid byte followed by valid UTF-8
        let mut bad_pending = Vec::new();
        let mut malformed = vec![0xff_u8];
        malformed.extend_from_slice("ok".as_bytes());
        let recovered = decode_utf8_stream_chunk(&mut bad_pending, &malformed, true);
        assert_eq!(recovered, format!("{}ok", char::REPLACEMENT_CHARACTER));
    }

    use std::sync::mpsc::{channel, Receiver};

    fn node(id: &str) -> NodeKey {
        NodeKey {
            cockpit_id: "main".to_string(),
            node_id: id.to_string(),
        }
    }

    fn shell(node_id: &str, script: &str) -> PtyLaunch {
        PtyLaunch {
            node: node(node_id),
            program: "sh".to_string(),
            args: vec!["-c".to_string(), script.to_string()],
            cwd: std::env::temp_dir(),
            env: vec![("COCKPIT_NODE_ID".to_string(), node_id.to_string())],
            task_id: "CON-1".to_string(),
            member: node_id.to_string(),
        }
    }

    fn manager() -> (PtyManager, Receiver<PtyEvent>) {
        let manager = PtyManager::default();
        let (send, receive) = channel();
        let send = Mutex::new(send);
        manager.set_emitter(Box::new(move |event| {
            let _ = lock_unpoisoned(&send).send(event);
        }));
        (manager, receive)
    }

    fn start(manager: &PtyManager, launch: PtyLaunch) -> PtyCreateResponse {
        let key = launch.node.clone();
        manager
            .attach_or_create(&key, make_pty_size(80, 24).unwrap(), || Ok(launch))
            .unwrap()
    }

    fn wait_output(events: &Receiver<PtyEvent>, expected: &str) -> u64 {
        let mut output = String::new();
        loop {
            match events.recv_timeout(Duration::from_secs(10)) {
                Ok(PtyEvent::Output(event)) => {
                    output.push_str(&event.data);
                    if output.contains(expected) {
                        return event.seq;
                    }
                }
                Ok(PtyEvent::Activity(_)) => {}
                Err(_) => panic!("missing {expected:?} in {output:?}"),
            }
        }
    }

    fn wait_end(events: &Receiver<PtyEvent>) -> NodeActivity {
        loop {
            if let PtyEvent::Activity(activity) =
                events.recv_timeout(Duration::from_secs(10)).unwrap()
            {
                if activity.state != NodeActivityState::Running {
                    return activity;
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn node_reattaches_to_its_live_session_with_scrollback() {
        let (manager, events) = manager();
        let first = start(
            &manager,
            shell("a", "printf \"ready $COCKPIT_NODE_ID\"; read line"),
        );
        let seq = wait_output(&events, "ready a");
        let again = manager
            .attach_or_create(&node("a"), make_pty_size(80, 24).unwrap(), || {
                Err("must not launch twice".to_string())
            })
            .unwrap();
        assert_eq!(again.id, first.id);
        assert_eq!(again.scrollback, "ready a");
        assert_eq!(again.seq, seq);

        manager.close_session(&first.id).unwrap();
        assert_eq!(wait_end(&events).state, NodeActivityState::Exited);
        assert!(manager.write(&first.id, b"x").is_err());
        assert!(manager.close_session(&first.id).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn exit_codes_separate_normal_and_abnormal_ends() {
        let (manager, events) = manager();
        start(&manager, shell("a", "exit 0"));
        let normal = wait_end(&events);
        assert_eq!(
            (normal.state, normal.exit_code),
            (NodeActivityState::Exited, Some(0))
        );
        start(&manager, shell("a", "exit 3"));
        let abnormal = wait_end(&events);
        assert_eq!(
            (abnormal.state, abnormal.exit_code),
            (NodeActivityState::Error, Some(3))
        );
        assert_eq!(manager.activities("main"), vec![abnormal]);
        assert!(manager.activities("other").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn delivery_requires_input_wait_and_consumes_it() {
        let (manager, events) = manager();
        let key = node("a");
        assert_eq!(
            manager.deliver(&key, "hello", true),
            Err(DeliverError::NotReady)
        );
        start(
            &manager,
            shell(
                "a",
                "stty -echo; printf up; while read -r line; do printf '<%s>' \"$line\"; done",
            ),
        );
        wait_output(&events, "up");
        assert_eq!(
            manager.deliver(&key, "early", false),
            Err(DeliverError::NotReady)
        );

        manager.apply_hook("CON-1", "someone-else", HookLifecycleEventKind::InputWait);
        assert_eq!(
            manager.deliver(&key, "early", false),
            Err(DeliverError::NotReady)
        );
        manager.apply_hook("CON-1", "a", HookLifecycleEventKind::InputWait);
        manager.deliver(&key, "first", false).unwrap();
        wait_output(&events, "<first>");
        assert_eq!(
            manager.deliver(&key, "second", false),
            Err(DeliverError::NotReady)
        );
        manager.deliver(&key, "forced", true).unwrap();
        wait_output(&events, "<forced>");
        manager.shutdown_all();
    }

    #[cfg(unix)]
    #[test]
    fn sessions_end_with_their_node_or_directory_and_identities_are_unique() {
        let (manager, _events) = manager();
        start(&manager, shell("a", "read line"));
        start(&manager, shell("b", "read line"));
        let mut twin = shell("c", "read line");
        twin.member = "a".to_string();
        let error = manager
            .attach_or_create(&node("c"), make_pty_size(80, 24).unwrap(), || Ok(twin))
            .unwrap_err();
        assert!(error.contains("already uses"), "{error}");

        manager.retain_nodes("main", &HashSet::from(["b"])).unwrap();
        let live = || lock_unpoisoned(&manager.state).nodes.len();
        assert_eq!(live(), 1);
        assert_eq!(manager.activities("main").len(), 1);
        manager
            .close_sessions_in_dir(Path::new("/nowhere"))
            .unwrap();
        assert_eq!(live(), 1);
        manager
            .close_sessions_in_dir(&std::env::temp_dir())
            .unwrap();
        assert_eq!(live(), 0);
    }

    #[test]
    fn scrollback_is_bounded_and_keeps_the_newest_lines() {
        let mut scrollback = Scrollback::default();
        let line = format!("{}\n", "あ".repeat(100));
        for _ in 0..3000 {
            scrollback.push(&line);
        }
        scrollback.push("last");
        assert_eq!(scrollback.seq, 3001);
        assert!(scrollback.text.len() <= SCROLLBACK_MAX_BYTES * 2 + line.len());
        assert!(scrollback.text.starts_with(&line));
        assert!(scrollback.text.ends_with("\nlast"));
    }

    #[cfg(unix)]
    #[test]
    fn failed_stop_still_forgets_the_session() {
        let manager = PtyManager::default();
        let pair = native_pty_system()
            .openpty(make_pty_size(80, 24).unwrap())
            .unwrap();
        let writer = pair.master.take_writer().unwrap();
        lock_unpoisoned(&manager.state)
            .nodes
            .insert(node("a"), "x".to_string());
        lock_unpoisoned(&manager.state).sessions.insert(
            "x".to_string(),
            PtySession {
                node: node("a"),
                task_id: "CON-1".to_string(),
                member: "a".to_string(),
                cwd: std::env::temp_dir(),
                master: pair.master,
                writer: Arc::new(Mutex::new(writer)),
                child: Box::new(FailingStopChild),
                closed: Arc::default(),
                scrollback: Arc::default(),
            },
        );
        assert!(manager.close_session("x").is_err());
        assert!(lock_unpoisoned(&manager.state).sessions.is_empty());
        assert!(lock_unpoisoned(&manager.state).nodes.is_empty());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn prop_utf8_stream_decoder_roundtrips_arbitrary_chunk_splits(
            text in ".*",
            chunk_sizes in prop::collection::vec(1_usize..32, 1..32),
        ) {
            let bytes = text.as_bytes();
            let mut pending = Vec::new();
            let mut decoded = String::new();
            let mut offset = 0_usize;
            let mut step = 0_usize;
            while offset < bytes.len() {
                let len = chunk_sizes[step % chunk_sizes.len()].min(bytes.len() - offset);
                decoded.push_str(&decode_utf8_stream_chunk(
                    &mut pending,
                    &bytes[offset..offset + len],
                    false,
                ));
                offset += len;
                step += 1;
            }
            decoded.push_str(&decode_utf8_stream_chunk(&mut pending, &[], true));
            prop_assert_eq!(decoded, text);
        }
    }
}
