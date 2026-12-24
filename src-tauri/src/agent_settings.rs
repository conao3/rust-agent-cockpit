use crate::{cockpit::cockpit_state_dir, fsutil::write_file_if_changed};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

const SHARED_AGENT_SETTINGS_RELATIVE_PATH: &str = ".agent-cockpit/agent-settings.toml";
const AGENT_SETTINGS_FILE_NAME: &str = "agent-settings.toml";

pub(crate) const AGENT_SETTINGS_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentSettings {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) command: String,
    pub(crate) system_prompt: Option<String>,
    #[serde(default)]
    pub(crate) tool_restrictions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentSettingsDocument {
    pub(crate) version: u32,
    #[serde(default)]
    pub(crate) agents: Vec<AgentSettings>,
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
pub(crate) struct AgentSettingsGetRequest {
    pub(crate) cockpit_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentSettingsSaveRequest {
    pub(crate) cockpit_id: String,
    pub(crate) settings: AgentSettingsDocument,
}

pub(crate) fn agent_settings_path(
    cockpit_root: &Path,
    cockpit_id: &str,
) -> Result<PathBuf, String> {
    Ok(cockpit_state_dir(cockpit_root, cockpit_id)?.join(AGENT_SETTINGS_FILE_NAME))
}

pub(crate) fn parse_agent_command(command: &str) -> Result<(String, Vec<String>), String> {
    let mut words = shell_words::split(command)
        .map_err(|e| format!("agent.command is not a valid command line: {e}"))?
        .into_iter();
    let program = words
        .next()
        .filter(|program| !program.is_empty())
        .ok_or_else(|| "agent.command must not be empty".to_string())?;
    Ok((program, words.collect()))
}

pub(crate) fn validate_agent_settings(settings: &AgentSettingsDocument) -> Result<(), String> {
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
        parse_agent_command(&agent.command).map_err(|e| format!("{e}: {id}"))?;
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

/// Reads the settings of one cockpit. The shared project file supplies the
/// initial agents until the cockpit saves its own settings.
pub(crate) fn read_agent_settings(
    cockpit_root: &Path,
    cockpit_id: &str,
) -> Result<AgentSettingsDocument, String> {
    let own = agent_settings_path(cockpit_root, cockpit_id)?;
    let shared = cockpit_root.join(SHARED_AGENT_SETTINGS_RELATIVE_PATH);
    let Some(path) = [own, shared].into_iter().find(|path| path.exists()) else {
        return Ok(AgentSettingsDocument::default());
    };
    let body = fs::read_to_string(&path)
        .map_err(|e| format!("read settings failed for {}: {e}", path.display()))?;
    let settings: AgentSettingsDocument = toml::from_str(&body)
        .map_err(|e| format!("parse settings failed for {}: {e}", path.display()))?;
    validate_agent_settings(&settings)?;
    Ok(settings)
}

pub(crate) fn write_agent_settings(
    cockpit_root: &Path,
    cockpit_id: &str,
    settings: AgentSettingsDocument,
) -> Result<AgentSettingsDocument, String> {
    validate_agent_settings(&settings)?;
    let path = agent_settings_path(cockpit_root, cockpit_id)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDirGuard;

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
        let loaded = read_agent_settings(&root, "main").unwrap();
        assert_eq!(loaded, AgentSettingsDocument::default());
    }

    #[test]
    fn agent_settings_roundtrip_toml_persistence() {
        let root = TempDirGuard::new("con29-agent-settings-roundtrip");
        let saved = write_agent_settings(&root, "main", sample_agent_settings()).unwrap();
        let loaded = read_agent_settings(&root, "main").unwrap();
        assert_eq!(loaded, saved);
        assert!(agent_settings_path(&root, "main").unwrap().exists());
    }

    #[test]
    fn agent_settings_rejects_duplicate_ids() {
        let root = TempDirGuard::new("con29-agent-settings-dup");
        let mut settings = sample_agent_settings();
        settings.agents[1].id = "leader".to_string();
        let err = write_agent_settings(&root, "main", settings).unwrap_err();
        assert!(err.contains("duplicate agent.id"));
    }

    #[test]
    fn agent_settings_rejects_blank_fields() {
        let root = TempDirGuard::new("con29-agent-settings-invalid");
        let mut settings = sample_agent_settings();
        settings.agents[0].command = " ".to_string();
        settings.agents[1].tool_restrictions.push("  ".to_string());
        let err = write_agent_settings(&root, "main", settings).unwrap_err();
        assert!(err.contains("agent.command must not be empty"));
    }

    #[test]
    fn agent_settings_read_reports_parse_error_for_invalid_toml() {
        let root = TempDirGuard::new("con29-agent-settings-parse");
        let settings_path = agent_settings_path(&root, "main").unwrap();
        fs::create_dir_all(settings_path.parent().unwrap()).unwrap();
        fs::write(&settings_path, "version = \n[[agents]]\nid = [").unwrap();
        let err = read_agent_settings(&root, "main").unwrap_err();
        assert!(err.contains("parse settings failed"));
    }

    #[test]
    fn agent_settings_are_separate_per_cockpit_and_start_from_the_shared_file() {
        let root = TempDirGuard::new("agent-settings-scope");
        let shared = root.join(SHARED_AGENT_SETTINGS_RELATIVE_PATH);
        fs::create_dir_all(shared.parent().unwrap()).unwrap();
        fs::write(
            &shared,
            toml::to_string_pretty(&sample_agent_settings()).unwrap(),
        )
        .unwrap();

        write_agent_settings(&root, "main", AgentSettingsDocument::default()).unwrap();
        assert!(read_agent_settings(&root, "main")
            .unwrap()
            .agents
            .is_empty());
        assert_eq!(
            read_agent_settings(&root, "other").unwrap(),
            sample_agent_settings()
        );
        assert!(read_agent_settings(&root, "..").is_err());
    }

    #[test]
    fn agent_command_is_split_without_a_shell() {
        assert_eq!(
            parse_agent_command("claude --append 'two words' ;rm").unwrap(),
            (
                "claude".to_string(),
                vec![
                    "--append".to_string(),
                    "two words".to_string(),
                    ";rm".to_string()
                ]
            )
        );
        assert!(parse_agent_command("claude 'open").is_err());
        assert!(parse_agent_command("''").is_err());
    }
}
