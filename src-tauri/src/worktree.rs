use crate::fsutil::{default_shell, normalize_comparable_path};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
};

#[derive(Clone, Default)]
pub(crate) struct WorktreeManager {
    pub(crate) sessions: Arc<Mutex<HashMap<String, WorktreeSession>>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorktreeSession {
    pub(crate) key: String,
    pub(crate) branch: String,
    pub(crate) worktree_dir: String,
    pub(crate) title: String,
    pub(crate) deletehook: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorktreeCreateRequest {
    pub(crate) branch: String,
    pub(crate) basedir: String,
    pub(crate) hook: Option<String>,
    pub(crate) copyignored: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorktreeOpenRequest {
    pub(crate) branch: String,
    pub(crate) basedir: String,
    pub(crate) hook: Option<String>,
    pub(crate) deletehook: Option<String>,
    pub(crate) copyignored: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorktreeCloseRequest {
    pub(crate) branch: String,
    pub(crate) basedir: String,
    pub(crate) delete_on_close: Option<bool>,
    pub(crate) force: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorktreeDeleteRequest {
    pub(crate) branch: String,
    pub(crate) basedir: String,
    pub(crate) deletehook: Option<String>,
    pub(crate) force: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorktreeListRequest {
    pub(crate) basedir: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorktreeTitleInfoRequest {
    pub(crate) branch: String,
    pub(crate) basedir: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorktreeLifecycleResponse {
    pub(crate) branch: String,
    pub(crate) worktree_dir: String,
    pub(crate) title: String,
    pub(crate) created: bool,
    pub(crate) exists: bool,
    pub(crate) opened: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorktreeCloseResponse {
    pub(crate) branch: String,
    pub(crate) worktree_dir: String,
    pub(crate) title: String,
    pub(crate) removed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorktreeDeleteResponse {
    pub(crate) branch: String,
    pub(crate) worktree_dir: String,
    pub(crate) title: String,
    pub(crate) removed: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorktreeListItem {
    pub(crate) branch: String,
    pub(crate) worktree_dir: String,
    pub(crate) title: String,
    pub(crate) opened: bool,
    pub(crate) exists: bool,
}

pub(crate) const COPYIGNORED_EXCLUDED_REL_PATHS: [&str; 8] = [
    ".direnv",
    "node_modules",
    "target",
    "src-tauri/target",
    "dist",
    "logs",
    "src-tauri/logs",
    ".wt",
];

pub(crate) fn worktree_slug(branch: &str) -> String {
    branch.trim().replace(['/', '\\', ' '], "-")
}

pub(crate) fn validate_worktree_branch(branch: &str) -> Result<String, String> {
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

pub(crate) fn resolve_worktree_dir(
    cockpit_root: &Path,
    basedir: &str,
    branch: &str,
) -> Result<PathBuf, String> {
    Ok(resolve_basedir(cockpit_root, basedir)?.join(worktree_slug(branch)))
}

pub(crate) fn resolve_basedir(cockpit_root: &Path, basedir: &str) -> Result<PathBuf, String> {
    let base = basedir.trim();
    if base.is_empty() {
        return Err("basedir must not be empty".to_string());
    }
    let base = Path::new(base);
    if base == Path::new(".")
        || base
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err("basedir must be a relative subdirectory without '..'".to_string());
    }
    Ok(cockpit_root.join(base))
}

pub(crate) fn git_command_in_dir(
    cwd: &Path,
    args: &[&str],
) -> Result<std::process::Output, String> {
    Command::new("git")
        .current_dir(cwd)
        .args(args)
        .output()
        .map_err(|e| format!("git {} failed: {e}", args.join(" ")))
}

pub(crate) fn branch_exists(repo_root: &Path, branch: &str) -> Result<bool, String> {
    let output = git_command_in_dir(
        repo_root,
        &["rev-parse", "--verify", &format!("refs/heads/{branch}")],
    )?;
    Ok(output.status.success())
}

pub(crate) fn run_shell_hook(cwd: &Path, hook: &str, label: &str) -> Result<(), String> {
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

pub(crate) fn should_skip_ignored_entry(entry: &str) -> bool {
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

pub(crate) fn copy_ignored_entries(repo_root: &Path, worktree_dir: &Path) -> Result<(), String> {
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

pub(crate) fn copy_dir_recursive_if_missing(from: &Path, to: &Path) -> Result<(), String> {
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

pub(crate) fn verify_existing_worktree_branch(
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

pub(crate) fn ensure_worktree_created(
    repo_root: &Path,
    branch: &str,
    basedir: &str,
    copyignored: bool,
    hook: Option<&str>,
) -> Result<(PathBuf, bool), String> {
    let branch = validate_worktree_branch(branch)?;
    let worktree_dir = resolve_worktree_dir(repo_root, basedir, &branch)?;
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

pub(crate) fn remove_worktree(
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

/// Fails when a worktree holds changes that git would refuse to discard.
pub(crate) fn ensure_worktree_clean(worktree_dir: &Path) -> Result<(), String> {
    let output = git_command_in_dir(worktree_dir, &["status", "--porcelain"])?;
    if !output.status.success() {
        return Err(format!(
            "git status failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    if output.stdout.is_empty() {
        return Ok(());
    }
    Err(format!(
        "worktree {} has uncommitted changes; use force to discard them",
        worktree_dir.display()
    ))
}

pub(crate) fn remove_worktree_for_branch(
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
pub(crate) struct GitWorktreeRecord {
    pub(crate) worktree_dir: String,
    pub(crate) branch: Option<String>,
}

pub(crate) fn parse_git_worktree_list_porcelain(
    stdout: &str,
) -> Result<Vec<GitWorktreeRecord>, String> {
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

pub(crate) fn list_worktrees(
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

/// Canonicalizes `dir` and requires it to be inside the project or one of its
/// registered Git worktrees.
pub(crate) fn resolve_managed_dir(dir: &Path, cockpit_root: &Path) -> Result<PathBuf, String> {
    if !dir.is_dir() {
        return Err(format!(
            "working directory must be an existing directory: {}",
            dir.display()
        ));
    }
    let target = fs::canonicalize(dir)
        .map_err(|e| format!("canonicalize failed for {}: {e}", dir.display()))?;
    let root = fs::canonicalize(cockpit_root)
        .map_err(|e| format!("canonicalize failed for {}: {e}", cockpit_root.display()))?;
    if target.starts_with(&root) || is_inside_registered_worktree(&root, &target) {
        return Ok(target);
    }
    Err(format!(
        "working directory is outside managed repository and registered worktrees: {}",
        dir.display()
    ))
}

fn is_inside_registered_worktree(root: &Path, target: &Path) -> bool {
    let Ok(output) = git_command_in_dir(root, &["worktree", "list", "--porcelain", "-z"]) else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let Ok(stdout) = String::from_utf8(output.stdout) else {
        return false;
    };
    parse_git_worktree_list_porcelain(&stdout).is_ok_and(|records| {
        records.iter().any(|record| {
            target.starts_with(normalize_comparable_path(Path::new(&record.worktree_dir)))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{init_temp_repo, run_cmd};

    #[test]
    fn basedir_requires_a_relative_subdirectory() {
        let root = Path::new("repo");
        for base in [".", "..", "/tmp", "../escape", "nested/../escape"] {
            assert!(resolve_basedir(root, base).is_err(), "{base}");
        }
        for base in [".wt", "nested/.wt"] {
            assert_eq!(resolve_basedir(root, base).unwrap(), root.join(base));
        }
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

        let (first_dir, created) =
            ensure_worktree_created(&repo_root, "feature/foo", ".wt", false, None).unwrap();
        assert!(created);

        let reuse_same =
            ensure_worktree_created(&repo_root, "feature/foo", ".wt", false, None).unwrap();
        assert!(!reuse_same.1);
        assert_eq!(reuse_same.0, first_dir);

        let collision_err =
            ensure_worktree_created(&repo_root, "feature-foo", ".wt", false, None).unwrap_err();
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

        let (worktree_dir, created) =
            ensure_worktree_created(&repo_root, "feature/copy-safe", ".wt", true, None).unwrap();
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

        let (wt_dir, _) =
            ensure_worktree_created(&repo_root, "feature/sym-a", ".wt-link", false, None).unwrap();

        let mut opened = HashSet::new();
        opened.insert(wt_dir.to_string_lossy().to_string());
        let listed = list_worktrees(&repo_root, &symlink_basedir, &opened).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].branch, "feature/sym-a");
        assert!(listed[0].opened);

        let _ = remove_worktree(&repo_root, &wt_dir, None, true);
        let _ = fs::remove_dir_all(&repo_root);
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
        let (worktree_dir, created) =
            ensure_worktree_created(&repo_root, branch, ".wt", true, Some(hook)).unwrap();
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
            "linked worktrees",
            false,
            None,
        )
        .unwrap();
        let (_b_dir, _) = ensure_worktree_created(
            &repo_root,
            "feature/con-71-b",
            "linked worktrees",
            false,
            None,
        )
        .unwrap();

        let mut opened = HashSet::new();
        opened.insert(a_dir.to_string_lossy().to_string());
        let entries = list_worktrees(&repo_root, &basedir, &opened).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries
            .iter()
            .any(|entry| entry.branch == "feature/con-71-a" && entry.opened));
        assert!(entries
            .iter()
            .any(|entry| entry.branch == "feature/con-71-b" && !entry.opened));
    }
}
