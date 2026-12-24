use crate::{fsutil::write_file_atomic, worktree::git_command_in_dir};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::OnceLock,
};

const COCKPIT_ROOT_FLAG: &str = "--cockpit-root";
pub(crate) const LAST_PROJECT_FILE_NAME: &str = "last-project.json";

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LastProject {
    root: PathBuf,
}

/// The project directory every backend path is resolved against.
///
/// It is decided once per process: at startup, or by the first project selection.
#[derive(Debug)]
pub(crate) struct CockpitRoot {
    path: OnceLock<PathBuf>,
    startup_error: Option<String>,
    last_project_file: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectStatusRequest {}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectStatusResponse {
    pub(crate) root: Option<String>,
    pub(crate) error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectSelectRequest {
    pub(crate) path: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectSelectResponse {
    pub(crate) root: String,
    pub(crate) restart_required: bool,
}

impl CockpitRoot {
    pub(crate) fn resolve_at_startup(
        env_root: Option<&str>,
        args: &[String],
        last_project_file: PathBuf,
    ) -> Self {
        let path = OnceLock::new();
        let startup_error = match resolve_startup_root(env_root, args, &last_project_file) {
            Ok(Some(root)) => {
                let _ = path.set(root);
                None
            }
            Ok(None) => None,
            Err(error) => Some(error),
        };
        let resolved = Self {
            path,
            startup_error,
            last_project_file,
        };
        if let Ok(root) = resolved.get() {
            if let Err(error) = resolved.remember(root) {
                eprintln!("[cockpit-root] {error}");
            }
        }
        resolved
    }

    pub(crate) fn get(&self) -> Result<&Path, String> {
        self.path
            .get()
            .map(PathBuf::as_path)
            .ok_or_else(|| "no project is selected".to_string())
    }

    pub(crate) fn status(&self) -> ProjectStatusResponse {
        ProjectStatusResponse {
            root: self
                .get()
                .ok()
                .map(|root| root.to_string_lossy().to_string()),
            error: self.startup_error.clone(),
        }
    }

    /// Remembers `raw` as the last opened project and activates it when none is active yet.
    pub(crate) fn select(&self, raw: &str) -> Result<ProjectSelectResponse, String> {
        let raw = raw.trim();
        if !Path::new(raw).is_absolute() {
            return Err("project path must be absolute".to_string());
        }
        let selected = resolve_project_dir(raw)?;
        self.remember(&selected)?;
        let active = self.path.get_or_init(|| selected.clone());
        Ok(ProjectSelectResponse {
            root: selected.to_string_lossy().to_string(),
            restart_required: active != &selected,
        })
    }

    fn remember(&self, root: &Path) -> Result<(), String> {
        let body = serde_json::to_vec_pretty(&LastProject {
            root: root.to_path_buf(),
        })
        .map_err(|e| format!("serialize last project failed: {e}"))?;
        write_file_atomic(&self.last_project_file, &body)
    }
}

fn resolve_startup_root(
    env_root: Option<&str>,
    args: &[String],
    last_project_file: &Path,
) -> Result<Option<PathBuf>, String> {
    if let Some(raw) = env_root.map(str::trim).filter(|raw| !raw.is_empty()) {
        return resolve_project_dir(raw)
            .map(Some)
            .map_err(|e| format!("COCKPIT_ROOT is not usable: {e}"));
    }
    if let Some(raw) = root_from_args(args)? {
        return resolve_project_dir(&raw)
            .map(Some)
            .map_err(|e| format!("{COCKPIT_ROOT_FLAG} is not usable: {e}"));
    }
    let Ok(body) = fs::read(last_project_file) else {
        return Ok(None);
    };
    let last: LastProject = serde_json::from_slice(&body)
        .map_err(|e| format!("parse failed for {}: {e}", last_project_file.display()))?;
    resolve_project_dir(&last.root.to_string_lossy())
        .map(Some)
        .map_err(|e| format!("last opened project is not usable: {e}"))
}

fn root_from_args(args: &[String]) -> Result<Option<String>, String> {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == COCKPIT_ROOT_FLAG {
            return args
                .next()
                .cloned()
                .map(Some)
                .ok_or_else(|| format!("{COCKPIT_ROOT_FLAG} requires a directory"));
        }
        if let Some(value) = arg
            .strip_prefix(COCKPIT_ROOT_FLAG)
            .and_then(|rest| rest.strip_prefix('='))
        {
            return Ok(Some(value.to_string()));
        }
    }
    Ok(None)
}

fn resolve_project_dir(raw: &str) -> Result<PathBuf, String> {
    let dir = fs::canonicalize(raw).map_err(|e| format!("{raw}: {e}"))?;
    if !dir.is_dir() {
        return Err(format!("{raw} is not a directory"));
    }
    let output = git_command_in_dir(&dir, &["rev-parse", "--show-toplevel"])?;
    if !output.status.success() {
        return Err(format!(
            "{raw} is not inside a Git working tree: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let toplevel = stdout.trim_end_matches(['\r', '\n']);
    fs::canonicalize(toplevel).map_err(|e| format!("{toplevel}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{init_temp_repo, TempDirGuard};

    fn text(path: &Path) -> String {
        path.to_string_lossy().to_string()
    }

    #[test]
    fn startup_root_prefers_env_then_cli_then_last_project() {
        let config = TempDirGuard::new("root-config");
        let last_file = config.join(LAST_PROJECT_FILE_NAME);
        let env_repo = init_temp_repo("root-env");
        let cli_repo = init_temp_repo("root-cli");
        let last_repo = init_temp_repo("root-last");
        let canonical = |path: &Path| fs::canonicalize(path).unwrap();
        write_file_atomic(
            &last_file,
            serde_json::json!({ "root": text(&last_repo) })
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        let args = vec![
            "agent-cockpit".to_string(),
            format!("{COCKPIT_ROOT_FLAG}={}", text(&cli_repo)),
        ];

        assert_eq!(
            resolve_startup_root(Some(&text(&env_repo)), &args, &last_file).unwrap(),
            Some(canonical(&env_repo))
        );
        assert_eq!(
            resolve_startup_root(Some("  "), &args, &last_file).unwrap(),
            Some(canonical(&cli_repo))
        );
        assert_eq!(
            resolve_startup_root(None, &[], &last_file).unwrap(),
            Some(canonical(&last_repo))
        );
        assert_eq!(
            resolve_startup_root(None, &[], &config.join("absent.json")).unwrap(),
            None
        );
    }

    #[test]
    fn unusable_explicit_root_is_reported_instead_of_falling_back() {
        let config = TempDirGuard::new("root-unusable");
        let root = CockpitRoot::resolve_at_startup(
            Some("/definitely/not/here"),
            &[],
            config.join(LAST_PROJECT_FILE_NAME),
        );
        assert!(root.get().is_err());
        assert!(root.status().error.unwrap().contains("COCKPIT_ROOT"));
        assert!(root_from_args(&[COCKPIT_ROOT_FLAG.to_string()]).is_err());
    }

    #[test]
    fn selection_activates_once_and_is_remembered_for_the_next_start() {
        let config = TempDirGuard::new("root-select");
        let last_file = config.join(LAST_PROJECT_FILE_NAME);
        let first = init_temp_repo("root-first");
        let second = init_temp_repo("root-second");
        fs::create_dir_all(first.join("nested")).unwrap();
        let root = CockpitRoot::resolve_at_startup(None, &[], last_file.clone());
        assert_eq!(root.status().root, None);
        assert!(root.select("relative/path").is_err());
        assert!(root.select(&text(&config)).is_err());

        let selected = root.select(&text(&first.join("nested"))).unwrap();
        assert!(!selected.restart_required);
        assert_eq!(root.get().unwrap(), fs::canonicalize(&*first).unwrap());

        assert!(root.select(&text(&second)).unwrap().restart_required);
        assert_eq!(root.get().unwrap(), fs::canonicalize(&*first).unwrap());
        let next = CockpitRoot::resolve_at_startup(None, &[], last_file);
        assert_eq!(next.get().unwrap(), fs::canonicalize(&*second).unwrap());
    }
}
