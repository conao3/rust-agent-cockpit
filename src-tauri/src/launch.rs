use crate::{
    agent_settings::{parse_agent_command, read_agent_settings},
    claude_hooks::{ensure_claude_worktree_hooks, validate_monitoring_token},
    cockpit::load_cockpit,
    fsutil::default_shell,
    messaging::{ensure_send_script, outbox_dir_path},
    pty::{NodeKey, PtyCreateRequest, PtyLaunch},
    worktree::resolve_managed_dir,
};
use std::path::Path;

fn first_set(values: [Option<&str>; 3]) -> Option<&str> {
    values
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|value| !value.is_empty())
}

/// Resolves what a node runs from saved state only: the request can narrow the
/// working directory and task identity, but never name a command.
pub(crate) fn resolve_node_launch(
    cockpit_root: &Path,
    req: &PtyCreateRequest,
) -> Result<PtyLaunch, String> {
    let cockpit = load_cockpit(cockpit_root, &req.cockpit_id)?;
    let node = cockpit.node(req.node_id.trim())?;

    let (program, args) = match node.agent_id.as_deref() {
        Some(agent_id) => {
            let settings = read_agent_settings(cockpit_root, &cockpit.id)?;
            let agent = settings
                .agents
                .iter()
                .find(|agent| agent.id.trim() == agent_id)
                .ok_or_else(|| {
                    format!("agent {agent_id} is not defined in the settings of this cockpit")
                })?;
            parse_agent_command(&agent.command)?
        }
        None => (default_shell(), Vec::new()),
    };

    let raw_cwd =
        first_set([req.cwd.as_deref(), node.cwd.as_deref(), Some(&cockpit.cwd)]).unwrap_or(".");
    let cwd = resolve_managed_dir(&cockpit_root.join(raw_cwd), cockpit_root)?;

    let explicit_task_id = first_set([
        req.task_id.as_deref(),
        node.task_id.as_deref(),
        cockpit.task_id.as_deref(),
    ]);
    let task_id = validate_monitoring_token(explicit_task_id.unwrap_or(&cockpit.id), "task_id")?;
    let member = validate_monitoring_token(
        first_set([req.member.as_deref(), node.member.as_deref(), None]).unwrap_or(&node.id),
        "member",
    )?;

    if node.agent_id.is_some() || explicit_task_id.is_some() {
        ensure_claude_worktree_hooks(&cwd, &task_id, &member, cockpit_root)?;
    }
    let send_script = ensure_send_script(cockpit_root)?;
    let outbox = outbox_dir_path(cockpit_root, &cockpit.id, &node.id);
    let env = vec![
        ("TERM".to_string(), "xterm-256color".to_string()),
        ("COCKPIT_TASK_ID".to_string(), task_id.clone()),
        ("COCKPIT_MEMBER".to_string(), member.clone()),
        ("COCKPIT_NODE_ID".to_string(), node.id.clone()),
        (
            "COCKPIT_SEND".to_string(),
            send_script.to_string_lossy().to_string(),
        ),
        (
            "COCKPIT_OUTBOX".to_string(),
            outbox.to_string_lossy().to_string(),
        ),
    ];

    Ok(PtyLaunch {
        node: NodeKey {
            cockpit_id: cockpit.id.clone(),
            node_id: node.id.clone(),
        },
        program,
        args,
        cwd,
        env,
        task_id,
        member,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        agent_settings::{write_agent_settings, AgentSettings, AgentSettingsDocument},
        cockpit::{save_cockpit, DEFAULT_COCKPIT_ID},
        test_support::{init_temp_repo, TempDirGuard},
    };
    use std::fs;

    fn request(node_id: &str) -> PtyCreateRequest {
        PtyCreateRequest {
            cockpit_id: DEFAULT_COCKPIT_ID.to_string(),
            node_id: node_id.to_string(),
            cols: 80,
            rows: 24,
            cwd: None,
            task_id: None,
            member: None,
        }
    }

    #[test]
    fn command_comes_from_saved_agent_settings() {
        let root = init_temp_repo("launch-agent");
        write_agent_settings(
            &root,
            DEFAULT_COCKPIT_ID,
            AgentSettingsDocument {
                version: 1,
                agents: vec![AgentSettings {
                    id: "claude".to_string(),
                    name: "Claude".to_string(),
                    command: "claude --model 'big one'".to_string(),
                    system_prompt: None,
                    tool_restrictions: Vec::new(),
                }],
            },
        )
        .unwrap();
        let mut cockpit = load_cockpit(&root, DEFAULT_COCKPIT_ID).unwrap();
        cockpit.nodes[0].agent_id = Some("claude".to_string());
        cockpit.nodes[1].agent_id = Some("missing".to_string());
        save_cockpit(&root, cockpit).unwrap();

        let launch = resolve_node_launch(&root, &request("leader")).unwrap();
        assert_eq!(launch.program, "claude");
        assert_eq!(launch.args, vec!["--model", "big one"]);
        assert_eq!(launch.cwd, fs::canonicalize(&*root).unwrap());
        assert_eq!(launch.task_id, DEFAULT_COCKPIT_ID);
        assert_eq!(launch.member, "Leader");
        assert!(root.join(".claude/settings.json").exists());

        let missing = resolve_node_launch(&root, &request("member-a")).unwrap_err();
        assert!(missing.contains("agent missing is not defined"));
        assert!(resolve_node_launch(&root, &request("ghost")).is_err());
    }

    #[test]
    fn plain_shell_without_task_leaves_claude_settings_alone() {
        let root = init_temp_repo("launch-shell");
        let launch = resolve_node_launch(&root, &request("member-b")).unwrap();
        assert_eq!(launch.program, default_shell());
        assert!(!root.join(".claude").exists());
    }

    #[test]
    fn working_directory_must_stay_in_the_project_or_its_worktrees() {
        let root = init_temp_repo("launch-cwd");
        let outside = TempDirGuard::new("launch-outside");
        fs::create_dir_all(root.join(".wt/a")).unwrap();

        let mut inside = request("leader");
        inside.cwd = Some(".wt/a".to_string());
        assert!(resolve_node_launch(&root, &inside)
            .unwrap()
            .cwd
            .ends_with(".wt/a"));

        for cwd in [outside.to_string_lossy().to_string(), "..".to_string()] {
            let mut req = request("leader");
            req.cwd = Some(cwd);
            let error = resolve_node_launch(&root, &req).unwrap_err();
            assert!(error.contains("outside managed repository"), "{error}");
        }
    }
}
