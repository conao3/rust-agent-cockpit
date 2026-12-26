use crate::{
    agent_settings::{
        read_agent_settings, write_agent_settings, AgentSettingsDocument, AgentSettingsGetRequest,
        AgentSettingsSaveRequest,
    },
    claude_hooks::{
        ensure_claude_worktree_hooks, ClaudeWorktreeHooksRequest, ClaudeWorktreeHooksResponse,
    },
    cockpit::{
        create_cockpit, delete_cockpit, list_cockpits, load_cockpit, save_cockpit,
        validate_cockpit_id, CockpitCreateRequest, CockpitDeleteRequest, CockpitDeleteResponse,
        CockpitDocument, CockpitGetRequest, CockpitListRequest, CockpitSaveRequest,
    },
    cockpit_root::{
        CockpitRoot, ProjectSelectRequest, ProjectSelectResponse, ProjectStatusRequest,
        ProjectStatusResponse,
    },
    fsutil::{lock_unpoisoned, normalize_comparable_path, now_millis},
    launch::resolve_node_launch,
    messaging::{
        CockpitMessage, MessageActionRequest, MessageBroker, MessageListRequest, MessageSendRequest,
    },
    monitoring::{
        runner::MonitoringManager,
        state::{
            validate_monitoring_identity, LifecycleIngestRequest, LifecycleIngestResponse,
            LifecycleStateQueryRequest, LifecycleStateResponse, TaskLifecycleLookupRequest,
            TaskLifecycleSnapshot, TaskLifecycleTransitionRequest, TaskRegistrationRequest,
        },
    },
    providers::{ProviderRequest, ProviderSnapshot},
    pty::{
        make_pty_size, NodeActivity, NodeActivityListRequest, NodeKey, PtyCloseRequest,
        PtyCreateRequest, PtyCreateResponse, PtyManager, PtyResizeRequest, PtyWriteRequest,
    },
    worktree::{
        ensure_worktree_clean, ensure_worktree_created, list_worktrees, remove_worktree_for_branch,
        resolve_basedir, resolve_worktree_dir, validate_worktree_branch,
        verify_existing_worktree_branch, WorktreeCloseRequest, WorktreeCloseResponse,
        WorktreeCreateRequest, WorktreeDeleteRequest, WorktreeDeleteResponse,
        WorktreeLifecycleResponse, WorktreeListItem, WorktreeListRequest, WorktreeManager,
        WorktreeOpenRequest, WorktreeSession, WorktreeTitleInfoRequest,
    },
};
use std::{collections::HashSet, path::Path};
use tauri::{AppHandle, Emitter, State};

type Root<'a> = State<'a, CockpitRoot>;

#[tauri::command]
pub(crate) fn project_status(root: Root<'_>, req: ProjectStatusRequest) -> ProjectStatusResponse {
    let ProjectStatusRequest {} = req;
    root.status()
}

#[tauri::command]
pub(crate) fn project_select(
    app: AppHandle,
    root: Root<'_>,
    req: ProjectSelectRequest,
) -> Result<ProjectSelectResponse, String> {
    let selected = root.select(&req.path)?;
    crate::start_project_services(&app, root.get()?);
    Ok(selected)
}

#[tauri::command]
pub(crate) fn claude_prepare_worktree_hooks(
    root: Root<'_>,
    req: ClaudeWorktreeHooksRequest,
) -> Result<ClaudeWorktreeHooksResponse, String> {
    let root = root.get()?;
    let worktree_dir = root.join(req.worktree_dir.trim());
    ensure_claude_worktree_hooks(&worktree_dir, &req.task_id, &req.member, root)
}

#[tauri::command]
pub(crate) fn agent_settings_get(
    root: Root<'_>,
    req: AgentSettingsGetRequest,
) -> Result<AgentSettingsDocument, String> {
    read_agent_settings(root.get()?, &req.cockpit_id)
}

#[tauri::command]
pub(crate) fn agent_settings_save(
    root: Root<'_>,
    req: AgentSettingsSaveRequest,
) -> Result<AgentSettingsDocument, String> {
    write_agent_settings(root.get()?, &req.cockpit_id, req.settings)
}

#[tauri::command]
pub(crate) fn cockpit_list(
    root: Root<'_>,
    req: CockpitListRequest,
) -> Result<Vec<CockpitDocument>, String> {
    let CockpitListRequest {} = req;
    list_cockpits(root.get()?)
}

#[tauri::command]
pub(crate) fn cockpit_get(
    root: Root<'_>,
    req: CockpitGetRequest,
) -> Result<CockpitDocument, String> {
    load_cockpit(root.get()?, &req.id)
}

#[tauri::command]
pub(crate) fn cockpit_create(
    root: Root<'_>,
    req: CockpitCreateRequest,
) -> Result<CockpitDocument, String> {
    create_cockpit(root.get()?, req.cockpit)
}

#[tauri::command]
pub(crate) fn cockpit_save(
    root: Root<'_>,
    pty: State<'_, PtyManager>,
    req: CockpitSaveRequest,
) -> Result<CockpitDocument, String> {
    let saved = save_cockpit(root.get()?, req.cockpit)?;
    let keep = saved.nodes.iter().map(|node| node.id.as_str()).collect();
    pty.retain_nodes(&saved.id, &keep)?;
    Ok(saved)
}

#[tauri::command]
pub(crate) fn cockpit_delete(
    root: Root<'_>,
    pty: State<'_, PtyManager>,
    messages: State<'_, MessageBroker>,
    req: CockpitDeleteRequest,
) -> Result<CockpitDeleteResponse, String> {
    let id = validate_cockpit_id(&req.id)?;
    pty.retain_nodes(&id, &HashSet::new())?;
    let removed = delete_cockpit(root.get()?, &id)?;
    messages.forget(root.get()?, &id)?;
    Ok(CockpitDeleteResponse { id, removed })
}

#[tauri::command]
pub(crate) fn cockpit_message_send(
    root: Root<'_>,
    messages: State<'_, MessageBroker>,
    req: MessageSendRequest,
) -> Result<CockpitMessage, String> {
    messages.send(root.get()?, req)
}

#[tauri::command]
pub(crate) fn cockpit_message_list(
    root: Root<'_>,
    messages: State<'_, MessageBroker>,
    req: MessageListRequest,
) -> Result<Vec<CockpitMessage>, String> {
    messages.list(root.get()?, &req.cockpit_id)
}

#[tauri::command]
pub(crate) fn cockpit_message_deliver(
    root: Root<'_>,
    pty: State<'_, PtyManager>,
    messages: State<'_, MessageBroker>,
    req: MessageActionRequest,
) -> Result<CockpitMessage, String> {
    messages.deliver_now(root.get()?, &pty, &req)
}

#[tauri::command]
pub(crate) fn cockpit_message_cancel(
    root: Root<'_>,
    messages: State<'_, MessageBroker>,
    req: MessageActionRequest,
) -> Result<CockpitMessage, String> {
    messages.cancel(root.get()?, &req)
}

#[tauri::command]
pub(crate) fn pty_create(
    root: Root<'_>,
    manager: State<'_, PtyManager>,
    req: PtyCreateRequest,
) -> Result<PtyCreateResponse, String> {
    let size = make_pty_size(req.cols, req.rows)?;
    let node = NodeKey {
        cockpit_id: req.cockpit_id.trim().to_string(),
        node_id: req.node_id.trim().to_string(),
    };
    let root = root.get()?;
    manager.attach_or_create(&node, size, || resolve_node_launch(root, &req))
}

#[tauri::command]
pub(crate) fn pty_write(
    manager: State<'_, PtyManager>,
    req: PtyWriteRequest,
) -> Result<(), String> {
    manager.write(&req.id, req.data.as_bytes())
}

#[tauri::command]
pub(crate) fn pty_resize(
    manager: State<'_, PtyManager>,
    req: PtyResizeRequest,
) -> Result<(), String> {
    manager.resize(&req.id, make_pty_size(req.cols, req.rows)?)
}

#[tauri::command]
pub(crate) fn pty_close(
    manager: State<'_, PtyManager>,
    req: PtyCloseRequest,
) -> Result<(), String> {
    manager.close_session(&req.id)
}

#[tauri::command]
pub(crate) fn node_activity_list(
    manager: State<'_, PtyManager>,
    req: NodeActivityListRequest,
) -> Vec<NodeActivity> {
    manager.activities(&req.cockpit_id)
}

#[tauri::command]
pub(crate) fn worktree_create(
    root: Root<'_>,
    req: WorktreeCreateRequest,
) -> Result<WorktreeLifecycleResponse, String> {
    let branch = validate_worktree_branch(&req.branch)?;
    let repo_root = root.get()?;
    let (worktree_dir, created) = ensure_worktree_created(
        repo_root,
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
pub(crate) fn worktree_open(
    root: Root<'_>,
    manager: State<'_, WorktreeManager>,
    req: WorktreeOpenRequest,
) -> Result<WorktreeLifecycleResponse, String> {
    let branch = validate_worktree_branch(&req.branch)?;
    let repo_root = root.get()?;
    let (worktree_dir, created) = ensure_worktree_created(
        repo_root,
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

/// Ends the terminals that run inside a worktree, then removes it. A worktree that
/// git would refuse to remove keeps its terminals.
fn end_terminals_and_remove(
    repo_root: &Path,
    pty: &PtyManager,
    worktree_dir: &Path,
    branch: &str,
    deletehook: Option<&str>,
    force: bool,
) -> Result<bool, String> {
    if worktree_dir.exists() {
        verify_existing_worktree_branch(repo_root, worktree_dir, branch)?;
        if !force && deletehook.is_none() {
            ensure_worktree_clean(worktree_dir)?;
        }
        pty.close_sessions_in_dir(&normalize_comparable_path(worktree_dir))?;
    }
    remove_worktree_for_branch(repo_root, worktree_dir, branch, deletehook, force)
}

#[tauri::command]
pub(crate) fn worktree_close(
    root: Root<'_>,
    manager: State<'_, WorktreeManager>,
    pty: State<'_, PtyManager>,
    req: WorktreeCloseRequest,
) -> Result<WorktreeCloseResponse, String> {
    let branch = validate_worktree_branch(&req.branch)?;
    let repo_root = root.get()?;
    let worktree_dir = resolve_worktree_dir(repo_root, &req.basedir, &branch)?;
    let key = normalize_comparable_path(&worktree_dir)
        .to_string_lossy()
        .to_string();
    let session = lock_unpoisoned(&manager.sessions).get(&key).cloned();
    let title = session
        .as_ref()
        .map(|record| record.title.clone())
        .unwrap_or_else(|| branch.clone());
    let removed = if req.delete_on_close.unwrap_or(false) {
        end_terminals_and_remove(
            repo_root,
            &pty,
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
    lock_unpoisoned(&manager.sessions).remove(&key);
    Ok(WorktreeCloseResponse {
        branch,
        worktree_dir: key,
        title,
        removed,
    })
}

#[tauri::command]
pub(crate) fn worktree_delete(
    root: Root<'_>,
    manager: State<'_, WorktreeManager>,
    pty: State<'_, PtyManager>,
    req: WorktreeDeleteRequest,
) -> Result<WorktreeDeleteResponse, String> {
    let branch = validate_worktree_branch(&req.branch)?;
    let repo_root = root.get()?;
    let worktree_dir = resolve_worktree_dir(repo_root, &req.basedir, &branch)?;
    let key = normalize_comparable_path(&worktree_dir)
        .to_string_lossy()
        .to_string();
    let registered_hook = lock_unpoisoned(&manager.sessions)
        .get(&key)
        .and_then(|session| session.deletehook.clone());
    let removed = end_terminals_and_remove(
        repo_root,
        &pty,
        &worktree_dir,
        &branch,
        req.deletehook.or(registered_hook).as_deref(),
        req.force.unwrap_or(false),
    )?;
    lock_unpoisoned(&manager.sessions).remove(&key);
    Ok(WorktreeDeleteResponse {
        branch: branch.clone(),
        worktree_dir: key,
        title: branch,
        removed,
    })
}

#[tauri::command]
pub(crate) fn worktree_list(
    root: Root<'_>,
    manager: State<'_, WorktreeManager>,
    req: WorktreeListRequest,
) -> Result<Vec<WorktreeListItem>, String> {
    let repo_root = root.get()?;
    let basedir = resolve_basedir(repo_root, &req.basedir)?;
    let opened_sessions = lock_unpoisoned(&manager.sessions)
        .keys()
        .cloned()
        .collect::<HashSet<_>>();
    list_worktrees(repo_root, &basedir, &opened_sessions)
}

#[tauri::command]
pub(crate) fn worktree_title_info(
    root: Root<'_>,
    req: WorktreeTitleInfoRequest,
) -> Result<WorktreeLifecycleResponse, String> {
    let branch = validate_worktree_branch(&req.branch)?;
    let worktree_dir = resolve_worktree_dir(root.get()?, &req.basedir, &branch)?;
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
pub(crate) fn monitoring_ingest_lifecycle_event(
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
pub(crate) fn monitoring_get_lifecycle_state(
    manager: State<'_, MonitoringManager>,
    req: LifecycleStateQueryRequest,
) -> Result<Option<LifecycleStateResponse>, String> {
    let state = lock_unpoisoned(&manager.state);
    Ok(state.get_state(&req.task_id, &req.member))
}

#[tauri::command]
pub(crate) fn task_register_definition(
    manager: State<'_, MonitoringManager>,
    req: TaskRegistrationRequest,
) -> Result<TaskLifecycleSnapshot, String> {
    let mut state = lock_unpoisoned(&manager.state);
    state.register_definition(req)
}

#[tauri::command]
pub(crate) fn task_transition_lifecycle(
    manager: State<'_, MonitoringManager>,
    req: TaskLifecycleTransitionRequest,
) -> Result<TaskLifecycleSnapshot, String> {
    let mut state = lock_unpoisoned(&manager.state);
    state.transition_registered(req, now_millis())
}

#[tauri::command]
pub(crate) fn task_get_lifecycle(
    manager: State<'_, MonitoringManager>,
    req: TaskLifecycleLookupRequest,
) -> Result<TaskLifecycleSnapshot, String> {
    let state = lock_unpoisoned(&manager.state);
    state.get_registered_lifecycle(req)
}

#[tauri::command]
pub(crate) async fn provider_snapshot(req: ProviderRequest) -> Result<ProviderSnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || crate::providers::snapshot(req))
        .await
        .map_err(|err| err.to_string())
}
