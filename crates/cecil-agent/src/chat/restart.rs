//! A turn that ended because the app closed: it goes on by itself when the app is back at once
//! (setup's restart, macOS "Quit & Reopen", an update), and is shown as stopped otherwise.

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use cecil_store::write_atomic;
use serde::{Deserialize, Serialize};

use super::{ChatManager, ChatRunState, ChatThread};

/// The app counts as restarted, not closed, when it is back within this long.
const RESTART_MS: i64 = 2 * 60 * 1000;

/// The chats whose agent worked when the app quit.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AtQuit {
    at_ms: i64,
    chats: Vec<String>,
}

impl ChatManager {
    /// The app says that it runs the agents of this data folder. Another process (a command, an
    /// agent's own cecil) also reads the chats, and must not take a running turn for a stopped one.
    pub fn own_runs(&self) {
        self.owns_runs.store(true, Ordering::Relaxed);
    }

    /// A chat just read from its file: a turn of an earlier start of the app runs no more.
    pub(super) fn end_lost_run(&self, thread: &mut ChatThread) {
        if self.owns_runs.load(Ordering::Relaxed) && thread.state.is_alive() {
            thread.state = ChatRunState::Cancelled;
            thread.active_tool = None;
            thread.streaming_words.clear();
        }
    }

    fn at_quit_file(&self) -> PathBuf {
        self.chat_dir.with_file_name("chat-at-quit.json")
    }

    /// Writes down which agents work, for the next start. Call it when the app quits.
    pub fn note_quit(&self, now_ms: i64) {
        let chats: Vec<String> = {
            let running = self.active_cancels.read().expect("active cancels lock");
            running.keys().cloned().collect()
        };
        if chats.is_empty() || !self.owns_runs.load(Ordering::Relaxed) {
            return;
        }
        let note = AtQuit {
            at_ms: now_ms,
            chats,
        };
        if let Ok(bytes) = serde_json::to_vec(&note) {
            let _ = write_atomic(&self.at_quit_file(), &bytes);
        }
    }

    /// The chats a restart cut off. The note is gone before anything starts, so a turn that takes
    /// the app down with it is not started again and again.
    pub fn take_cut_off(&self, now_ms: i64) -> Vec<ChatThread> {
        if !self.owns_runs.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let path = self.at_quit_file();
        let Ok(bytes) = std::fs::read(&path) else {
            return Vec::new();
        };
        if std::fs::remove_file(&path).is_err() {
            return Vec::new();
        }
        serde_json::from_slice::<AtQuit>(&bytes)
            .ok()
            .filter(|note| (0..=RESTART_MS).contains(&(now_ms - note.at_ms)))
            .into_iter()
            .flat_map(|note| note.chats)
            .filter_map(|id| self.load_thread(&id).ok().flatten())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgentService;
    use crate::providers::ProviderKind;
    use crate::types::ServiceConfig;

    #[tokio::test]
    async fn a_turn_goes_on_once_after_a_restart_and_is_stopped_after_a_close() {
        let dir = std::env::temp_dir().join(format!("cecil-cut-off-{}", uuid::Uuid::new_v4()));
        let svc = AgentService::open(ServiceConfig::new(&dir)).expect("open service");
        let app = ChatManager::new(&dir);
        app.own_runs();
        let chat = app
            .create_thread(&svc, ProviderKind::Agy, Some("p1"))
            .await
            .unwrap()
            .id;
        let next_start = || {
            let app = ChatManager::new(&dir);
            app.own_runs();
            app
        };
        let state = |app: &ChatManager| app.load_thread(&chat).unwrap().unwrap().state;

        app.note_quit(1_000);
        assert!(next_start().take_cut_off(2_000).is_empty(), "nothing ran");

        let _stop = app.start_run(&svc, &chat).unwrap();
        // Another process sees the turn run, and takes nothing.
        let other = ChatManager::new(&dir);
        assert!(state(&other).is_alive());

        app.note_quit(1_000);
        assert!(other.take_cut_off(2_000).is_empty());
        let back = next_start();
        let cut_off = back.take_cut_off(2_000);
        assert_eq!(cut_off.len(), 1);
        assert_eq!(cut_off[0].id, chat);
        assert!(next_start().take_cut_off(2_000).is_empty(), "only once");

        // Opened again much later, or after a crash: the chat no longer says that it runs.
        app.note_quit(1_000);
        let later = next_start();
        assert!(later.take_cut_off(1_000 + RESTART_MS + 1).is_empty());
        assert_eq!(state(&later), ChatRunState::Cancelled);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
