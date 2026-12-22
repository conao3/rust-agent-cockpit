use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
#[cfg(desktop)]
use tauri::menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

const COCKPIT_HOOK_SCRIPT_RELATIVE_PATH: &str = ".claude/hooks/cockpit-monitor.sh";
const COCKPIT_CLAUDE_SETTINGS_RELATIVE_PATH: &str = ".claude/settings.json";
const COCKPIT_HOOK_SOURCE: &str = "claude_hook";
const AGENT_SETTINGS_RELATIVE_PATH: &str = ".agent-cockpit/agent-settings.toml";
const COCKPITS_RELATIVE_DIR: &str = ".agent-cockpit/cockpits";
const AGENT_SETTINGS_VERSION: u32 = 1;
#[cfg(desktop)]
const DEV_MENU_ID_RELOAD: &str = "developer.reload";
#[cfg(desktop)]
const DEV_MENU_ID_OPEN_DEVTOOLS: &str = "developer.open-devtools";

#[cfg(desktop)]
fn setup_developer_menu(app: &AppHandle) -> tauri::Result<()> {
    let reload = MenuItemBuilder::with_id(DEV_MENU_ID_RELOAD, "Reload")
        .accelerator("CmdOrCtrl+R")
        .build(app)?;
    let open_devtools = MenuItemBuilder::with_id(DEV_MENU_ID_OPEN_DEVTOOLS, "Open DevTools")
        .accelerator("CmdOrCtrl+Shift+I")
        .build(app)?;
    let developer_submenu = SubmenuBuilder::new(app, "Developer")
        .items(&[&reload, &open_devtools])
        .build()?;
    let menu = MenuBuilder::new(app).item(&developer_submenu).build()?;
    app.set_menu(menu)?;
    Ok(())
}

struct ClaudeHookSpec {
    event_name: &'static str,
    state: &'static str,
}

const CLAUDE_HOOK_SPECS: [ClaudeHookSpec; 5] = [
    ClaudeHookSpec {
        event_name: "Stop",
        state: "human_turn",
    },
    ClaudeHookSpec {
        event_name: "PreToolUse",
        state: "tool_running",
    },
    ClaudeHookSpec {
        event_name: "PostToolUse",
        state: "tool_running",
    },
    ClaudeHookSpec {
        event_name: "TaskCompleted",
        state: "done",
    },
    ClaudeHookSpec {
        event_name: "PostToolUseFailure",
        state: "failed",
    },
];

#[tauri::command]
fn greet(name: &str) -> String {
    format!("Hello, {}! You've been greeted from Rust!", name)
}

#[derive(Clone, Default)]
struct PtyManager {
    next_id: Arc<AtomicU64>,
    sessions: Arc<Mutex<HashMap<String, PtySession>>>,
    routes: Arc<Mutex<HashMap<String, String>>>,
}

struct PtySession {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    closed: Arc<AtomicBool>,
    task_id: Option<String>,
    member: Option<String>,
}

#[derive(Clone, Default)]
struct WorktreeManager {
    sessions: Arc<Mutex<HashMap<String, WorktreeSession>>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeSession {
    key: String,
    branch: String,
    worktree_dir: String,
    title: String,
    deletehook: Option<String>,
}

#[derive(Clone, Default)]
struct MonitoringManager {
    state: Arc<Mutex<MonitoringState>>,
    runner_started: Arc<Mutex<bool>>,
    stop_requested: Arc<AtomicBool>,
}

const MAX_SEEN_EVENT_KEYS: usize = 10_000;
const MONITORING_LOG_MAX_BYTES: u64 = 10 * 1024 * 1024;
const RUNNER_MAX_READ_BYTES_PER_FILE: u64 = 4 * 1024 * 1024;
const RUNNER_MAX_PENDING_LINE_BYTES: usize = 1024 * 1024;

static ATOMIC_WRITE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
struct BoundedDedupeSet {
    cap: usize,
    set: HashSet<String>,
    order: VecDeque<String>,
}

impl Default for BoundedDedupeSet {
    fn default() -> Self {
        Self::with_capacity(MAX_SEEN_EVENT_KEYS)
    }
}

impl BoundedDedupeSet {
    fn with_capacity(cap: usize) -> Self {
        let cap = cap.max(1);
        Self {
            cap,
            set: HashSet::new(),
            order: VecDeque::new(),
        }
    }

    fn contains(&self, key: &str) -> bool {
        self.set.contains(key)
    }

    fn insert(&mut self, key: String) -> bool {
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
    fn len(&self) -> usize {
        self.set.len()
    }
}

#[derive(Default)]
struct MonitoringState {
    task_states: HashMap<String, TaskLifecycleRecord>,
    hook_states: HashMap<String, HookLifecycleEvent>,
    task_definitions: HashMap<String, TaskDefinitionRecord>,
    seen_event_keys: BoundedDedupeSet,
    seen_linear_event_keys: BoundedDedupeSet,
}

#[derive(Debug, Clone)]
struct TaskLifecycleRecord {
    task_id: String,
    member: String,
    state: TaskLifecycleState,
    last_event_id: Option<String>,
    updated_at_ms: u64,
    history_len: usize,
}

#[derive(Debug, Clone, Default)]
struct TaskDefinitionRecord {
    title: Option<String>,
    dedupe_key: Option<String>,
    auto_registered: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TaskLifecycleState {
    Sent,
    Ack,
    InProgress,
    Done,
    Failed,
}

impl TaskLifecycleState {
    fn rank(self) -> u8 {
        match self {
            Self::Sent => 0,
            Self::Ack => 1,
            Self::InProgress => 2,
            Self::Done | Self::Failed => 3,
        }
    }

    fn is_terminal(self) -> bool {
        matches!(self, Self::Done | Self::Failed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum LifecycleDecision {
    Applied,
    Duplicate,
    Stale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum HookLifecycleEventKind {
    InputWait,
    ToolRunning,
    Completed,
    Error,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LifecycleIngestRequest {
    task_id: String,
    member: String,
    state: TaskLifecycleState,
    message_id: Option<String>,
    dedupe_key: Option<String>,
    source: Option<String>,
}

impl LifecycleIngestRequest {
    fn event_key(&self) -> String {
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
struct LifecycleIngestResponse {
    decision: LifecycleDecision,
    task_id: String,
    member: String,
    current_state: TaskLifecycleState,
    event_key: String,
    updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct HookLifecycleEvent {
    task_id: String,
    member: String,
    hook_event: HookLifecycleEventKind,
    current_state: TaskLifecycleState,
    source: String,
    event_key: String,
    updated_at_ms: u64,
    message_id: Option<String>,
    raw_hook_event: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LifecycleStateQueryRequest {
    task_id: String,
    member: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct LifecycleStateResponse {
    task_id: String,
    member: String,
    state: TaskLifecycleState,
    last_event_id: Option<String>,
    updated_at_ms: u64,
    history_len: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskRegistrationRequest {
    task_id: String,
    member: String,
    title: Option<String>,
    dedupe_key: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskLifecycleTransitionRequest {
    task_id: String,
    member: String,
    state: TaskLifecycleState,
    message_id: Option<String>,
    dedupe_key: Option<String>,
    source: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskLifecycleLookupRequest {
    task_id: String,
    member: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct TaskLifecycleSnapshot {
    task_id: String,
    member: String,
    title: Option<String>,
    dedupe_key: Option<String>,
    state: Option<TaskLifecycleState>,
    last_event_id: Option<String>,
    updated_at_ms: Option<u64>,
    history_len: usize,
}

#[derive(Default)]
struct MonitoringRunnerCursor {
    offsets: HashMap<String, u64>,
    pending: HashMap<String, Vec<u8>>,
}

#[derive(Debug, Clone)]
struct MonitoringRunnerEvent {
    request: LifecycleIngestRequest,
    hook_event: Option<HookLifecycleEventEnvelope>,
}

#[derive(Debug, Clone)]
struct HookLifecycleEventEnvelope {
    kind: HookLifecycleEventKind,
    raw_hook_event: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MonitoringRunnerIgnoreReason {
    NonLifecyclePayload,
    MissingTaskId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MonitoringRunnerParseError {
    InvalidJson(String),
}

impl std::fmt::Display for MonitoringRunnerParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidJson(message) => write!(f, "invalid runner event json: {message}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LinearCommentParseError {
    EmptyIssueId,
    EmptyBody,
    MissingTargetMember,
    EmptyNormalizedBody,
}

impl std::fmt::Display for LinearCommentParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyIssueId => write!(f, "issue_id must not be empty"),
            Self::EmptyBody => write!(f, "body must not be empty"),
            Self::MissingTargetMember => {
                write!(f, "target_member could not be resolved from comment")
            }
            Self::EmptyNormalizedBody => write!(f, "normalized body must not be empty"),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct MonitoringRunnerOffsets {
    files: HashMap<String, u64>,
}

#[derive(Debug, Deserialize)]
struct CodexEventEnvelope {
    #[serde(rename = "type")]
    event_type: String,
    #[serde(default)]
    item: Option<CodexEventItem>,
}

#[derive(Debug, Deserialize)]
struct CodexEventItem {
    #[serde(rename = "type")]
    item_type: String,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PtyCreateRequest {
    cols: u16,
    rows: u16,
    command: Option<String>,
    args: Option<Vec<String>>,
    cwd: Option<String>,
    #[serde(alias = "task_id")]
    task_id: Option<String>,
    member: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PtyCreateResponse {
    id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeWorktreeHooksRequest {
    worktree_dir: String,
    task_id: String,
    member: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ClaudeWorktreeHooksResponse {
    settings_path: String,
    hook_script_path: String,
    log_file_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct AgentSettings {
    id: String,
    name: String,
    command: String,
    system_prompt: Option<String>,
    #[serde(default)]
    tool_restrictions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct AgentSettingsDocument {
    version: u32,
    #[serde(default)]
    agents: Vec<AgentSettings>,
}

impl Default for AgentSettingsDocument {
    fn default() -> Self {
        Self {
            version: AGENT_SETTINGS_VERSION,
            agents: Vec::new(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentSettingsGetRequest {}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentSettingsSaveRequest {
    settings: AgentSettingsDocument,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct CockpitDocument {
    id: String,
    title: String,
    cwd: String,
    task_id: Option<String>,
    member: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CockpitListRequest {}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CockpitCreateRequest {
    cockpit: CockpitDocument,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CockpitDeleteRequest {
    id: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct CockpitDeleteResponse {
    id: String,
    removed: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PtyWriteRequest {
    id: String,
    data: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PtyResizeRequest {
    id: String,
    cols: u16,
    rows: u16,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PtyCloseRequest {
    id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeCreateRequest {
    branch: String,
    basedir: String,
    hook: Option<String>,
    deletehook: Option<String>,
    copyignored: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeOpenRequest {
    branch: String,
    basedir: String,
    hook: Option<String>,
    deletehook: Option<String>,
    copyignored: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeCloseRequest {
    branch: String,
    basedir: String,
    delete_on_close: Option<bool>,
    force: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeDeleteRequest {
    branch: String,
    basedir: String,
    deletehook: Option<String>,
    force: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeListRequest {
    basedir: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeTitleInfoRequest {
    branch: String,
    basedir: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeLifecycleResponse {
    branch: String,
    worktree_dir: String,
    title: String,
    created: bool,
    exists: bool,
    opened: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeCloseResponse {
    branch: String,
    worktree_dir: String,
    title: String,
    removed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeDeleteResponse {
    branch: String,
    worktree_dir: String,
    title: String,
    removed: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct WorktreeListItem {
    branch: String,
    worktree_dir: String,
    title: String,
    opened: bool,
    exists: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PtyOutputEvent {
    id: String,
    data: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PtyExitEvent {
    id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinearCommentEnvelope {
    issue_id: String,
    comment_id: Option<String>,
    body: String,
    target_member: Option<String>,
    source: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LinearPollIngestRequest {
    comments: Vec<LinearCommentEnvelope>,
}

#[derive(Debug, Clone)]
struct NormalizedLinearMessage {
    issue_id: String,
    target_member: String,
    body: String,
    source: String,
    event_key: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum LinearMessageDecision {
    Delivered,
    Duplicate,
    Unroutable,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LinearMessageIngestResponse {
    decision: LinearMessageDecision,
    issue_id: String,
    target_member: String,
    normalized_body: String,
    source: String,
    pty_id: Option<String>,
    event_key: String,
}

fn make_pty_size(cols: u16, rows: u16) -> Result<PtySize, String> {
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

fn default_shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "sh".to_string())
}

const COPYIGNORED_EXCLUDED_REL_PATHS: [&str; 8] = [
    ".direnv",
    "node_modules",
    "target",
    "src-tauri/target",
    "dist",
    "logs",
    "src-tauri/logs",
    ".wt",
];

fn lexical_normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

fn normalize_comparable_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| lexical_normalize_path(path))
}

fn worktree_slug(branch: &str) -> String {
    branch.trim().replace(['/', '\\', ' '], "-")
}

fn validate_worktree_branch(branch: &str) -> Result<String, String> {
    let trimmed = branch.trim();
    if trimmed.is_empty() {
        return Err("branch must not be empty".to_string());
    }
    if trimmed == "." || trimmed == ".." || trimmed == "@" {
        return Err("branch must be a valid Git branch name".to_string());
    }
    if trimmed.starts_with('-') {
        return Err("branch must not start with '-'".to_string());
    }
    if trimmed.starts_with('/') || trimmed.ends_with('/') || trimmed.ends_with('.') {
        return Err("branch must not start or end with '/' or end with '.'".to_string());
    }
    if trimmed.contains("..") || trimmed.contains("@{") || trimmed.contains("//") {
        return Err("branch contains forbidden sequence ('..', '@{', or '//')".to_string());
    }
    if trimmed.chars().any(|ch| {
        ch.is_control()
            || ch.is_whitespace()
            || matches!(ch, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
    }) {
        return Err("branch contains invalid characters".to_string());
    }
    for segment in trimmed.split('/') {
        if segment.is_empty() || segment.starts_with('.') || segment.ends_with(".lock") {
            return Err(
                "branch path components must not start with '.' or end with '.lock'".to_string(),
            );
        }
    }
    Ok(trimmed.to_string())
}

fn resolve_worktree_dir(basedir: &str, branch: &str) -> Result<PathBuf, String> {
    let base_path = resolve_basedir(basedir)?;
    Ok(base_path.join(worktree_slug(branch)))
}

fn resolve_basedir(basedir: &str) -> Result<PathBuf, String> {
    let base = basedir.trim();
    if base.is_empty() {
        return Err("basedir must not be empty".to_string());
    }
    let base_path = PathBuf::from(base);
    let base_path = if base_path.is_absolute() {
        base_path
    } else {
        std::env::current_dir()
            .map_err(|e| format!("resolve current_dir failed: {e}"))?
            .join(base_path)
    };
    Ok(base_path)
}

fn git_command(args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("git")
        .args(args)
        .output()
        .map_err(|e| format!("git {} failed: {e}", args.join(" ")))
}

fn git_command_in_dir(cwd: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .map_err(|e| format!("git {} failed: {e}", args.join(" ")))
}

fn ensure_git_root() -> Result<PathBuf, String> {
    let output = git_command(&["rev-parse", "--show-toplevel"])?;
    if !output.status.success() {
        return Err(format!(
            "git rev-parse --show-toplevel failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let root = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if root.is_empty() {
        return Err("git root is empty".to_string());
    }
    Ok(PathBuf::from(root))
}

fn branch_exists(repo_root: &Path, branch: &str) -> Result<bool, String> {
    let output = git_command_in_dir(
        repo_root,
        &["rev-parse", "--verify", &format!("refs/heads/{branch}")],
    )?;
    Ok(output.status.success())
}

fn run_shell_hook(cwd: &Path, hook: &str, label: &str) -> Result<(), String> {
    let hook = hook.trim();
    if hook.is_empty() {
        return Ok(());
    }
    let output = Command::new(default_shell())
        .current_dir(cwd)
        .arg("-lc")
        .arg(hook)
        .output()
        .map_err(|e| format!("{label} failed to spawn: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "{label} failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

fn should_skip_ignored_entry(entry: &str) -> bool {
    let normalized = entry.trim().trim_matches('/').replace('\\', "/");
    if normalized.is_empty() {
        return true;
    }
    for excluded in COPYIGNORED_EXCLUDED_REL_PATHS {
        if normalized == excluded
            || normalized
                .strip_prefix(excluded)
                .is_some_and(|rest| rest.starts_with('/'))
        {
            return true;
        }
    }
    normalized
        .split('/')
        .any(|segment| matches!(segment, ".direnv" | "node_modules" | "target" | ".wt"))
}

fn copy_ignored_entries(repo_root: &Path, worktree_dir: &Path) -> Result<(), String> {
    let output = git_command_in_dir(
        repo_root,
        &[
            "ls-files",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--directory",
        ],
    )?;
    if !output.status.success() {
        return Err(format!(
            "git ls-files for ignored entries failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let stdout = String::from_utf8(output.stdout)
        .map_err(|e| format!("parse ignored entries output failed: {e}"))?;
    for line in stdout.lines() {
        let entry = line.trim().trim_end_matches('/');
        if should_skip_ignored_entry(entry) {
            continue;
        }
        let from = repo_root.join(entry);
        let meta = match fs::symlink_metadata(&from) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let to = worktree_dir.join(entry);
        if meta.is_dir() {
            copy_dir_recursive_if_missing(&from, &to)?;
            continue;
        }
        if !meta.is_file() || fs::symlink_metadata(&to).is_ok() {
            continue;
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create dir failed: {e}"))?;
        }
        fs::copy(&from, &to).map_err(|e| {
            format!(
                "copy ignored file failed: {} -> {}: {e}",
                from.display(),
                to.display()
            )
        })?;
    }
    Ok(())
}

fn copy_dir_recursive_if_missing(from: &Path, to: &Path) -> Result<(), String> {
    if let Ok(existing_to) = fs::symlink_metadata(to) {
        if existing_to.file_type().is_symlink() || !existing_to.is_dir() {
            return Ok(());
        }
    } else {
        fs::create_dir_all(to).map_err(|e| format!("create dir failed: {e}"))?;
    }
    for entry in fs::read_dir(from).map_err(|e| format!("read dir failed: {e}"))? {
        let entry = entry.map_err(|e| format!("read dir entry failed: {e}"))?;
        let file_name = entry.file_name();
        if file_name
            .to_str()
            .is_some_and(|name| matches!(name, ".direnv" | "node_modules" | "target" | ".wt"))
        {
            continue;
        }
        let file_type = entry
            .file_type()
            .map_err(|e| format!("read dir entry file type failed: {e}"))?;
        if file_type.is_symlink() {
            continue;
        }
        let child_from = entry.path();
        let child_to = to.join(&file_name);
        if file_type.is_dir() {
            copy_dir_recursive_if_missing(&child_from, &child_to)?;
            continue;
        }
        if !file_type.is_file() || fs::symlink_metadata(&child_to).is_ok() {
            continue;
        }
        fs::copy(&child_from, &child_to).map_err(|e| {
            format!(
                "copy ignored file failed: {} -> {}: {e}",
                child_from.display(),
                child_to.display()
            )
        })?;
    }
    Ok(())
}

fn verify_existing_worktree_branch(
    repo_root: &Path,
    worktree_dir: &Path,
    expected_branch: &str,
) -> Result<(), String> {
    let output = git_command_in_dir(repo_root, &["worktree", "list", "--porcelain", "-z"])?;
    if !output.status.success() {
        return Err(format!(
            "git worktree list failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let stdout = String::from_utf8(output.stdout)
        .map_err(|e| format!("parse git worktree list output failed: {e}"))?;
    let expected_dir = normalize_comparable_path(worktree_dir);
    for record in parse_git_worktree_list_porcelain(&stdout)? {
        let candidate_dir = normalize_comparable_path(Path::new(&record.worktree_dir));
        if candidate_dir == expected_dir {
            if record.branch.as_deref() == Some(expected_branch) {
                return Ok(());
            }
            return Err(format!(
                "worktree directory collision at {}: registered branch is {:?}, requested '{}'",
                worktree_dir.display(),
                record.branch,
                expected_branch
            ));
        }
    }
    Err(format!(
        "target worktree directory already exists and is not registered to branch '{}': {}",
        expected_branch,
        worktree_dir.display()
    ))
}

fn ensure_worktree_created(
    repo_root: &Path,
    branch: &str,
    basedir: &str,
    copyignored: bool,
    hook: Option<&str>,
) -> Result<(PathBuf, bool), String> {
    let branch = validate_worktree_branch(branch)?;
    let worktree_dir = resolve_worktree_dir(basedir, &branch)?;
    if fs::symlink_metadata(&worktree_dir).is_ok() {
        verify_existing_worktree_branch(repo_root, &worktree_dir, &branch)?;
        return Ok((worktree_dir, false));
    }
    if let Some(parent) = worktree_dir.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create basedir failed: {e}"))?;
    }

    let worktree_dir_str = worktree_dir.to_string_lossy().to_string();
    let output = if branch_exists(repo_root, &branch)? {
        git_command_in_dir(
            repo_root,
            &["worktree", "add", "--", &worktree_dir_str, &branch],
        )?
    } else {
        git_command_in_dir(
            repo_root,
            &["worktree", "add", "-b", &branch, "--", &worktree_dir_str],
        )?
    };
    if !output.status.success() {
        return Err(format!(
            "git worktree add failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    if copyignored {
        copy_ignored_entries(repo_root, &worktree_dir)?;
    }
    if let Some(hook) = hook {
        run_shell_hook(&worktree_dir, hook, "hook")?;
    }
    Ok((worktree_dir, true))
}

fn remove_worktree(
    repo_root: &Path,
    worktree_dir: &Path,
    deletehook: Option<&str>,
    force: bool,
) -> Result<bool, String> {
    if !worktree_dir.exists() {
        return Ok(false);
    }
    if let Some(hook) = deletehook {
        run_shell_hook(worktree_dir, hook, "deletehook")?;
    }
    let mut args = vec!["worktree".to_string(), "remove".to_string()];
    if force {
        args.push("--force".to_string());
    }
    args.push("--".to_string());
    args.push(worktree_dir.to_string_lossy().to_string());
    let arg_refs = args.iter().map(String::as_str).collect::<Vec<_>>();
    let output = git_command_in_dir(repo_root, &arg_refs)?;
    if !output.status.success() {
        return Err(format!(
            "git worktree remove failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(true)
}

fn remove_worktree_for_branch(
    repo_root: &Path,
    worktree_dir: &Path,
    expected_branch: &str,
    deletehook: Option<&str>,
    force: bool,
) -> Result<bool, String> {
    if fs::symlink_metadata(worktree_dir).is_err() {
        return Ok(false);
    }
    verify_existing_worktree_branch(repo_root, worktree_dir, expected_branch)?;
    remove_worktree(repo_root, worktree_dir, deletehook, force)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct GitWorktreeRecord {
    worktree_dir: String,
    branch: Option<String>,
}

fn parse_git_worktree_list_porcelain(stdout: &str) -> Result<Vec<GitWorktreeRecord>, String> {
    let mut records = Vec::new();
    let mut current_worktree: Option<String> = None;
    let mut current_branch: Option<String> = None;

    for field in stdout.split('\0') {
        if field.is_empty() {
            if let Some(worktree_dir) = current_worktree.take() {
                records.push(GitWorktreeRecord {
                    worktree_dir,
                    branch: current_branch.take(),
                });
            }
            current_branch = None;
            continue;
        }
        if let Some(path) = field.strip_prefix("worktree ") {
            current_worktree = Some(path.to_string());
            continue;
        }
        if let Some(branch_ref) = field.strip_prefix("branch refs/heads/") {
            current_branch = Some(branch_ref.to_string());
        }
    }

    if let Some(worktree_dir) = current_worktree.take() {
        records.push(GitWorktreeRecord {
            worktree_dir,
            branch: current_branch.take(),
        });
    }

    if records.is_empty() {
        return Err("git worktree list returned no records".to_string());
    }
    Ok(records)
}

fn list_worktrees(
    repo_root: &Path,
    basedir: &Path,
    opened_sessions: &HashSet<String>,
) -> Result<Vec<WorktreeListItem>, String> {
    let output = git_command_in_dir(repo_root, &["worktree", "list", "--porcelain", "-z"])?;
    if !output.status.success() {
        return Err(format!(
            "git worktree list failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let stdout = String::from_utf8(output.stdout)
        .map_err(|e| format!("parse git worktree list output failed: {e}"))?;
    let mut items = Vec::new();
    let normalized_basedir = normalize_comparable_path(basedir);
    let normalized_opened: HashSet<PathBuf> = opened_sessions
        .iter()
        .map(|entry| normalize_comparable_path(Path::new(entry)))
        .collect();
    for record in parse_git_worktree_list_porcelain(&stdout)? {
        let raw_worktree_dir = PathBuf::from(&record.worktree_dir);
        let normalized_worktree_dir = normalize_comparable_path(&raw_worktree_dir);
        if !normalized_worktree_dir.starts_with(&normalized_basedir) {
            continue;
        }
        let Some(branch) = record.branch else {
            continue;
        };
        let key = normalized_worktree_dir.to_string_lossy().to_string();
        items.push(WorktreeListItem {
            branch: branch.clone(),
            worktree_dir: key,
            title: branch,
            opened: normalized_opened.contains(&normalized_worktree_dir),
            exists: normalized_worktree_dir.exists(),
        });
    }
    items.sort_by(|a, b| a.branch.cmp(&b.branch));
    Ok(items)
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn lifecycle_key(task_id: &str, member: &str) -> String {
    format!("{}::{}", task_id.trim(), member.trim())
}

fn linear_route_key(issue_id: &str, member: &str) -> String {
    lifecycle_key(issue_id, member)
}

fn validate_monitoring_identity(task_id: &str, member: &str) -> Result<(), String> {
    if task_id.trim().is_empty() {
        return Err("task_id must not be empty".to_string());
    }
    if member.trim().is_empty() {
        return Err("member must not be empty".to_string());
    }
    Ok(())
}

fn first_mentioned_member(body: &str) -> Option<String> {
    for token in body.split_whitespace() {
        let candidate = token.trim().trim_matches(|ch: char| {
            matches!(
                ch,
                ':' | ',' | '.' | ';' | '!' | '?' | '(' | ')' | '[' | ']' | '{' | '}'
            )
        });
        if let Some(stripped) = candidate.strip_prefix('@') {
            let member = stripped.trim();
            if !member.is_empty() {
                return Some(member.to_string());
            }
        }
    }
    None
}

fn normalize_linear_body(body: &str, member: &str) -> String {
    let trimmed = body.trim();
    let direct_prefix = format!("@{member}");
    if let Some(rest) = trimmed.strip_prefix(&direct_prefix) {
        return rest.trim_start_matches([':', '-', ' ']).trim().to_string();
    }
    trimmed.to_string()
}

fn normalize_linear_comment(
    comment: LinearCommentEnvelope,
    fallback_source: &str,
) -> Result<NormalizedLinearMessage, LinearCommentParseError> {
    let issue_id = comment.issue_id.trim().to_string();
    if issue_id.is_empty() {
        return Err(LinearCommentParseError::EmptyIssueId);
    }
    if comment.body.trim().is_empty() {
        return Err(LinearCommentParseError::EmptyBody);
    }

    let target_member = comment
        .target_member
        .as_deref()
        .and_then(|v| {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        })
        .or_else(|| first_mentioned_member(&comment.body))
        .ok_or(LinearCommentParseError::MissingTargetMember)?;
    let source = comment
        .source
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(fallback_source)
        .to_string();
    let event_key = comment
        .comment_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|id| format!("linear:{}:{id}", issue_id))
        .unwrap_or_else(|| {
            let compact_body = comment.body.trim().replace('\n', "\\n");
            format!("linear:{}:{}:{}", issue_id, target_member, compact_body)
        });
    let body = normalize_linear_body(&comment.body, &target_member);
    if body.is_empty() {
        return Err(LinearCommentParseError::EmptyNormalizedBody);
    }

    Ok(NormalizedLinearMessage {
        issue_id,
        target_member,
        body,
        source,
        event_key,
    })
}

fn validate_monitoring_token(value: &str, field: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("{field} must not be empty"));
    }
    if trimmed
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.')
    {
        return Ok(trimmed.to_string());
    }
    Err(format!(
        "{field} must contain only [A-Za-z0-9._-] for hook-safe command generation"
    ))
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

fn monitor_script_path(worktree_dir: &Path) -> PathBuf {
    worktree_dir.join(COCKPIT_HOOK_SCRIPT_RELATIVE_PATH)
}

fn claude_settings_path(worktree_dir: &Path) -> PathBuf {
    worktree_dir.join(COCKPIT_CLAUDE_SETTINGS_RELATIVE_PATH)
}

fn claude_log_file_path(cockpit_root: &Path, task_id: &str) -> PathBuf {
    cockpit_root
        .join("logs")
        .join("codex")
        .join(task_id)
        .join("claude-hooks.jsonl")
}

fn resolve_cockpit_root_from_cwd(cwd: &Path) -> PathBuf {
    if let Ok(root) = std::env::var("COCKPIT_ROOT") {
        let root = root.trim();
        if !root.is_empty() {
            return PathBuf::from(root);
        }
    }

    if cwd
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name == "src-tauri")
        .unwrap_or(false)
    {
        if let Some(parent) = cwd.parent() {
            return parent.to_path_buf();
        }
    }

    cwd.to_path_buf()
}

fn claude_hook_script_body() -> String {
    format!(
        r#"#!/bin/sh
set -eu
if [ "$#" -lt 5 ]; then
  exit 1
fi
log_file="$1"
task_id="$2"
member="$3"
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

fn write_file_atomic(path: &Path, body: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|e| format!("create parent failed for {}: {e}", path.display()))?;

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("tmp");
    let seq = ATOMIC_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut tmp_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        tmp_file.write_all(body)?;
        tmp_file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "write temp file failed for {}: {error}",
            path.display()
        ));
    }

    if let Err(error) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "atomic rename failed for {}: {error}",
            path.display()
        ));
    }
    Ok(())
}

fn write_file_if_changed(path: &Path, body: &[u8]) -> Result<(), String> {
    if let Ok(current) = fs::read(path) {
        if current == body {
            return Ok(());
        }
    }
    write_file_atomic(path, body)
}

fn agent_settings_path(cockpit_root: &Path) -> PathBuf {
    cockpit_root.join(AGENT_SETTINGS_RELATIVE_PATH)
}

fn cockpits_dir_path(cockpit_root: &Path) -> PathBuf {
    cockpit_root.join(COCKPITS_RELATIVE_DIR)
}

fn validate_cockpit_id(id: &str) -> Result<String, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("cockpit.id must not be empty".to_string());
    }
    if id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.')
    {
        return Ok(id.to_string());
    }
    Err("cockpit.id must contain only [A-Za-z0-9._-]".to_string())
}

fn normalize_optional_cockpit_field(
    value: Option<String>,
    field: &str,
) -> Result<Option<String>, String> {
    match value {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(format!("cockpit.{field} must not be blank when set"));
            }
            Ok(Some(trimmed.to_string()))
        }
        None => Ok(None),
    }
}

fn normalize_cockpit_document(cockpit: CockpitDocument) -> Result<CockpitDocument, String> {
    let id = validate_cockpit_id(&cockpit.id)?;
    let title = cockpit.title.trim();
    if title.is_empty() {
        return Err("cockpit.title must not be empty".to_string());
    }
    let cwd = cockpit.cwd.trim();
    if cwd.is_empty() {
        return Err("cockpit.cwd must not be empty".to_string());
    }
    Ok(CockpitDocument {
        id,
        title: title.to_string(),
        cwd: cwd.to_string(),
        task_id: normalize_optional_cockpit_field(cockpit.task_id, "taskId")?,
        member: normalize_optional_cockpit_field(cockpit.member, "member")?,
    })
}

fn cockpit_file_path(cockpit_root: &Path, cockpit_id: &str) -> PathBuf {
    cockpits_dir_path(cockpit_root).join(format!("{cockpit_id}.json"))
}

fn read_cockpit_file(path: &Path) -> Result<CockpitDocument, String> {
    let body = fs::read_to_string(path)
        .map_err(|e| format!("read cockpit failed for {}: {e}", path.display()))?;
    let cockpit: CockpitDocument = serde_json::from_str(&body)
        .map_err(|e| format!("parse cockpit failed for {}: {e}", path.display()))?;
    normalize_cockpit_document(cockpit)
}

fn list_cockpits(cockpit_root: &Path) -> Result<Vec<CockpitDocument>, String> {
    let dir = cockpits_dir_path(cockpit_root);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut cockpits = Vec::new();
    for entry in fs::read_dir(&dir).map_err(|e| format!("read cockpits dir failed: {e}"))? {
        let entry = entry.map_err(|e| format!("read cockpits dir entry failed: {e}"))?;
        let path = entry.path();
        if !path.is_file() || path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        cockpits.push(read_cockpit_file(&path)?);
    }
    cockpits.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(cockpits)
}

fn create_cockpit(
    cockpit_root: &Path,
    cockpit: CockpitDocument,
) -> Result<CockpitDocument, String> {
    let cockpit = normalize_cockpit_document(cockpit)?;
    let path = cockpit_file_path(cockpit_root, &cockpit.id);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create cockpits dir failed: {e}"))?;
    }
    let body = serde_json::to_string_pretty(&cockpit)
        .map_err(|e| format!("serialize cockpit failed: {e}"))?;
    let body_with_newline = if body.ends_with('\n') {
        body.into_bytes()
    } else {
        format!("{body}\n").into_bytes()
    };
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                format!("cockpit already exists: {}", cockpit.id)
            } else {
                format!("create cockpit failed for {}: {error}", path.display())
            }
        })?;
    if let Err(error) = file
        .write_all(&body_with_newline)
        .and_then(|()| file.sync_all())
    {
        let _ = fs::remove_file(&path);
        return Err(format!(
            "write cockpit failed for {}: {error}",
            path.display()
        ));
    }
    Ok(cockpit)
}

fn delete_cockpit(cockpit_root: &Path, cockpit_id: &str) -> Result<bool, String> {
    let id = validate_cockpit_id(cockpit_id)?;
    let path = cockpit_file_path(cockpit_root, &id);
    if !path.exists() {
        return Ok(false);
    }
    fs::remove_file(&path)
        .map_err(|e| format!("delete cockpit failed for {}: {e}", path.display()))?;
    Ok(true)
}

fn validate_agent_settings(settings: &AgentSettingsDocument) -> Result<(), String> {
    if settings.version == 0 {
        return Err("settings.version must be greater than 0".to_string());
    }
    let mut seen = HashSet::new();
    for agent in &settings.agents {
        let id = agent.id.trim();
        if id.is_empty() {
            return Err("agent.id must not be empty".to_string());
        }
        if !seen.insert(id.to_string()) {
            return Err(format!("duplicate agent.id: {id}"));
        }
        if agent.name.trim().is_empty() {
            return Err(format!("agent.name must not be empty: {id}"));
        }
        if agent.command.trim().is_empty() {
            return Err(format!("agent.command must not be empty: {id}"));
        }
        for tool in &agent.tool_restrictions {
            if tool.trim().is_empty() {
                return Err(format!(
                    "agent.toolRestrictions must not contain empty value: {id}"
                ));
            }
        }
    }
    Ok(())
}

fn read_agent_settings(cockpit_root: &Path) -> Result<AgentSettingsDocument, String> {
    let path = agent_settings_path(cockpit_root);
    if !path.exists() {
        return Ok(AgentSettingsDocument::default());
    }
    let body = fs::read_to_string(&path)
        .map_err(|e| format!("read settings failed for {}: {e}", path.display()))?;
    let settings: AgentSettingsDocument = toml::from_str(&body)
        .map_err(|e| format!("parse settings failed for {}: {e}", path.display()))?;
    validate_agent_settings(&settings)?;
    Ok(settings)
}

fn write_agent_settings(
    cockpit_root: &Path,
    settings: AgentSettingsDocument,
) -> Result<AgentSettingsDocument, String> {
    validate_agent_settings(&settings)?;
    let path = agent_settings_path(cockpit_root);
    let body =
        toml::to_string_pretty(&settings).map_err(|e| format!("serialize settings failed: {e}"))?;
    let body_with_newline = if body.ends_with('\n') {
        body.into_bytes()
    } else {
        format!("{body}\n").into_bytes()
    };
    write_file_if_changed(&path, &body_with_newline)?;
    Ok(settings)
}

fn command_for_hook(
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

fn is_cockpit_hook_entry(value: &serde_json::Value) -> bool {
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

fn upsert_claude_settings(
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
        events.push(serde_json::json!({
            "hooks": [
                {
                    "type": "command",
                    "command": command_for_hook(script_path, log_file_path, task_id, member, &spec),
                }
            ]
        }));
    }

    let body = serde_json::to_vec_pretty(&serde_json::Value::Object(root))
        .map_err(|e| format!("serialize settings failed: {e}"))?;
    let mut body_with_newline = body;
    body_with_newline.push(b'\n');
    write_file_if_changed(settings_path, &body_with_newline)
}

fn validate_worktree_hook_target_dir(
    worktree_dir: &Path,
    cockpit_root: &Path,
) -> Result<(), String> {
    if !worktree_dir.exists() || !worktree_dir.is_dir() {
        return Err(format!(
            "worktree_dir must be an existing directory: {}",
            worktree_dir.display()
        ));
    }
    let canonical_target = fs::canonicalize(worktree_dir).map_err(|e| {
        format!(
            "canonicalize worktree_dir failed for {}: {e}",
            worktree_dir.display()
        )
    })?;
    let canonical_root = if cockpit_root.exists() {
        fs::canonicalize(cockpit_root).map_err(|e| {
            format!(
                "canonicalize cockpit_root failed for {}: {e}",
                cockpit_root.display()
            )
        })?
    } else {
        lexical_normalize_path(cockpit_root)
    };
    if canonical_target.starts_with(&canonical_root) {
        return Ok(());
    }

    if cockpit_root.exists() {
        if let Ok(output) =
            git_command_in_dir(&canonical_root, &["worktree", "list", "--porcelain", "-z"])
        {
            if output.status.success() {
                if let Ok(stdout) = String::from_utf8(output.stdout) {
                    if let Ok(records) = parse_git_worktree_list_porcelain(&stdout) {
                        let allowed = records.iter().any(|record| {
                            let registered =
                                normalize_comparable_path(Path::new(&record.worktree_dir));
                            canonical_target.starts_with(&registered)
                        });
                        if allowed {
                            return Ok(());
                        }
                    }
                }
            }
        }
    }

    Err(format!(
        "worktree_dir is outside managed repository and registered worktrees: {}",
        worktree_dir.display()
    ))
}

fn ensure_claude_worktree_hooks(
    worktree_dir: &Path,
    task_id: &str,
    member: &str,
    cockpit_root: &Path,
) -> Result<ClaudeWorktreeHooksResponse, String> {
    validate_monitoring_identity(task_id, member)?;
    let task_id = validate_monitoring_token(task_id, "task_id")?;
    let member = validate_monitoring_token(member, "member")?;
    validate_worktree_hook_target_dir(worktree_dir, cockpit_root)?;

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

fn is_valid_registered_transition(
    from: Option<TaskLifecycleState>,
    to: TaskLifecycleState,
) -> bool {
    match from {
        None => matches!(to, TaskLifecycleState::Sent | TaskLifecycleState::Failed),
        Some(TaskLifecycleState::Sent) => {
            matches!(
                to,
                TaskLifecycleState::Sent | TaskLifecycleState::Ack | TaskLifecycleState::Failed
            )
        }
        Some(TaskLifecycleState::Ack) => {
            matches!(
                to,
                TaskLifecycleState::Ack
                    | TaskLifecycleState::InProgress
                    | TaskLifecycleState::Failed
            )
        }
        Some(TaskLifecycleState::InProgress) => {
            matches!(
                to,
                TaskLifecycleState::InProgress
                    | TaskLifecycleState::Done
                    | TaskLifecycleState::Failed
            )
        }
        Some(TaskLifecycleState::Done) => matches!(to, TaskLifecycleState::Done),
        Some(TaskLifecycleState::Failed) => matches!(to, TaskLifecycleState::Failed),
    }
}

fn rotated_log_path(path: &Path) -> PathBuf {
    let mut raw = path.as_os_str().to_os_string();
    raw.push(".1");
    PathBuf::from(raw)
}

fn append_jsonl_event_to_path(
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

fn resolve_monitoring_log_path(file_name: &str) -> Option<PathBuf> {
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
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    Some(
        resolve_cockpit_root_from_cwd(&cwd)
            .join("logs/monitoring")
            .join(file_name),
    )
}

fn emit_monitoring_jsonl_log(tag: &str, file_name: &str, value: serde_json::Value) {
    if !cfg!(test) {
        eprintln!("[{tag}] {value}");
    }
    if let Some(path) = resolve_monitoring_log_path(file_name) {
        let _ = append_jsonl_event_to_path(&path, MONITORING_LOG_MAX_BYTES, &value);
    }
}

fn log_monitoring_event(value: serde_json::Value) {
    emit_monitoring_jsonl_log("monitoring", "lifecycle.jsonl", value);
}

fn log_monitoring_runner_event(value: serde_json::Value) {
    emit_monitoring_jsonl_log("monitoring-runner", "runner.jsonl", value);
}

fn log_linear_message_event(value: serde_json::Value) {
    emit_monitoring_jsonl_log("linear-messaging", "linear-messaging.jsonl", value);
}

fn monitoring_member_fallback() -> String {
    std::env::var("COCKPIT_MONITORING_MEMBER").unwrap_or_else(|_| "MemberA".to_string())
}

fn normalize_lifecycle_state(value: &str) -> Option<TaskLifecycleState> {
    match value.trim().to_ascii_lowercase().as_str() {
        "sent" | "queued" => Some(TaskLifecycleState::Sent),
        "ack" | "acknowledged" | "stop" | "waiting" | "human_turn" | "human-turn" => {
            Some(TaskLifecycleState::Ack)
        }
        "in_progress" | "in-progress" | "running" | "executing" | "pretooluse" | "posttooluse"
        | "tool_running" | "tool-running" => Some(TaskLifecycleState::InProgress),
        "done" | "completed" | "complete" | "finished" | "success" | "succeeded"
        | "taskcompleted" => Some(TaskLifecycleState::Done),
        "failed" | "error" | "posttoolusefailure" => Some(TaskLifecycleState::Failed),
        _ => None,
    }
}

fn tokenize_report_words(text: &str) -> Vec<String> {
    text.to_ascii_lowercase()
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'))
        .filter(|token| !token.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn classify_leading_report_tokens(tokens: &[String]) -> Option<TaskLifecycleState> {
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

fn parse_state_from_leader_report(body: &str) -> Option<TaskLifecycleState> {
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

fn parse_task_id_from_leader_report(body: &str) -> Option<String> {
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

fn json_string(value: &serde_json::Value, keys: &[&str]) -> Option<String> {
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

fn extract_task_id(path: &Path, value: &serde_json::Value) -> Option<String> {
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

fn extract_member(value: &serde_json::Value) -> String {
    json_string(value, &["member", "agent", "delegate", "assignee", "owner"])
        .unwrap_or_else(monitoring_member_fallback)
}

fn normalize_hook_lifecycle_event_kind(value: &str) -> Option<HookLifecycleEventKind> {
    match value.trim().to_ascii_lowercase().as_str() {
        "stop" | "human_turn" | "human-turn" | "waiting" | "input_wait" | "input-wait" => {
            Some(HookLifecycleEventKind::InputWait)
        }
        "pretooluse" | "posttooluse" | "tool_running" | "tool-running" | "running"
        | "executing" => Some(HookLifecycleEventKind::ToolRunning),
        "taskcompleted" | "done" | "completed" | "complete" | "finished" | "success"
        | "succeeded" => Some(HookLifecycleEventKind::Completed),
        "posttoolusefailure" | "failed" | "error" => Some(HookLifecycleEventKind::Error),
        _ => None,
    }
}

fn extract_hook_lifecycle_event(payload: &serde_json::Value) -> Option<HookLifecycleEventEnvelope> {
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

fn extract_state(value: &serde_json::Value) -> Option<TaskLifecycleState> {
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

fn build_runner_event(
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

fn collect_codex_log_files(root: &Path, out: &mut Vec<PathBuf>) {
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

fn read_runner_offsets(path: &Path) -> MonitoringRunnerOffsets {
    if let Ok(bytes) = fs::read(path) {
        if let Ok(offsets) = serde_json::from_slice::<MonitoringRunnerOffsets>(&bytes) {
            return offsets;
        }
    }
    MonitoringRunnerOffsets::default()
}

fn write_runner_offsets(path: &Path, offsets: &MonitoringRunnerOffsets) -> Result<(), String> {
    let body = serde_json::to_vec_pretty(offsets)
        .map_err(|e| format!("serialize runner offsets failed: {e}"))?;
    write_file_atomic(path, &body).map_err(|e| format!("write runner offsets failed: {e}"))
}

fn retry_delay_ms(attempt: u32) -> u64 {
    let capped = attempt.min(6);
    500 * (1_u64 << capped)
}

fn monitoring_input_dir(cwd: &Path) -> PathBuf {
    std::env::var("COCKPIT_MONITORING_INPUT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| resolve_cockpit_root_from_cwd(cwd).join("logs/codex"))
}

fn monitoring_offsets_file(cwd: &Path) -> PathBuf {
    std::env::var("COCKPIT_MONITORING_OFFSETS_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            resolve_cockpit_root_from_cwd(cwd).join("logs/monitoring/runner-offsets.json")
        })
}

fn monitoring_ignore_logs_dir() -> bool {
    std::env::var("COCKPIT_MONITORING_IGNORE_LOGS_DIR")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            v == "1" || v == "true" || v == "yes" || v == "on"
        })
        .unwrap_or(true)
}

impl PtyManager {
    fn remove_linear_route(&self, issue_id: &str, member: &str, pty_id: &str) {
        let route_key = linear_route_key(issue_id, member);
        let mut routes = lock_unpoisoned(&self.routes);
        if routes
            .get(&route_key)
            .is_some_and(|registered| registered == pty_id)
        {
            routes.remove(&route_key);
        }
    }

    fn create_session(
        &self,
        req: PtyCreateRequest,
        size: PtySize,
        route: Option<String>,
        make_emit: impl FnOnce(String) -> Box<dyn Fn(String) -> bool + Send + 'static>,
        make_on_exit: impl FnOnce(String) -> Box<dyn FnOnce() + Send + 'static>,
    ) -> Result<String, String> {
        let (session, reader) = prepare_pty_session(req, size)?;
        let closed = Arc::clone(&session.closed);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).to_string();

        {
            let mut sessions = lock_unpoisoned(&self.sessions);
            sessions.insert(id.clone(), session);
        }
        if let Some(route_key) = &route {
            let mut routes = lock_unpoisoned(&self.routes);
            routes.insert(route_key.clone(), id.clone());
        }

        let emit = make_emit(id.clone());
        let user_on_exit = make_on_exit(id.clone());
        let manager = self.clone();
        let exit_id = id.clone();
        if let Err(error) = start_pty_reader_thread(reader, closed, emit, move || {
            manager.reap_exited_session(&exit_id);
            user_on_exit();
        }) {
            let removed = {
                let mut sessions = lock_unpoisoned(&self.sessions);
                sessions.remove(&id)
            };
            if let Some(route_key) = &route {
                let mut routes = lock_unpoisoned(&self.routes);
                if routes
                    .get(route_key)
                    .is_some_and(|registered| registered == &id)
                {
                    routes.remove(route_key);
                }
            }
            if let Some(mut session) = removed {
                return Err(match session.stop() {
                    Err(cleanup) => format!("start output reader failed: {error}; {cleanup}"),
                    Ok(()) => format!("start output reader failed: {error}"),
                });
            }
            return Err(format!("start output reader failed: {error}"));
        }

        Ok(id)
    }

    fn close_session(&self, id: &str) -> Result<(), String> {
        let session = {
            let mut sessions = lock_unpoisoned(&self.sessions);
            sessions.remove(id)
        };
        let Some(mut session) = session else {
            return Ok(());
        };
        if let (Some(task_id), Some(member)) =
            (session.task_id.as_deref(), session.member.as_deref())
        {
            self.remove_linear_route(task_id, member, id);
        }
        session.stop()
    }

    fn reap_exited_session(&self, id: &str) {
        let session = {
            let mut sessions = lock_unpoisoned(&self.sessions);
            sessions.remove(id)
        };
        if let Some(mut session) = session {
            if let (Some(task_id), Some(member)) =
                (session.task_id.as_deref(), session.member.as_deref())
            {
                self.remove_linear_route(task_id, member, id);
            }
            let _ = session.stop();
        }
    }

    fn shutdown_all(&self) {
        {
            let mut routes = lock_unpoisoned(&self.routes);
            routes.clear();
        }
        let drained: Vec<PtySession> = {
            let mut sessions = lock_unpoisoned(&self.sessions);
            sessions.drain().map(|(_, session)| session).collect()
        };
        for mut session in drained {
            let _ = session.stop();
        }
    }

    fn route_linear_message(
        &self,
        msg: &NormalizedLinearMessage,
    ) -> Result<Option<String>, String> {
        let route_key = linear_route_key(&msg.issue_id, &msg.target_member);
        let pty_id = {
            let routes = lock_unpoisoned(&self.routes);
            routes.get(&route_key).cloned()
        };
        let Some(pty_id) = pty_id else {
            return Ok(None);
        };

        let mut sessions = lock_unpoisoned(&self.sessions);
        let session = sessions
            .get_mut(&pty_id)
            .ok_or_else(|| format!("pty not found for route: {}", route_key))?;
        session
            .writer
            .write_all(msg.body.as_bytes())
            .map_err(|e| format!("linear route write failed: {e}"))?;
        session
            .writer
            .write_all(b"\n")
            .map_err(|e| format!("linear route write newline failed: {e}"))?;
        session
            .writer
            .flush()
            .map_err(|e| format!("linear route flush failed: {e}"))?;

        Ok(Some(pty_id))
    }
}

impl MonitoringManager {
    fn request_stop(&self) {
        self.stop_requested.store(true, Ordering::Relaxed);
    }

    fn start_runner_if_needed(&self, app: &AppHandle) -> Result<(), String> {
        if self.stop_requested.load(Ordering::Relaxed) {
            return Ok(());
        }
        let mut started = lock_unpoisoned(&self.runner_started);
        if *started {
            return Ok(());
        }
        *started = true;
        if monitoring_ignore_logs_dir() {
            log_monitoring_runner_event(serde_json::json!({
                "event": "runner_disabled",
                "reason": "COCKPIT_MONITORING_IGNORE_LOGS_DIR=true",
            }));
            return Ok(());
        }
        let manager = self.clone();
        let app = app.clone();
        thread::spawn(move || {
            manager.run_runner_loop(app);
        });
        Ok(())
    }

    fn sleep_unless_stopped(&self, total_ms: u64) -> bool {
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

    fn run_runner_loop(&self, app: AppHandle) {
        if monitoring_ignore_logs_dir() {
            log_monitoring_runner_event(serde_json::json!({
                "event": "runner_disabled",
                "reason": "COCKPIT_MONITORING_IGNORE_LOGS_DIR=true",
            }));
            return;
        }

        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let input_dir = monitoring_input_dir(&cwd);
        let offsets_path = monitoring_offsets_file(&cwd);
        let persisted = read_runner_offsets(&offsets_path);
        let mut cursor = MonitoringRunnerCursor {
            offsets: persisted.files,
            pending: HashMap::new(),
        };

        log_monitoring_runner_event(serde_json::json!({
            "event": "runner_started",
            "cwd": cwd.to_string_lossy(),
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

    fn run_runner_cycle(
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
                let _ = app.emit("monitoring-hook", hook);
            },
        )
    }

    fn run_runner_cycle_with_emit(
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

            // Ignore pre-existing file contents on first sight to avoid replaying large historical logs.
            if !cursor.offsets.contains_key(&key) {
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

        write_runner_offsets(
            offsets_path,
            &MonitoringRunnerOffsets {
                files: cursor.offsets.clone(),
            },
        )?;
        Ok(processed_events)
    }
}

impl MonitoringState {
    fn register_definition(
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

    fn transition_registered(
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
        if !is_valid_registered_transition(current_state, req.state) {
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

    fn get_registered_lifecycle(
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

    fn ingest(&mut self, mut req: LifecycleIngestRequest, now: u64) -> LifecycleIngestResponse {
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
            let stale = record.state.is_terminal()
                || req.state.rank() < record.state.rank()
                || (req.state.rank() == record.state.rank() && req.state != record.state);
            if stale {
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

    fn ingest_runner_event(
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

    fn get_state(&self, task_id: &str, member: &str) -> Option<LifecycleStateResponse> {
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
    fn get_hook_state(&self, task_id: &str, member: &str) -> Option<HookLifecycleEvent> {
        let key = lifecycle_key(task_id, member);
        self.hook_states.get(&key).cloned()
    }
}

fn ingest_linear_comment(
    monitoring_manager: &MonitoringManager,
    pty_manager: &PtyManager,
    comment: LinearCommentEnvelope,
    fallback_source: &str,
) -> Result<LinearMessageIngestResponse, String> {
    let message = normalize_linear_comment(comment, fallback_source).map_err(|e| e.to_string())?;

    {
        let mut state = lock_unpoisoned(&monitoring_manager.state);
        if state.seen_linear_event_keys.contains(&message.event_key) {
            let response = LinearMessageIngestResponse {
                decision: LinearMessageDecision::Duplicate,
                issue_id: message.issue_id.clone(),
                target_member: message.target_member.clone(),
                normalized_body: message.body.clone(),
                source: message.source.clone(),
                pty_id: None,
                event_key: message.event_key.clone(),
            };
            log_linear_message_event(serde_json::json!({
                "event": "linear_comment_ingest",
                "decision": response.decision,
                "issue_id": response.issue_id,
                "target_member": response.target_member,
                "source": response.source,
                "event_key": response.event_key,
                "reason": "duplicate",
            }));
            return Ok(response);
        }
        state
            .seen_linear_event_keys
            .insert(message.event_key.clone());
    }

    let routed_pty_id = pty_manager.route_linear_message(&message)?;
    let decision = if routed_pty_id.is_some() {
        LinearMessageDecision::Delivered
    } else {
        LinearMessageDecision::Unroutable
    };

    let response = LinearMessageIngestResponse {
        decision,
        issue_id: message.issue_id.clone(),
        target_member: message.target_member.clone(),
        normalized_body: message.body.clone(),
        source: message.source.clone(),
        pty_id: routed_pty_id.clone(),
        event_key: message.event_key.clone(),
    };
    log_linear_message_event(serde_json::json!({
        "event": "linear_comment_ingest",
        "decision": response.decision,
        "issue_id": response.issue_id,
        "target_member": response.target_member,
        "source": response.source,
        "pty_id": response.pty_id,
        "event_key": response.event_key,
    }));
    Ok(response)
}

#[tauri::command]
fn claude_prepare_worktree_hooks(
    req: ClaudeWorktreeHooksRequest,
) -> Result<ClaudeWorktreeHooksResponse, String> {
    let current_dir =
        std::env::current_dir().map_err(|e| format!("resolve current_dir failed: {e}"))?;
    let cockpit_root = resolve_cockpit_root_from_cwd(&current_dir);
    let raw_worktree_dir = PathBuf::from(req.worktree_dir.trim());
    let worktree_dir = if raw_worktree_dir.is_absolute() {
        raw_worktree_dir
    } else {
        cockpit_root.join(raw_worktree_dir)
    };
    ensure_claude_worktree_hooks(&worktree_dir, &req.task_id, &req.member, &cockpit_root)
}

#[tauri::command]
fn agent_settings_get(req: AgentSettingsGetRequest) -> Result<AgentSettingsDocument, String> {
    let _ = req;
    let cockpit_root =
        std::env::current_dir().map_err(|e| format!("resolve current_dir failed: {e}"))?;
    read_agent_settings(&cockpit_root)
}

#[tauri::command]
fn agent_settings_save(req: AgentSettingsSaveRequest) -> Result<AgentSettingsDocument, String> {
    let cockpit_root =
        std::env::current_dir().map_err(|e| format!("resolve current_dir failed: {e}"))?;
    write_agent_settings(&cockpit_root, req.settings)
}

#[tauri::command]
fn cockpit_list(req: CockpitListRequest) -> Result<Vec<CockpitDocument>, String> {
    let _ = req;
    let cockpit_root =
        std::env::current_dir().map_err(|e| format!("resolve current_dir failed: {e}"))?;
    list_cockpits(&cockpit_root)
}

#[tauri::command]
fn cockpit_create(req: CockpitCreateRequest) -> Result<CockpitDocument, String> {
    let cockpit_root =
        std::env::current_dir().map_err(|e| format!("resolve current_dir failed: {e}"))?;
    create_cockpit(&cockpit_root, req.cockpit)
}

#[tauri::command]
fn cockpit_delete(req: CockpitDeleteRequest) -> Result<CockpitDeleteResponse, String> {
    let cockpit_root =
        std::env::current_dir().map_err(|e| format!("resolve current_dir failed: {e}"))?;
    let id = validate_cockpit_id(&req.id)?;
    let removed = delete_cockpit(&cockpit_root, &id)?;
    Ok(CockpitDeleteResponse { id, removed })
}

impl PtySession {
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

#[tauri::command]
fn pty_create(
    app: AppHandle,
    manager: State<'_, PtyManager>,
    req: PtyCreateRequest,
) -> Result<PtyCreateResponse, String> {
    let size = make_pty_size(req.cols, req.rows)?;
    let route = if let (Some(task_id), Some(member)) = (&req.task_id, &req.member) {
        validate_monitoring_identity(task_id, member)?;
        if let Some(cwd) = &req.cwd {
            let current_dir =
                std::env::current_dir().map_err(|e| format!("resolve current_dir failed: {e}"))?;
            let cockpit_root = resolve_cockpit_root_from_cwd(&current_dir);
            let target_dir = if Path::new(cwd).is_absolute() {
                PathBuf::from(cwd)
            } else {
                cockpit_root.join(cwd)
            };
            ensure_claude_worktree_hooks(&target_dir, task_id, member, &cockpit_root)?;
        }
        Some(linear_route_key(task_id, member))
    } else {
        None
    };

    let app_for_output = app.clone();
    let app_for_exit = app;
    let id = manager.create_session(
        req,
        size,
        route,
        move |event_id| {
            Box::new(move |data| {
                app_for_output
                    .emit(
                        "pty-output",
                        PtyOutputEvent {
                            id: event_id.clone(),
                            data,
                        },
                    )
                    .is_ok()
            })
        },
        move |exit_id| {
            Box::new(move || {
                let _ = app_for_exit.emit("pty-exit", PtyExitEvent { id: exit_id });
            })
        },
    )?;
    Ok(PtyCreateResponse { id })
}

fn prepare_pty_session(
    req: PtyCreateRequest,
    size: PtySize,
) -> Result<(PtySession, Box<dyn Read + Send>), String> {
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(size)
        .map_err(|e| format!("openpty failed: {e}"))?;

    let command = req.command.unwrap_or_else(default_shell);
    let mut command_builder = CommandBuilder::new(command);
    if let Some(args) = req.args {
        for arg in args {
            command_builder.arg(arg);
        }
    }
    if let Some(cwd) = req.cwd {
        command_builder.cwd(cwd);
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
        .spawn_command(command_builder)
        .map_err(|e| format!("spawn failed: {e}"))?;
    drop(pair.slave);

    let session = PtySession {
        master: pair.master,
        writer,
        child,
        closed: Arc::new(AtomicBool::new(false)),
        task_id: req.task_id,
        member: req.member,
    };
    Ok((session, reader))
}

fn start_pty_reader_thread(
    mut reader: Box<dyn Read + Send>,
    closed: Arc<AtomicBool>,
    emit: impl Fn(String) -> bool + Send + 'static,
    on_exit: impl FnOnce() + Send + 'static,
) -> Result<(), std::io::Error> {
    thread::Builder::new()
        .name("pty-output".into())
        .spawn(move || {
            let mut buffer = [0_u8; 8192];
            let mut pending = Vec::with_capacity(4);
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) if !closed.load(Ordering::Relaxed) => {
                        let decoded = decode_utf8_stream_chunk(&mut pending, &buffer[..n], false);
                        if !decoded.is_empty() && !emit(decoded) {
                            break;
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    _ => break,
                }
            }
            if !pending.is_empty() && !closed.load(Ordering::Relaxed) {
                let tail = decode_utf8_stream_chunk(&mut pending, &[], true);
                if !tail.is_empty() {
                    let _ = emit(tail);
                }
            }
            on_exit();
        })
        .map(|_| ())
}

#[cfg(test)]
fn spawn_pty_session(
    req: PtyCreateRequest,
    size: PtySize,
    emit: impl Fn(String) -> bool + Send + 'static,
) -> Result<PtySession, String> {
    let (mut session, reader) = prepare_pty_session(req, size)?;
    let closed = Arc::clone(&session.closed);
    if let Err(error) = start_pty_reader_thread(reader, closed, emit, || {}) {
        return Err(match session.stop() {
            Err(cleanup) => format!("start output reader failed: {error}; {cleanup}"),
            Ok(()) => format!("start output reader failed: {error}"),
        });
    }
    Ok(session)
}

#[tauri::command]
fn pty_write(manager: State<'_, PtyManager>, req: PtyWriteRequest) -> Result<(), String> {
    let mut sessions = lock_unpoisoned(&manager.sessions);
    let session = sessions
        .get_mut(&req.id)
        .ok_or_else(|| format!("pty not found: {}", req.id))?;

    session
        .writer
        .write_all(req.data.as_bytes())
        .map_err(|e| format!("write failed: {e}"))?;
    session
        .writer
        .flush()
        .map_err(|e| format!("flush failed: {e}"))?;
    Ok(())
}

#[tauri::command]
fn pty_resize(manager: State<'_, PtyManager>, req: PtyResizeRequest) -> Result<(), String> {
    let mut sessions = lock_unpoisoned(&manager.sessions);
    let session = sessions
        .get_mut(&req.id)
        .ok_or_else(|| format!("pty not found: {}", req.id))?;

    session
        .master
        .resize(make_pty_size(req.cols, req.rows)?)
        .map_err(|e| format!("resize failed: {e}"))?;
    Ok(())
}

#[tauri::command]
fn pty_close(manager: State<'_, PtyManager>, req: PtyCloseRequest) -> Result<(), String> {
    manager.close_session(&req.id)
}

#[tauri::command]
fn worktree_create(req: WorktreeCreateRequest) -> Result<WorktreeLifecycleResponse, String> {
    let branch = validate_worktree_branch(&req.branch)?;
    let repo_root = ensure_git_root()?;
    let _deletehook = req
        .deletehook
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let (worktree_dir, created) = ensure_worktree_created(
        &repo_root,
        &branch,
        &req.basedir,
        req.copyignored.unwrap_or(false),
        req.hook.as_deref(),
    )?;
    let title = branch.clone();
    Ok(WorktreeLifecycleResponse {
        branch,
        worktree_dir: worktree_dir.to_string_lossy().to_string(),
        title,
        created,
        exists: worktree_dir.exists(),
        opened: false,
    })
}

#[tauri::command]
fn worktree_open(
    manager: State<'_, WorktreeManager>,
    req: WorktreeOpenRequest,
) -> Result<WorktreeLifecycleResponse, String> {
    let branch = validate_worktree_branch(&req.branch)?;
    let repo_root = ensure_git_root()?;
    let (worktree_dir, created) = ensure_worktree_created(
        &repo_root,
        &branch,
        &req.basedir,
        req.copyignored.unwrap_or(false),
        req.hook.as_deref(),
    )?;
    let key = normalize_comparable_path(&worktree_dir)
        .to_string_lossy()
        .to_string();
    let title = branch.clone();
    let mut sessions = lock_unpoisoned(&manager.sessions);
    sessions.insert(
        key.clone(),
        WorktreeSession {
            key: key.clone(),
            branch: branch.clone(),
            worktree_dir: key.clone(),
            title: title.clone(),
            deletehook: req
                .deletehook
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
        },
    );
    Ok(WorktreeLifecycleResponse {
        branch,
        worktree_dir: key,
        title,
        created,
        exists: worktree_dir.exists(),
        opened: true,
    })
}

#[tauri::command]
fn worktree_close(
    manager: State<'_, WorktreeManager>,
    req: WorktreeCloseRequest,
) -> Result<WorktreeCloseResponse, String> {
    let branch = validate_worktree_branch(&req.branch)?;
    let repo_root = ensure_git_root()?;
    let worktree_dir = resolve_worktree_dir(&req.basedir, &branch)?;
    let key = normalize_comparable_path(&worktree_dir)
        .to_string_lossy()
        .to_string();
    let session = {
        let mut sessions = lock_unpoisoned(&manager.sessions);
        sessions.remove(&key)
    };
    let title = session
        .as_ref()
        .map(|record| record.title.clone())
        .unwrap_or_else(|| branch.clone());
    let removed = if req.delete_on_close.unwrap_or(false) {
        remove_worktree_for_branch(
            &repo_root,
            &worktree_dir,
            &branch,
            session
                .as_ref()
                .and_then(|record| record.deletehook.as_deref()),
            req.force.unwrap_or(false),
        )?
    } else {
        false
    };
    Ok(WorktreeCloseResponse {
        branch,
        worktree_dir: key,
        title,
        removed,
    })
}

#[tauri::command]
fn worktree_delete(req: WorktreeDeleteRequest) -> Result<WorktreeDeleteResponse, String> {
    let branch = validate_worktree_branch(&req.branch)?;
    let repo_root = ensure_git_root()?;
    let worktree_dir = resolve_worktree_dir(&req.basedir, &branch)?;
    let removed = remove_worktree_for_branch(
        &repo_root,
        &worktree_dir,
        &branch,
        req.deletehook.as_deref(),
        req.force.unwrap_or(false),
    )?;
    Ok(WorktreeDeleteResponse {
        branch: branch.clone(),
        worktree_dir: normalize_comparable_path(&worktree_dir)
            .to_string_lossy()
            .to_string(),
        title: branch,
        removed,
    })
}

#[tauri::command]
fn worktree_list(
    manager: State<'_, WorktreeManager>,
    req: WorktreeListRequest,
) -> Result<Vec<WorktreeListItem>, String> {
    let repo_root = ensure_git_root()?;
    let basedir = resolve_basedir(&req.basedir)?;
    let opened_sessions = lock_unpoisoned(&manager.sessions)
        .keys()
        .cloned()
        .collect::<HashSet<_>>();
    list_worktrees(&repo_root, &basedir, &opened_sessions)
}

#[tauri::command]
fn worktree_title_info(req: WorktreeTitleInfoRequest) -> Result<WorktreeLifecycleResponse, String> {
    let branch = validate_worktree_branch(&req.branch)?;
    let worktree_dir = resolve_worktree_dir(&req.basedir, &branch)?;
    let title = branch.clone();
    Ok(WorktreeLifecycleResponse {
        branch,
        worktree_dir: worktree_dir.to_string_lossy().to_string(),
        title,
        created: false,
        exists: worktree_dir.exists(),
        opened: false,
    })
}

#[tauri::command]
fn monitoring_ingest_lifecycle_event(
    app: AppHandle,
    manager: State<'_, MonitoringManager>,
    req: LifecycleIngestRequest,
) -> Result<LifecycleIngestResponse, String> {
    validate_monitoring_identity(&req.task_id, &req.member)?;
    let mut state = lock_unpoisoned(&manager.state);
    let response = state.ingest(req, now_millis());
    let _ = app.emit("monitoring-lifecycle", &response);
    Ok(response)
}

#[tauri::command]
fn monitoring_get_lifecycle_state(
    manager: State<'_, MonitoringManager>,
    req: LifecycleStateQueryRequest,
) -> Result<Option<LifecycleStateResponse>, String> {
    let state = lock_unpoisoned(&manager.state);
    Ok(state.get_state(&req.task_id, &req.member))
}

#[tauri::command]
fn task_register_definition(
    manager: State<'_, MonitoringManager>,
    req: TaskRegistrationRequest,
) -> Result<TaskLifecycleSnapshot, String> {
    let mut state = lock_unpoisoned(&manager.state);
    state.register_definition(req)
}

#[tauri::command]
fn task_transition_lifecycle(
    manager: State<'_, MonitoringManager>,
    req: TaskLifecycleTransitionRequest,
) -> Result<TaskLifecycleSnapshot, String> {
    let mut state = lock_unpoisoned(&manager.state);
    state.transition_registered(req, now_millis())
}

#[tauri::command]
fn task_get_lifecycle(
    manager: State<'_, MonitoringManager>,
    req: TaskLifecycleLookupRequest,
) -> Result<TaskLifecycleSnapshot, String> {
    let state = lock_unpoisoned(&manager.state);
    state.get_registered_lifecycle(req)
}

#[tauri::command]
fn linear_ingest_webhook_comment(
    monitoring_manager: State<'_, MonitoringManager>,
    pty_manager: State<'_, PtyManager>,
    req: LinearCommentEnvelope,
) -> Result<LinearMessageIngestResponse, String> {
    ingest_linear_comment(&monitoring_manager, &pty_manager, req, "webhook")
}

#[tauri::command]
fn linear_ingest_poll_comments(
    monitoring_manager: State<'_, MonitoringManager>,
    pty_manager: State<'_, PtyManager>,
    req: LinearPollIngestRequest,
) -> Result<Vec<LinearMessageIngestResponse>, String> {
    let mut responses = Vec::with_capacity(req.comments.len());
    for comment in req.comments {
        responses.push(ingest_linear_comment(
            &monitoring_manager,
            &pty_manager,
            comment,
            "polling",
        )?);
    }
    Ok(responses)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let monitoring_manager = MonitoringManager::default();
    let app = tauri::Builder::default()
        .on_menu_event(|app, event| {
            if !cfg!(debug_assertions) {
                return;
            }
            if let Some(window) = app.get_webview_window("main") {
                if event.id() == DEV_MENU_ID_RELOAD {
                    let _ = window.eval("window.location.reload()");
                } else if event.id() == DEV_MENU_ID_OPEN_DEVTOOLS {
                    window.open_devtools();
                }
            }
        })
        .manage(PtyManager::default())
        .manage(WorktreeManager::default())
        .manage(monitoring_manager)
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            if cfg!(debug_assertions) {
                setup_developer_menu(app.handle())?;
            }
            let manager = app.state::<MonitoringManager>();
            manager.start_runner_if_needed(app.handle())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            greet,
            pty_create,
            pty_write,
            pty_resize,
            pty_close,
            worktree_create,
            worktree_open,
            worktree_close,
            worktree_delete,
            worktree_list,
            worktree_title_info,
            claude_prepare_worktree_hooks,
            agent_settings_get,
            agent_settings_save,
            cockpit_list,
            cockpit_create,
            cockpit_delete,
            monitoring_ingest_lifecycle_event,
            monitoring_get_lifecycle_state,
            task_register_definition,
            task_transition_lifecycle,
            task_get_lifecycle,
            linear_ingest_webhook_comment,
            linear_ingest_poll_comments
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|app_handle, event| {
        if matches!(event, RunEvent::Exit) {
            app_handle.state::<MonitoringManager>().request_stop();
            app_handle.state::<PtyManager>().shutdown_all();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::{fs, fs::File, io::Write, process::Command};

    static TEST_TEMP_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEST_TEMP_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "agent-cockpit-test-{prefix}-{}-{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn uncreated(prefix: &str) -> Self {
            let seq = TEST_TEMP_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "agent-cockpit-test-{prefix}-{}-{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            Self { path }
        }
    }

    impl std::ops::Deref for TempDirGuard {
        type Target = Path;

        fn deref(&self) -> &Self::Target {
            &self.path
        }
    }

    impl AsRef<Path> for TempDirGuard {
        fn as_ref(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn pty_rejects_empty_dimensions() {
        assert!(make_pty_size(80, 0).is_err());
        assert!(make_pty_size(0, 24).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn pty_session_delivers_output_and_reaps_the_child() {
        let (send, receive) = std::sync::mpsc::channel();
        let size = make_pty_size(80, 24).unwrap();
        let request = PtyCreateRequest {
            cols: 80,
            rows: 24,
            command: Some("sh".into()),
            args: Some(vec![
                "-c".into(),
                "printf 'cockpit fixture\n'; read line".into(),
            ]),
            cwd: None,
            task_id: None,
            member: None,
        };
        let mut session =
            spawn_pty_session(request, size, move |chunk| send.send(chunk).is_ok()).unwrap();

        let mut output = String::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !output.contains("cockpit fixture") {
            match receive
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            {
                Ok(chunk) => output.push_str(&chunk),
                Err(_) => break,
            }
        }
        session.stop().unwrap();
        assert!(output.contains("cockpit fixture"), "{output:?}");
        assert!(session.child.try_wait().unwrap().is_some());
        assert!(session.stop().is_ok());
    }

    #[test]
    fn pty_create_request_deserializes_camel_case_and_snake_case_alias() {
        let camel: PtyCreateRequest = serde_json::from_str(
            r#"{"cols":120,"rows":36,"cwd":"/tmp/wt","taskId":"CON-101","member":"MemberA"}"#,
        )
        .expect("camelCase taskId should deserialize");
        assert_eq!(camel.cols, 120);
        assert_eq!(camel.rows, 36);
        assert_eq!(camel.cwd.as_deref(), Some("/tmp/wt"));
        assert_eq!(camel.task_id.as_deref(), Some("CON-101"));
        assert_eq!(camel.member.as_deref(), Some("MemberA"));

        let snake: PtyCreateRequest =
            serde_json::from_str(r#"{"cols":80,"rows":24,"task_id":"CON-102","member":"MemberB"}"#)
                .expect("snake_case task_id alias should deserialize");
        assert_eq!(snake.task_id.as_deref(), Some("CON-102"));
        assert_eq!(snake.member.as_deref(), Some("MemberB"));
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

    #[cfg(unix)]
    #[test]
    fn pty_close_removes_session_and_route_even_when_stop_fails() {
        let manager = PtyManager::default();
        let size = make_pty_size(80, 24).unwrap();
        let pair = native_pty_system().openpty(size).unwrap();
        let writer = pair.master.take_writer().unwrap();
        drop(pair.slave);

        let id = "failing-1".to_string();
        let route_key = linear_route_key("CON-50", "MemberA");
        lock_unpoisoned(&manager.sessions).insert(
            id.clone(),
            PtySession {
                master: pair.master,
                writer,
                child: Box::new(FailingStopChild),
                closed: Arc::new(AtomicBool::new(false)),
                task_id: Some("CON-50".to_string()),
                member: Some("MemberA".to_string()),
            },
        );
        lock_unpoisoned(&manager.routes).insert(route_key.clone(), id.clone());

        let result = manager.close_session(&id);
        assert!(result.is_err());
        assert!(!lock_unpoisoned(&manager.sessions).contains_key(&id));
        assert!(!lock_unpoisoned(&manager.routes).contains_key(&route_key));
    }

    #[cfg(unix)]
    #[test]
    fn pty_manager_reaps_spontaneous_exit_and_clears_route() {
        let manager = PtyManager::default();
        let size = make_pty_size(80, 24).unwrap();
        let route_key = linear_route_key("CON-51", "MemberA");
        let (exit_tx, exit_rx) = std::sync::mpsc::channel();

        let id = manager
            .create_session(
                PtyCreateRequest {
                    cols: 80,
                    rows: 24,
                    command: Some("sh".into()),
                    args: Some(vec!["-c".into(), "printf 'bye\n'".into()]),
                    cwd: None,
                    task_id: Some("CON-51".into()),
                    member: Some("MemberA".into()),
                },
                size,
                Some(route_key.clone()),
                |_| Box::new(|_| true),
                move |exited_id| {
                    Box::new(move || {
                        let _ = exit_tx.send(exited_id);
                    })
                },
            )
            .unwrap();

        let exited_id = exit_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("reader thread should emit exit notification");
        assert_eq!(exited_id, id);
        assert!(!lock_unpoisoned(&manager.sessions).contains_key(&id));
        assert!(!lock_unpoisoned(&manager.routes).contains_key(&route_key));
    }

    #[cfg(unix)]
    #[test]
    fn pty_manager_shutdown_all_stops_active_sessions_and_clears_routes() {
        let manager = PtyManager::default();
        let size = make_pty_size(80, 24).unwrap();
        let route_key = linear_route_key("CON-52", "MemberB");
        let (exit_tx, exit_rx) = std::sync::mpsc::channel();

        let id = manager
            .create_session(
                PtyCreateRequest {
                    cols: 80,
                    rows: 24,
                    command: Some("sh".into()),
                    args: Some(vec!["-c".into(), "sleep 30".into()]),
                    cwd: None,
                    task_id: Some("CON-52".into()),
                    member: Some("MemberB".into()),
                },
                size,
                Some(route_key.clone()),
                |_| Box::new(|_| true),
                move |exited_id| {
                    Box::new(move || {
                        let _ = exit_tx.send(exited_id);
                    })
                },
            )
            .unwrap();

        assert!(lock_unpoisoned(&manager.sessions).contains_key(&id));
        assert!(lock_unpoisoned(&manager.routes).contains_key(&route_key));

        manager.shutdown_all();
        assert!(lock_unpoisoned(&manager.sessions).is_empty());
        assert!(lock_unpoisoned(&manager.routes).is_empty());
        let exited_id = exit_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("shutdown_all should terminate child and trigger exit");
        assert_eq!(exited_id, id);
    }

    #[test]
    fn lock_unpoisoned_recovers_poisoned_mutex() {
        let mutex = Arc::new(Mutex::new(vec![1_u32, 2]));
        let poisoned_ref = Arc::clone(&mutex);
        let _ = std::panic::catch_unwind(move || {
            let mut guard = poisoned_ref.lock().unwrap();
            guard.push(3);
            panic!("simulated thread panic");
        });
        assert!(mutex.is_poisoned());
        let guard = lock_unpoisoned(&mutex);
        assert_eq!(*guard, vec![1, 2, 3]);
    }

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

    fn registration_req() -> TaskRegistrationRequest {
        TaskRegistrationRequest {
            task_id: "CON-94".to_string(),
            member: "MemberB".to_string(),
            title: Some("Task definition".to_string()),
            dedupe_key: Some("CON-94:MemberB".to_string()),
        }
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

    #[test]
    fn registered_lifecycle_rejects_out_of_order_transition() {
        let mut monitoring = MonitoringState::default();
        monitoring.register_definition(registration_req()).unwrap();

        let err = monitoring
            .transition_registered(
                TaskLifecycleTransitionRequest {
                    task_id: "CON-94".to_string(),
                    member: "MemberB".to_string(),
                    state: TaskLifecycleState::Done,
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

    fn sample_agent_settings() -> AgentSettingsDocument {
        AgentSettingsDocument {
            version: AGENT_SETTINGS_VERSION,
            agents: vec![
                AgentSettings {
                    id: "leader".to_string(),
                    name: "Leader".to_string(),
                    command: "codex".to_string(),
                    system_prompt: Some("coordinate and dispatch".to_string()),
                    tool_restrictions: vec!["git".to_string(), "cargo".to_string()],
                },
                AgentSettings {
                    id: "member-b".to_string(),
                    name: "MemberB".to_string(),
                    command: "codex".to_string(),
                    system_prompt: None,
                    tool_restrictions: Vec::new(),
                },
            ],
        }
    }

    #[test]
    fn agent_settings_defaults_when_file_missing() {
        let root = TempDirGuard::uncreated("con29-agent-settings-missing");
        let loaded = read_agent_settings(&root).unwrap();
        assert_eq!(loaded, AgentSettingsDocument::default());
    }

    #[test]
    fn agent_settings_roundtrip_toml_persistence() {
        let root = TempDirGuard::new("con29-agent-settings-roundtrip");
        let saved = write_agent_settings(&root, sample_agent_settings()).unwrap();
        let loaded = read_agent_settings(&root).unwrap();
        assert_eq!(loaded, saved);
        assert!(agent_settings_path(&root).exists());
    }

    #[test]
    fn agent_settings_rejects_duplicate_ids() {
        let root = TempDirGuard::new("con29-agent-settings-dup");
        let mut settings = sample_agent_settings();
        settings.agents[1].id = "leader".to_string();
        let err = write_agent_settings(&root, settings).unwrap_err();
        assert!(err.contains("duplicate agent.id"));
    }

    #[test]
    fn agent_settings_rejects_blank_fields() {
        let root = TempDirGuard::new("con29-agent-settings-invalid");
        let mut settings = sample_agent_settings();
        settings.agents[0].command = " ".to_string();
        settings.agents[1].tool_restrictions.push("  ".to_string());
        let err = write_agent_settings(&root, settings).unwrap_err();
        assert!(err.contains("agent.command must not be empty"));
    }

    #[test]
    fn agent_settings_read_reports_parse_error_for_invalid_toml() {
        let root = TempDirGuard::new("con29-agent-settings-parse");
        let settings_path = agent_settings_path(&root);
        fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        fs::write(&settings_path, "version = \n[[agents]]\nid = [").unwrap();
        let err = read_agent_settings(&root).unwrap_err();
        assert!(err.contains("parse settings failed"));
    }

    fn sample_cockpit() -> CockpitDocument {
        CockpitDocument {
            id: "con-103-main".to_string(),
            title: "CON-103 cockpit".to_string(),
            cwd: "/tmp/repo/.wt/con-103".to_string(),
            task_id: Some("CON-103".to_string()),
            member: Some("MemberA".to_string()),
        }
    }

    #[test]
    fn cockpit_list_defaults_when_dir_missing() {
        let root = TempDirGuard::uncreated("con103-cockpits-missing");
        let listed = list_cockpits(&root).unwrap();
        assert!(listed.is_empty());
    }

    #[test]
    fn cockpit_create_persists_and_list_sorts() {
        let root = TempDirGuard::new("con103-cockpits-roundtrip");
        let first = create_cockpit(
            &root,
            CockpitDocument {
                id: "con-103-b".to_string(),
                ..sample_cockpit()
            },
        )
        .unwrap();
        let second = create_cockpit(
            &root,
            CockpitDocument {
                id: "con-103-a".to_string(),
                ..sample_cockpit()
            },
        )
        .unwrap();

        assert_eq!(first.id, "con-103-b");
        assert_eq!(second.id, "con-103-a");
        let listed = list_cockpits(&root).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, "con-103-a");
        assert_eq!(listed[1].id, "con-103-b");
        assert!(cockpit_file_path(&root, "con-103-a").exists());
    }

    #[test]
    fn cockpit_create_rejects_invalid_and_duplicate_inputs() {
        let root = TempDirGuard::new("con103-cockpits-invalid");

        let err = create_cockpit(
            &root,
            CockpitDocument {
                id: "bad/id".to_string(),
                ..sample_cockpit()
            },
        )
        .unwrap_err();
        assert!(err.contains("cockpit.id must contain only"));

        let _ = create_cockpit(&root, sample_cockpit()).unwrap();
        let err = create_cockpit(&root, sample_cockpit()).unwrap_err();
        assert!(err.contains("cockpit already exists"));
    }

    #[test]
    fn cockpit_delete_removes_file_and_is_idempotent() {
        let root = TempDirGuard::new("con103-cockpits-delete");
        let cockpit = create_cockpit(&root, sample_cockpit()).unwrap();
        assert!(cockpit_file_path(&root, &cockpit.id).exists());

        let removed = delete_cockpit(&root, &cockpit.id).unwrap();
        assert!(removed);
        assert!(!cockpit_file_path(&root, &cockpit.id).exists());

        let removed_again = delete_cockpit(&root, &cockpit.id).unwrap();
        assert!(!removed_again);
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
            assert!(
                event
                    .hook_event
                    .as_ref()
                    .and_then(|value| value.raw_hook_event.as_deref())
                    .is_some()
            );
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

    fn run_cmd(cwd: &Path, cmd: &str, args: &[&str]) {
        let output = Command::new(cmd)
            .current_dir(cwd)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{} {:?} failed: {}",
            cmd,
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn init_temp_repo(prefix: &str) -> TempDirGuard {
        let root = TempDirGuard::new(prefix);
        run_cmd(&root, "git", &["init"]);
        run_cmd(&root, "git", &["config", "user.email", "test@example.com"]);
        run_cmd(&root, "git", &["config", "user.name", "tester"]);
        fs::write(root.join("README.md"), "seed\n").unwrap();
        run_cmd(&root, "git", &["add", "README.md"]);
        run_cmd(&root, "git", &["commit", "-m", "init"]);
        root
    }

    #[test]
    fn worktree_slug_replaces_separators() {
        assert_eq!(worktree_slug("feature/demo"), "feature-demo");
        assert_eq!(worktree_slug("feature\\demo"), "feature-demo");
    }

    #[test]
    fn validate_worktree_branch_rejects_option_injection_and_invalid_refs() {
        for invalid in [
            "",
            "   ",
            ".",
            "..",
            "@",
            "-f",
            "--orphan=evil",
            "feat/../etc",
            "feat..bar",
            "feat@{0}",
            "feat~1",
            "feat^2",
            "feat:sub",
            "feat?sub",
            "feat*sub",
            "feat[0]",
            "feat\\sub",
            "feat name",
            "feat\nname",
            "/feature",
            "feature/",
            "feature.",
            "feature.lock",
            "feature/.hidden",
            "feature/sub.lock",
            "feature//sub",
        ] {
            assert!(
                validate_worktree_branch(invalid).is_err(),
                "expected branch {invalid:?} to be rejected"
            );
        }

        assert_eq!(
            validate_worktree_branch("feature/con-101_ok").unwrap(),
            "feature/con-101_ok"
        );
    }

    #[test]
    fn worktree_slug_collision_between_distinct_branches_is_rejected() {
        let repo_root = init_temp_repo("p03-slug-collision");
        let basedir = repo_root.join(".wt");
        fs::create_dir_all(&basedir).unwrap();

        let (first_dir, created) = ensure_worktree_created(
            &repo_root,
            "feature/foo",
            basedir.to_str().unwrap(),
            false,
            None,
        )
        .unwrap();
        assert!(created);

        let reuse_same = ensure_worktree_created(
            &repo_root,
            "feature/foo",
            basedir.to_str().unwrap(),
            false,
            None,
        )
        .unwrap();
        assert!(!reuse_same.1);
        assert_eq!(reuse_same.0, first_dir);

        let collision_err = ensure_worktree_created(
            &repo_root,
            "feature-foo",
            basedir.to_str().unwrap(),
            false,
            None,
        )
        .unwrap_err();
        assert!(
            collision_err.contains("worktree directory collision"),
            "{collision_err}"
        );

        let delete_collision_err =
            remove_worktree_for_branch(&repo_root, &first_dir, "feature-foo", None, true)
                .unwrap_err();
        assert!(
            delete_collision_err.contains("worktree directory collision"),
            "{delete_collision_err}"
        );
        assert!(first_dir.exists());

        let _ =
            remove_worktree_for_branch(&repo_root, &first_dir, "feature/foo", None, true).unwrap();
        let _ = fs::remove_dir_all(&repo_root);
    }

    #[cfg(unix)]
    #[test]
    fn copy_ignored_entries_skips_symlinks_and_heavy_build_artifacts() {
        let repo_root = init_temp_repo("p03-copyignored");
        fs::write(
            repo_root.join(".gitignore"),
            ".env\nsecrets/\nnode_modules/\ntarget/\nsrc-tauri/target/\n.direnv/\ndist/\nlogs/\n.wt/\n",
        )
        .unwrap();
        run_cmd(&repo_root, "git", &["add", ".gitignore"]);
        run_cmd(&repo_root, "git", &["commit", "-m", "add gitignore"]);

        fs::write(repo_root.join(".env"), "API_KEY=local\n").unwrap();
        fs::create_dir_all(repo_root.join("secrets")).unwrap();
        fs::write(repo_root.join("secrets/local.txt"), "ok\n").unwrap();
        // Circular directory symlink inside ignored directory
        std::os::unix::fs::symlink("..", repo_root.join("secrets/loop")).unwrap();
        // File symlink pointing outside repo
        std::os::unix::fs::symlink("/etc/hosts", repo_root.join("secrets/outside")).unwrap();

        fs::create_dir_all(repo_root.join("node_modules/pkg")).unwrap();
        fs::write(repo_root.join("node_modules/pkg/index.js"), "heavy").unwrap();
        fs::create_dir_all(repo_root.join("src-tauri/target/debug")).unwrap();
        fs::write(repo_root.join("src-tauri/target/debug/bin"), "heavy").unwrap();
        fs::create_dir_all(repo_root.join(".direnv")).unwrap();
        fs::write(repo_root.join(".direnv/cache"), "heavy").unwrap();

        let basedir = repo_root.join(".wt");
        let (worktree_dir, created) = ensure_worktree_created(
            &repo_root,
            "feature/copy-safe",
            basedir.to_str().unwrap(),
            true,
            None,
        )
        .unwrap();
        assert!(created);
        assert_eq!(
            fs::read_to_string(worktree_dir.join(".env")).unwrap(),
            "API_KEY=local\n"
        );
        assert_eq!(
            fs::read_to_string(worktree_dir.join("secrets/local.txt")).unwrap(),
            "ok\n"
        );
        assert!(fs::symlink_metadata(worktree_dir.join("secrets/loop")).is_err());
        assert!(fs::symlink_metadata(worktree_dir.join("secrets/outside")).is_err());
        assert!(!worktree_dir.join("node_modules").exists());
        assert!(!worktree_dir.join("src-tauri/target").exists());
        assert!(!worktree_dir.join(".direnv").exists());

        let _ = remove_worktree(&repo_root, &worktree_dir, None, true);
        let _ = fs::remove_dir_all(&repo_root);
    }

    #[cfg(unix)]
    #[test]
    fn list_worktrees_normalizes_symlinked_basedir_and_opened_keys() {
        let repo_root = init_temp_repo("p03-list-symlink");
        let real_basedir = repo_root.join(".wt-real");
        fs::create_dir_all(&real_basedir).unwrap();
        let symlink_basedir = repo_root.join(".wt-link");
        std::os::unix::fs::symlink(&real_basedir, &symlink_basedir).unwrap();

        let (wt_dir, _) = ensure_worktree_created(
            &repo_root,
            "feature/sym-a",
            symlink_basedir.to_str().unwrap(),
            false,
            None,
        )
        .unwrap();

        let mut opened = HashSet::new();
        opened.insert(wt_dir.to_string_lossy().to_string());
        let listed = list_worktrees(&repo_root, &symlink_basedir, &opened).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].branch, "feature/sym-a");
        assert!(listed[0].opened);

        let _ = remove_worktree(&repo_root, &wt_dir, None, true);
        let _ = fs::remove_dir_all(&repo_root);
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

    #[test]
    fn worktree_create_and_remove_support_hooks_and_copyignored() {
        let repo_root = init_temp_repo("con69-worktree");
        fs::write(repo_root.join(".gitignore"), ".env\n").unwrap();
        fs::write(repo_root.join(".env"), "TOKEN=abc\n").unwrap();
        let basedir = repo_root.join(".wt");
        fs::create_dir_all(&basedir).unwrap();

        let branch = "feature/con-69-test";
        let hook = "printf created > .hook-created";
        let (worktree_dir, created) = ensure_worktree_created(
            &repo_root,
            branch,
            basedir.to_str().unwrap(),
            true,
            Some(hook),
        )
        .unwrap();
        assert!(created);
        assert!(worktree_dir.exists());
        assert_eq!(
            fs::read_to_string(worktree_dir.join(".env")).unwrap(),
            "TOKEN=abc\n"
        );
        assert!(worktree_dir.join(".hook-created").exists());

        let removed = remove_worktree(
            &repo_root,
            &worktree_dir,
            Some("printf deleted > ../.deletehook-ran"),
            true,
        )
        .unwrap();
        assert!(removed);
        assert!(repo_root.join(".wt/.deletehook-ran").exists());
        assert!(!worktree_dir.exists());
    }

    #[test]
    fn parse_git_worktree_list_porcelain_parses_branch_records() {
        let input = concat!(
            "worktree /tmp/repo\0HEAD 123456\0branch refs/heads/main\0\0",
            "worktree /tmp/repo/.wt/name with spaces\ncontinued \0HEAD abcdef\0",
            "branch refs/heads/feature/con-71\0\0",
            "worktree /tmp/detached\0HEAD abcdef\0detached\0\0",
        );
        let records = parse_git_worktree_list_porcelain(input).unwrap();
        assert_eq!(records.len(), 3);
        assert_eq!(records[0].branch.as_deref(), Some("main"));
        assert_eq!(
            records[1].worktree_dir,
            "/tmp/repo/.wt/name with spaces\ncontinued "
        );
        assert_eq!(records[1].branch.as_deref(), Some("feature/con-71"));
        assert_eq!(records[2].branch, None);
    }

    #[test]
    fn parse_git_worktree_list_porcelain_fails_on_empty_output() {
        let err = parse_git_worktree_list_porcelain("").unwrap_err();
        assert!(err.contains("returned no records"));
    }

    #[test]
    fn list_worktrees_returns_basedir_entries_with_open_state() {
        let repo_root = init_temp_repo("con71-worktree-list");
        let basedir = repo_root.join("linked worktrees");
        fs::create_dir_all(&basedir).unwrap();

        let (a_dir, _) = ensure_worktree_created(
            &repo_root,
            "feature/con-71-a",
            basedir.to_str().unwrap(),
            false,
            None,
        )
        .unwrap();
        let (_b_dir, _) = ensure_worktree_created(
            &repo_root,
            "feature/con-71-b",
            basedir.to_str().unwrap(),
            false,
            None,
        )
        .unwrap();

        let mut opened = HashSet::new();
        opened.insert(a_dir.to_string_lossy().to_string());
        let entries = list_worktrees(&repo_root, &basedir, &opened).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(
            entries
                .iter()
                .any(|entry| entry.branch == "feature/con-71-a" && entry.opened)
        );
        assert!(
            entries
                .iter()
                .any(|entry| entry.branch == "feature/con-71-b" && !entry.opened)
        );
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

    #[test]
    fn linear_normalization_uses_target_member_or_mention() {
        let explicit = normalize_linear_comment(
            LinearCommentEnvelope {
                issue_id: "CON-75".to_string(),
                comment_id: Some("cmt-1".to_string()),
                body: "@MemberB: please check logs".to_string(),
                target_member: Some("MemberB".to_string()),
                source: None,
            },
            "webhook",
        )
        .expect("explicit target should normalize");
        assert_eq!(explicit.issue_id, "CON-75");
        assert_eq!(explicit.target_member, "MemberB");
        assert_eq!(explicit.body, "please check logs");
        assert_eq!(explicit.source, "webhook");
        assert_eq!(explicit.event_key, "linear:CON-75:cmt-1");

        let by_mention = normalize_linear_comment(
            LinearCommentEnvelope {
                issue_id: "CON-75".to_string(),
                comment_id: None,
                body: "@MemberA run validation".to_string(),
                target_member: None,
                source: Some("polling".to_string()),
            },
            "webhook",
        )
        .expect("mention target should normalize");
        assert_eq!(by_mention.target_member, "MemberA");
        assert_eq!(by_mention.source, "polling");
        assert_eq!(by_mention.body, "run validation");
    }

    #[test]
    fn linear_ingest_is_deduped_and_marks_unroutable_without_route() {
        let monitoring = MonitoringManager::default();
        let pty = PtyManager::default();
        let comment = LinearCommentEnvelope {
            issue_id: "CON-75".to_string(),
            comment_id: Some("cmt-2".to_string()),
            body: "@MemberB status?".to_string(),
            target_member: None,
            source: None,
        };

        let first = ingest_linear_comment(&monitoring, &pty, comment.clone(), "webhook").unwrap();
        let second = ingest_linear_comment(&monitoring, &pty, comment, "polling").unwrap();
        assert_eq!(first.decision, LinearMessageDecision::Unroutable);
        assert_eq!(second.decision, LinearMessageDecision::Duplicate);
        assert_eq!(first.event_key, second.event_key);
    }

    #[test]
    fn linear_normalization_rejects_empty_normalized_body() {
        let err = normalize_linear_comment(
            LinearCommentEnvelope {
                issue_id: "CON-75".to_string(),
                comment_id: None,
                body: "@MemberA".to_string(),
                target_member: Some("MemberA".to_string()),
                source: None,
            },
            "webhook",
        )
        .unwrap_err();

        assert_eq!(err, LinearCommentParseError::EmptyNormalizedBody);
    }

    #[test]
    fn linear_normalization_rejects_missing_member() {
        let err = normalize_linear_comment(
            LinearCommentEnvelope {
                issue_id: "CON-75".to_string(),
                comment_id: None,
                body: "please check this".to_string(),
                target_member: None,
                source: None,
            },
            "webhook",
        )
        .unwrap_err();

        assert_eq!(err, LinearCommentParseError::MissingTargetMember);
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

        #[test]
        fn prop_parsers_and_shell_quote_never_panic(raw in ".*") {
            let _ = parse_git_worktree_list_porcelain(&raw);
            let _ = parse_state_from_leader_report(&raw);
            let _ = build_runner_event(Path::new("/tmp/logs/codex/CON-1/a.jsonl"), 0, &raw);
            let _ = normalize_linear_comment(
                LinearCommentEnvelope {
                    issue_id: raw.clone(),
                    comment_id: None,
                    body: raw.clone(),
                    target_member: None,
                    source: None,
                },
                "webhook",
            );
            let quoted = shell_quote(&raw);
            prop_assert!(quoted.starts_with("'") && quoted.ends_with("'"));
        }
    }
}
