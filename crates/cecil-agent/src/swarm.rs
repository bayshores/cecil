//! The teams of equal agents that an older cecil started: kept to read, never started again. Today
//! one agent leads its own helpers (`helpers.rs`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::providers::ProviderKind;

/// How many videos are remembered, with a team or without one.
const MAX_KEPT: usize = 50;

/// What a member of an old team was for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwarmRolePreset {
    Director,
    Motion,
    Sound,
    Critic,
    Research,
}

impl SwarmRolePreset {
    /// Parse a role preset from a wire id or label (case-insensitive).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "director" => Some(Self::Director),
            "motion" => Some(Self::Motion),
            "sound" => Some(Self::Sound),
            "critic" => Some(Self::Critic),
            "research" => Some(Self::Research),
            _ => None,
        }
    }
}

/// The app and the job of one member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmWorkerSpec {
    pub id: String,
    pub role: String,
    pub provider: ProviderKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// How a member ended. One that cecil never heard the end of was stopped with cecil.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwarmWorkerStatus {
    Done,
    Failed,
    #[serde(alias = "queued", alias = "running", alias = "paused")]
    Stopped,
}

/// One member and its last words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmWorkerState {
    pub spec: SwarmWorkerSpec,
    pub status: SwarmWorkerStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The last team of one video.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmSession {
    pub id: String,
    pub workers: Vec<SwarmWorkerState>,
}

/// Sanitize a project ID into a safe single filename stem (no separators or traversal).
fn sanitize_project_filename(project_id: &str) -> String {
    let trimmed = project_id.trim();
    let mut safe = true;
    let cleaned: String = trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                safe = false;
                '_'
            }
        })
        .collect();
    let stripped = cleaned.trim_matches('_');
    if safe && !stripped.is_empty() && stripped.len() <= 64 {
        return format!("{stripped}.json");
    }
    let digest = Sha256::digest(trimmed.as_bytes());
    let short_hash: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    let prefix: String = stripped.chars().take(48).collect();
    let stem = if prefix.is_empty() {
        format!("project-{short_hash}")
    } else {
        format!("{prefix}-{short_hash}")
    };
    format!("{stem}.json")
}

/// Reads the old teams. No file is written anymore, so each video is read once.
#[derive(Debug)]
pub struct OldTeams {
    folder: PathBuf,
    read: Mutex<HashMap<String, Option<SwarmSession>>>,
}

impl OldTeams {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            folder: data_dir.join("agent").join("swarms"),
            read: Mutex::default(),
        }
    }

    /// The last team on `project_id`. A file cecil cannot read is no team.
    pub fn of(&self, project_id: &str) -> Option<SwarmSession> {
        let mut read = self.read.lock().expect("old teams lock poisoned");
        if let Some(known) = read.get(project_id) {
            return known.clone();
        }
        if read.len() >= MAX_KEPT {
            read.clear();
        }
        let file = self.folder.join(sanitize_project_filename(project_id));
        let team = std::fs::read(file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        read.insert(project_id.to_string(), team.clone());
        team
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_team_of_an_older_cecil_can_still_be_read() {
        let ws = crate::test_support::TempWorkspace::new("old-teams");
        let folder = ws.dir.join("agent").join("swarms");
        std::fs::create_dir_all(&folder).expect("the folder");
        let member = |id: &str, status: &str| {
            serde_json::json!({
                "spec": { "id": id, "role": id, "provider": "codex", "effort": "high",
                    "focus": "music bed" },
                "agentName": "Agent 1", "status": status, "summary": "Found a hit",
                "output": "All of it", "startedAt": "2026-12-20T18:00:00Z",
            })
        };
        let saved = serde_json::json!({
            "id": "t1", "projectId": "proj-42", "goal": "A film",
            "createdAt": "2026-12-20T18:00:00Z",
            "workers": [member("director", "done"), member("sound", "running")],
        });
        std::fs::write(folder.join("proj-42.json"), saved.to_string()).expect("the team");

        let teams = OldTeams::new(ws.dir.clone());
        let team = teams.of("proj-42").expect("a team");
        let ends: Vec<_> = team.workers.iter().map(|worker| worker.status).collect();
        assert_eq!(ends, [SwarmWorkerStatus::Done, SwarmWorkerStatus::Stopped]);
        assert_eq!(team.workers[0].summary.as_deref(), Some("Found a hit"));
        assert_eq!(teams.of("proj-43"), None);
    }

    #[test]
    fn sanitize_project_filename_blocks_path_traversal() {
        let safe_name = sanitize_project_filename("../../etc/passwd");
        assert!(!safe_name.contains('/'));
        assert!(!safe_name.contains('\\'));
        assert!(!safe_name.contains(".."));
        assert!(safe_name.ends_with(".json"));
        assert_eq!(sanitize_project_filename("proj-42"), "proj-42.json");
        assert_ne!(
            sanitize_project_filename("a/b"),
            sanitize_project_filename("a_b")
        );
    }
}
