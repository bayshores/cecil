//! Side chats: short talks next to the main chat of a video, kept in a folder of their own. What
//! counts for the main chat (its link to the video, a restart, its waiting messages) never sees
//! them.

use cecil_schema::AgentsSettings;
use cecil_store::AgentState;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::handover::so_far;
use super::{ChatManager, ChatThread, Keep};
use crate::AgentService;
use crate::providers::ProviderKind;
use crate::types::AgentError;

/// The side chats kept for one video. A new one pushes out the oldest.
pub const KEPT_SIDE_CHATS: usize = 5;
/// The most text of the main chat that goes along with one question, about 6,000 tokens.
const MAIN_CHAT_BYTES: usize = 24_000;

/// What a side chat has on top of its messages.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SideState {
    /// The last message of the main chat that its agent got.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    main_seen: Option<String>,
    /// The agent the person chose here. `None`: the main chat's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<AgentChoice>,
}

/// An agent app with its model and effort, by the names the settings use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentChoice {
    pub app: ProviderKind,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
}

const LIST: &str = "sideChats";

fn listed(extra: &std::collections::BTreeMap<String, Value>) -> Vec<String> {
    let ids = extra.get(LIST).and_then(Value::as_array);
    ids.into_iter()
        .flatten()
        .filter_map(|id| id.as_str().map(str::to_string))
        .collect()
}

impl ChatThread {
    /// The agent that answers in this side chat: its own, or the one the settings name.
    pub fn side_agent(&self, settings: &AgentsSettings) -> AgentChoice {
        let own = self.side.as_ref().and_then(|side| side.agent.clone());
        own.unwrap_or_else(|| {
            let app = ProviderKind::parse(&settings.app).unwrap_or(ProviderKind::ClaudeCode);
            AgentChoice {
                app,
                model: settings.models.get(app.as_str()).cloned(),
                effort: settings.efforts.get(app.as_str()).cloned(),
            }
        })
    }
}

impl ChatManager {
    /// Starts a side chat of `project_id`.
    pub async fn create_side_chat(
        &self,
        svc: &AgentService,
        app: ProviderKind,
        project_id: &str,
    ) -> Result<ChatThread, AgentError> {
        let thread = self.new_thread(app, Some(project_id), Some(SideState::default()))?;
        let id = thread.id.clone();
        let old = svc.agent_state().update(project_id, |state| {
            let mut ids = listed(&state.extra);
            ids.insert(0, id);
            let old = ids.split_off(ids.len().min(KEPT_SIDE_CHATS));
            state.extra.insert(LIST.to_string(), json!(ids));
            old
        });
        for id in old.await? {
            self.cancel_run(svc, &id)?;
            self.forget(&id);
        }
        self.emit_chat_event(svc, &thread, None);
        Ok(thread)
    }

    /// Gives a side chat an agent of its own.
    pub fn set_side_agent(
        &self,
        svc: &AgentService,
        chat_id: &str,
        agent: AgentChoice,
    ) -> Result<(), AgentError> {
        let (thread, ()) = self.change_thread(chat_id, |thread| {
            thread.side.get_or_insert_default().agent = Some(agent);
            Ok((Keep::Saved, ()))
        })?;
        self.emit_chat_event(svc, &thread, None);
        Ok(())
    }

    /// The side chats of the video with this state, newest first.
    pub fn side_chats(&self, state: &AgentState) -> Result<Vec<ChatThread>, AgentError> {
        let ids = listed(&state.extra);
        let chats = ids.iter().filter_map(|id| self.load_thread(id).transpose());
        chats.collect()
    }

    /// What `app` gets with `question` in the side chat `chat_id`: the main chat as far as it has
    /// not seen it, and the side chat itself when it remembers nothing. The main chat counts as
    /// seen from here on.
    pub fn side_prompt(
        &self,
        chat_id: &str,
        app: ProviderKind,
        main: Option<&ChatThread>,
        question: &str,
    ) -> Result<String, AgentError> {
        let (_, prompt) = self.change_thread(chat_id, |side| {
            // Another app can't go on with this one's session.
            if side.app != app {
                side.app = app;
                side.session = None;
            }
            let seen = side.side.take().unwrap_or_default();
            let messages = main.map_or(&[][..], |main| &main.messages);
            let known = side.session.as_ref().and(seen.main_seen.as_ref());
            let from = known
                .and_then(|seen| messages.iter().position(|m| m.id == *seen))
                .map_or(0, |at| at + 1);
            let video = side.project_id.as_deref().unwrap_or("the open one");
            let mut parts = vec![format!("The video is project {video}.")];
            if let Some(said) = so_far(&messages[from..], MAIN_CHAT_BYTES) {
                let head = if from == 0 {
                    "The main chat about this video so far, oldest first"
                } else {
                    "New in the main chat since your last answer"
                };
                parts.push(format!("{head}:\n\n{said}"));
            }
            if side.session.is_none() {
                let asked = side.messages.iter().rposition(|m| m.text == question);
                let earlier = &side.messages[..asked.unwrap_or(side.messages.len())];
                if let Some(said) = so_far(earlier, MAIN_CHAT_BYTES) {
                    parts.push(format!("This side chat so far:\n\n{said}"));
                }
            }
            parts.push(format!(
                "The person asks you, in the side chat:\n\n{question}"
            ));
            side.side = Some(SideState {
                main_seen: messages.last().map(|m| m.id.clone()),
                ..seen
            });
            Ok((Keep::Saved, parts.join("\n\n")))
        })?;
        Ok(prompt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ChatRole;
    use crate::test_support::{TempWorkspace, create_sample_project};

    #[tokio::test]
    async fn a_side_chat_knows_the_main_chat_and_the_sixth_pushes_out_the_first() {
        let ws = TempWorkspace::new("side-chats");
        let svc = ws.service();
        let pid = create_sample_project(&svc, "Bell").await;
        let (chats, sides) = (svc.chat(), svc.side_chats());
        let main = chats.create_thread(&svc, ProviderKind::ClaudeCode, Some(&pid));
        let main = main.await.expect("main chat").id;
        let say = |role: ChatRole, text: &str| {
            let said = chats.change_thread(&main, |thread| {
                thread.add_message(role, text);
                Ok((Keep::Saved, ()))
            });
            said.expect("said").0
        };
        say(ChatRole::User, "Make a bell film");
        let now = say(ChatRole::Agent, "It rings at dawn.");

        let app = ProviderKind::Codex;
        let side = sides.create_side_chat(&svc, app, &pid).await.expect("side");
        let ask = |question: &str, main: &ChatThread| {
            let asked = sides.append_user_message(&svc, &side.id, question);
            asked.expect("asked");
            let prompt = sides.side_prompt(&side.id, app, Some(main), question);
            prompt.expect("a prompt")
        };
        let first = ask("Why dawn?", &now);
        assert!(first.contains("Agent: It rings at dawn."), "{first}");
        assert_eq!(first.matches("Why dawn?").count(), 1, "{first}");
        let kept = sides.change_thread(&side.id, |side| {
            side.session = Some("s1".to_string());
            Ok((Keep::Saved, ()))
        });
        kept.expect("a session");
        let now = say(ChatRole::User, "Make it blue");
        let second = ask("Which blue?", &now);
        assert!(second.contains("Person: Make it blue"), "{second}");
        assert!(!second.contains("dawn"), "{second}");
        assert!(!ask("Sure?", &now).contains("Make it blue"));
        // Another app remembers nothing, so it gets both chats.
        let prompt = sides.side_prompt(&side.id, ProviderKind::Agy, Some(&now), "Hm?");
        let prompt = prompt.expect("a prompt");
        assert!(prompt.contains("Make a bell film") && prompt.contains("Which blue?"));

        // The main chat stays the video's chat, and only the newest side chats stay.
        for _ in 0..KEPT_SIDE_CHATS {
            let next = sides.create_side_chat(&svc, app, &pid);
            next.await.expect("one more");
        }
        let linked = chats.thread_for_project(&svc, &pid).await.expect("read");
        assert_eq!(linked.expect("linked").id, main);
        let after_restart = ChatManager::for_side_chats(&svc.config().data_dir);
        let state = svc.agent_state().read(&pid).await.expect("state");
        let left = after_restart.side_chats(&state).expect("list");
        assert_eq!(left.len(), KEPT_SIDE_CHATS);
        assert!(left.iter().all(|chat| chat.id != side.id));
        assert!(!sides.thread_folder(&side.id).exists());
    }
}
