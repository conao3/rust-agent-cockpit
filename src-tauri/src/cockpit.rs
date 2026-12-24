use crate::fsutil::write_file_atomic;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

const COCKPITS_RELATIVE_DIR: &str = ".agent-cockpit/cockpits";
pub(crate) const DEFAULT_COCKPIT_ID: &str = "default";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CockpitNodeRole {
    Leader,
    Member,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub(crate) struct CockpitNodePosition {
    pub(crate) x: f64,
    pub(crate) y: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CockpitNode {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) role: CockpitNodeRole,
    pub(crate) position: CockpitNodePosition,
    pub(crate) agent_id: Option<String>,
    pub(crate) cwd: Option<String>,
    pub(crate) task_id: Option<String>,
    pub(crate) member: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CockpitEdge {
    pub(crate) id: String,
    pub(crate) source: String,
    pub(crate) target: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", from = "CockpitDocumentInput")]
pub(crate) struct CockpitDocument {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) cwd: String,
    pub(crate) task_id: Option<String>,
    pub(crate) member: Option<String>,
    pub(crate) nodes: Vec<CockpitNode>,
    pub(crate) edges: Vec<CockpitEdge>,
}

/// A document without `nodes` carries no graph and receives the default team.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CockpitDocumentInput {
    id: String,
    title: String,
    cwd: String,
    task_id: Option<String>,
    member: Option<String>,
    nodes: Option<Vec<CockpitNode>>,
    edges: Option<Vec<CockpitEdge>>,
}

impl From<CockpitDocumentInput> for CockpitDocument {
    fn from(input: CockpitDocumentInput) -> Self {
        let (nodes, edges) = match input.nodes {
            Some(nodes) => (nodes, input.edges.unwrap_or_default()),
            None => default_team(),
        };
        Self {
            id: input.id,
            title: input.title,
            cwd: input.cwd,
            task_id: input.task_id,
            member: input.member,
            nodes,
            edges,
        }
    }
}

impl CockpitDocument {
    pub(crate) fn node(&self, node_id: &str) -> Result<&CockpitNode, String> {
        self.nodes
            .iter()
            .find(|node| node.id == node_id)
            .ok_or_else(|| format!("node {node_id} does not exist in cockpit {}", self.id))
    }

    pub(crate) fn has_edge(&self, source: &str, target: &str) -> bool {
        self.edges
            .iter()
            .any(|edge| edge.source == source && edge.target == target)
    }
}

fn default_team() -> (Vec<CockpitNode>, Vec<CockpitEdge>) {
    let node = |id: &str, label: &str, member: &str, role, x, y| CockpitNode {
        id: id.to_string(),
        label: label.to_string(),
        role,
        position: CockpitNodePosition { x, y },
        agent_id: None,
        cwd: None,
        task_id: None,
        member: Some(member.to_string()),
    };
    let edge = |source: &str, target: &str| CockpitEdge {
        id: format!("{source}--{target}"),
        source: source.to_string(),
        target: target.to_string(),
    };
    (
        vec![
            node(
                "leader",
                "Leader",
                "Leader",
                CockpitNodeRole::Leader,
                300.0,
                40.0,
            ),
            node(
                "member-a",
                "Member A",
                "MemberA",
                CockpitNodeRole::Member,
                100.0,
                220.0,
            ),
            node(
                "member-b",
                "Member B",
                "MemberB",
                CockpitNodeRole::Member,
                500.0,
                220.0,
            ),
        ],
        vec![edge("leader", "member-a"), edge("leader", "member-b")],
    )
}

fn default_cockpit() -> CockpitDocument {
    let (nodes, edges) = default_team();
    CockpitDocument {
        id: DEFAULT_COCKPIT_ID.to_string(),
        title: "Default cockpit".to_string(),
        cwd: ".".to_string(),
        task_id: None,
        member: None,
        nodes,
        edges,
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CockpitGetRequest {
    pub(crate) id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CockpitSaveRequest {
    pub(crate) cockpit: CockpitDocument,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CockpitListRequest {}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CockpitCreateRequest {
    pub(crate) cockpit: CockpitDocument,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CockpitDeleteRequest {
    pub(crate) id: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CockpitDeleteResponse {
    pub(crate) id: String,
    pub(crate) removed: bool,
}

pub(crate) fn cockpits_dir_path(cockpit_root: &Path) -> PathBuf {
    cockpit_root.join(COCKPITS_RELATIVE_DIR)
}

pub(crate) fn validate_identifier(id: &str, field: &str) -> Result<String, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err(format!("{field} must not be empty"));
    }
    if id.starts_with('.') {
        return Err(format!("{field} must not start with '.'"));
    }
    if id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.')
    {
        return Ok(id.to_string());
    }
    Err(format!("{field} must contain only [A-Za-z0-9._-]"))
}

pub(crate) fn validate_cockpit_id(id: &str) -> Result<String, String> {
    let id = validate_identifier(id, "cockpit.id")?;
    if id.ends_with(".json") {
        return Err("cockpit.id must not end with '.json'".to_string());
    }
    Ok(id)
}

/// The directory for everything a cockpit owns besides its document.
pub(crate) fn cockpit_state_dir(cockpit_root: &Path, cockpit_id: &str) -> Result<PathBuf, String> {
    Ok(cockpits_dir_path(cockpit_root).join(validate_cockpit_id(cockpit_id)?))
}

pub(crate) fn normalize_optional_cockpit_field(
    value: Option<String>,
    field: &str,
) -> Result<Option<String>, String> {
    match value {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(format!("{field} must not be blank when set"));
            }
            Ok(Some(trimmed.to_string()))
        }
        None => Ok(None),
    }
}

pub(crate) fn normalize_cockpit_document(
    cockpit: CockpitDocument,
) -> Result<CockpitDocument, String> {
    let id = validate_cockpit_id(&cockpit.id)?;
    let title = cockpit.title.trim();
    if title.is_empty() {
        return Err("cockpit.title must not be empty".to_string());
    }
    let cwd = cockpit.cwd.trim();
    if cwd.is_empty() {
        return Err("cockpit.cwd must not be empty".to_string());
    }
    let nodes = normalize_nodes(cockpit.nodes)?;
    Ok(CockpitDocument {
        id,
        title: title.to_string(),
        cwd: cwd.to_string(),
        task_id: normalize_optional_cockpit_field(cockpit.task_id, "cockpit.taskId")?,
        member: normalize_optional_cockpit_field(cockpit.member, "cockpit.member")?,
        edges: normalize_edges(cockpit.edges, &nodes)?,
        nodes,
    })
}

fn normalize_nodes(nodes: Vec<CockpitNode>) -> Result<Vec<CockpitNode>, String> {
    let mut seen = HashSet::new();
    nodes
        .into_iter()
        .map(|node| {
            let id = validate_identifier(&node.id, "node.id")?;
            if !seen.insert(id.clone()) {
                return Err(format!("duplicate node.id: {id}"));
            }
            let label = node.label.trim();
            if label.is_empty() {
                return Err(format!("node.label must not be empty: {id}"));
            }
            if !node.position.x.is_finite() || !node.position.y.is_finite() {
                return Err(format!("node.position must be finite: {id}"));
            }
            let token = |value: Option<String>, field: &str| {
                normalize_optional_cockpit_field(value, field)?
                    .map(|value| validate_identifier(&value, field))
                    .transpose()
            };
            Ok(CockpitNode {
                label: label.to_string(),
                role: node.role,
                position: node.position,
                agent_id: normalize_optional_cockpit_field(node.agent_id, "node.agentId")?,
                cwd: normalize_optional_cockpit_field(node.cwd, "node.cwd")?,
                task_id: token(node.task_id, "node.taskId")?,
                member: token(node.member, "node.member")?,
                id,
            })
        })
        .collect()
}

fn normalize_edges(
    edges: Vec<CockpitEdge>,
    nodes: &[CockpitNode],
) -> Result<Vec<CockpitEdge>, String> {
    let node_ids: HashSet<&str> = nodes.iter().map(|node| node.id.as_str()).collect();
    let mut ids = HashSet::new();
    let mut pairs = HashSet::new();
    for edge in &edges {
        validate_identifier(&edge.id, "edge.id")?;
        for endpoint in [&edge.source, &edge.target] {
            if !node_ids.contains(endpoint.as_str()) {
                return Err(format!(
                    "edge {} refers to unknown node {endpoint}",
                    edge.id
                ));
            }
        }
        if edge.source == edge.target {
            return Err(format!("edge {} must connect two different nodes", edge.id));
        }
        if !ids.insert(&edge.id) || !pairs.insert((&edge.source, &edge.target)) {
            return Err(format!(
                "duplicate edge: {} -> {}",
                edge.source, edge.target
            ));
        }
    }
    Ok(edges)
}

pub(crate) fn cockpit_file_path(cockpit_root: &Path, cockpit_id: &str) -> PathBuf {
    cockpits_dir_path(cockpit_root).join(format!("{cockpit_id}.json"))
}

pub(crate) fn read_cockpit_file(path: &Path) -> Result<CockpitDocument, String> {
    let body = fs::read_to_string(path)
        .map_err(|e| format!("read cockpit failed for {}: {e}", path.display()))?;
    let cockpit: CockpitDocument = serde_json::from_str(&body)
        .map_err(|e| format!("parse cockpit failed for {}: {e}", path.display()))?;
    normalize_cockpit_document(cockpit)
}

pub(crate) fn list_cockpits(cockpit_root: &Path) -> Result<Vec<CockpitDocument>, String> {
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

pub(crate) fn create_cockpit(
    cockpit_root: &Path,
    cockpit: CockpitDocument,
) -> Result<CockpitDocument, String> {
    let cockpit = normalize_cockpit_document(cockpit)?;
    let path = cockpit_file_path(cockpit_root, &cockpit.id);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create cockpits dir failed: {e}"))?;
    }
    let body = serialize_cockpit(&cockpit)?;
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
    if let Err(error) = file.write_all(&body).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&path);
        return Err(format!(
            "write cockpit failed for {}: {error}",
            path.display()
        ));
    }
    Ok(cockpit)
}

fn serialize_cockpit(cockpit: &CockpitDocument) -> Result<Vec<u8>, String> {
    serde_json::to_string_pretty(cockpit)
        .map(|body| format!("{body}\n").into_bytes())
        .map_err(|e| format!("serialize cockpit failed: {e}"))
}

/// Loads a cockpit. The default cockpit exists before it is first saved.
pub(crate) fn load_cockpit(
    cockpit_root: &Path,
    cockpit_id: &str,
) -> Result<CockpitDocument, String> {
    let id = validate_cockpit_id(cockpit_id)?;
    let path = cockpit_file_path(cockpit_root, &id);
    if path.exists() {
        return read_cockpit_file(&path);
    }
    if id == DEFAULT_COCKPIT_ID {
        return Ok(default_cockpit());
    }
    Err(format!("cockpit does not exist: {id}"))
}

pub(crate) fn save_cockpit(
    cockpit_root: &Path,
    cockpit: CockpitDocument,
) -> Result<CockpitDocument, String> {
    let cockpit = normalize_cockpit_document(cockpit)?;
    load_cockpit(cockpit_root, &cockpit.id)?;
    write_file_atomic(
        &cockpit_file_path(cockpit_root, &cockpit.id),
        &serialize_cockpit(&cockpit)?,
    )?;
    Ok(cockpit)
}

pub(crate) fn delete_cockpit(cockpit_root: &Path, cockpit_id: &str) -> Result<bool, String> {
    let id = validate_cockpit_id(cockpit_id)?;
    let path = cockpit_file_path(cockpit_root, &id);
    if !path.exists() {
        return Ok(false);
    }
    fs::remove_file(&path)
        .map_err(|e| format!("delete cockpit failed for {}: {e}", path.display()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDirGuard;

    fn sample_cockpit() -> CockpitDocument {
        CockpitDocument {
            id: "con-103-main".to_string(),
            title: "CON-103 cockpit".to_string(),
            cwd: "/tmp/repo/.wt/con-103".to_string(),
            task_id: Some("CON-103".to_string()),
            member: Some("MemberA".to_string()),
            ..default_cockpit()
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
    fn graph_round_trips_and_documents_without_a_graph_get_the_default_team() {
        let root = TempDirGuard::new("cockpit-graph");
        let mut cockpit = create_cockpit(&root, sample_cockpit()).unwrap();
        cockpit.nodes[1].agent_id = Some("codex".to_string());
        cockpit.nodes[1].position = CockpitNodePosition { x: 12.5, y: -3.0 };
        cockpit.edges.remove(1);
        let saved = save_cockpit(&root, cockpit.clone()).unwrap();
        assert_eq!(saved, cockpit);
        assert_eq!(load_cockpit(&root, &cockpit.id).unwrap(), cockpit);
        assert!(cockpit.has_edge("leader", "member-a"));
        assert!(!cockpit.has_edge("member-a", "leader"));

        let parse = |raw: &str| serde_json::from_str::<CockpitDocument>(raw).unwrap();
        let graphless = parse(r#"{"id":"a","title":"A","cwd":"."}"#);
        assert_eq!(graphless.nodes.len(), 3);
        assert_eq!(graphless.edges.len(), 2);
        let empty = parse(r#"{"id":"a","title":"A","cwd":".","nodes":[]}"#);
        assert!(empty.nodes.is_empty() && empty.edges.is_empty());
    }

    #[test]
    fn default_cockpit_is_available_before_it_is_saved() {
        let root = TempDirGuard::new("cockpit-default");
        assert_eq!(
            load_cockpit(&root, DEFAULT_COCKPIT_ID).unwrap(),
            default_cockpit()
        );
        assert!(load_cockpit(&root, "absent").is_err());
        assert!(save_cockpit(&root, sample_cockpit()).is_err());
        save_cockpit(&root, default_cockpit()).unwrap();
        assert_eq!(list_cockpits(&root).unwrap().len(), 1);
    }

    #[test]
    fn invalid_graphs_and_state_escaping_ids_are_rejected() {
        type Edit = fn(&mut CockpitDocument);
        let cases: [(Edit, &str); 6] = [
            (|c| c.nodes[1].id = "leader".into(), "duplicate node.id"),
            (|c| c.nodes[0].label = " ".into(), "node.label"),
            (|c| c.nodes[0].member = Some("a b".into()), "node.member"),
            (|c| c.edges[0].target = "ghost".into(), "unknown node ghost"),
            (|c| c.edges[0].target = "leader".into(), "two different"),
            (|c| c.edges[1].target = "member-a".into(), "duplicate edge"),
        ];
        for (edit, expected) in cases {
            let mut cockpit = sample_cockpit();
            edit(&mut cockpit);
            let error = normalize_cockpit_document(cockpit).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
        for id in [".", "..", ".hidden", "main.json", "a/b", ""] {
            assert!(cockpit_state_dir(Path::new("/r"), id).is_err(), "{id}");
        }
    }
}
