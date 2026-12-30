//! A note of the person for one helper. The agent that leads hears of it in one line, and gets the
//! note itself when the helper ends without having read it.

use std::collections::HashMap;

use cecil_store::AgentState;
use serde_json::{Value, json};

use crate::notes::inbox_entry;
use crate::{AgentError, AgentService};

use crate::types::{CallerContext, ToolResponse, ToolVerb};

/// A helper was told to keep to its part, so it would leave other wishes alone.
const FOR_HELPER: &str = "The person wrote this to you in the cecil app. Do it next, also when it \
                          is not in the part you were given, then notes reply.";

impl AgentService {
    /// Gives the note `input` (as for `notes add`) to helper `agent`. `None` when it is no helper
    /// at work: then nothing is saved.
    pub async fn tell_helper(
        &self,
        project: &str,
        agent: &str,
        mut input: Value,
    ) -> Result<Option<ToolResponse>, AgentError> {
        let session = self.crew().helper_session(agent);
        let Some(session) = session.filter(|_| self.helper_at_work(agent).is_some()) else {
            return Ok(None);
        };
        let job = self.helpers().job_of(&session).unwrap_or_default();
        let words = input["text"].as_str().unwrap_or_default().to_string();
        (input["action"], input["project"], input["to"]) =
            (json!("add"), json!(project), json!(session));
        let person = CallerContext::for_channel("desktop");
        let saved = self.call(ToolVerb::Notes, input, person).await?;
        if !saved.ok {
            return Ok(Some(saved));
        }
        let line = format!(
            "For you to know: the person told your helper \"{job}\": {words}. That helper does it, \
             so do not do it too or undo it. If its report says it did not, do it yourself."
        );
        let copy = inbox_entry("told_helper", line);
        let id = saved.data["note"]["id"].clone();
        let state = self.agent_state();
        let told = state.update(project, |state| {
            let mut lines = state.inbox.iter_mut();
            if let Some(line) = lines.find(|line| line["noteId"] == id) {
                let words = line["text"].as_str().unwrap_or_default();
                line["text"] = json!(format!("{words}. {FOR_HELPER}"));
            }
            state.inbox.push(copy);
        });
        told.await?;
        Ok(Some(saved))
    }

    /// What the person wrote to a helper that has not read it, by agent.
    pub fn notes_on_the_way(&self, state: &AgentState) -> HashMap<String, String> {
        (state.inbox.iter())
            .filter_map(|line| {
                let agent = self.crew().agent_of(line["to"].as_str()?)?;
                self.helper_at_work(&agent)?;
                let mut notes = state.notes.iter();
                let note = notes.find(|note| note["id"] == line["noteId"])?;
                Some((agent, note["text"].as_str()?.to_string()))
            })
            .collect()
    }

    /// Notes for helpers that no longer work are for the agent that leads.
    pub(crate) fn free_notes_of_ended_helpers(&self, state: &mut AgentState) {
        let ended = |line: &Value| line["to"].as_str().is_some_and(|to| self.has_ended(to));
        let mut freed = Vec::new();
        for line in state.inbox.iter_mut().filter(|line| ended(line)) {
            let words = line["text"].as_str().unwrap_or_default();
            let words = words.trim_end_matches(FOR_HELPER).trim_end_matches(". ");
            line["text"] = json!(format!("The helper ended before it read this: {words}"));
            line["to"] = Value::Null;
            freed.push(line["noteId"].clone());
        }
        for note in state.notes.iter_mut().filter(|n| freed.contains(&n["id"])) {
            note["to"] = Value::Null;
        }
    }

    fn has_ended(&self, session: &str) -> bool {
        session.contains('/') && self.helpers().job_of(session).is_none()
    }

    /// What the helpers that ended did not read, for the agent that leads. It stays in the inbox
    /// until `take_unread_of_helpers`.
    pub async fn unread_of_helpers(&self, project: &str) -> Result<Vec<String>, AgentError> {
        let mut state = self.agent_state().read(project).await?;
        Ok(self.unread_in(&mut state))
    }

    /// Takes it out, once the agent that leads has it.
    pub async fn take_unread_of_helpers(&self, project: &str) -> Result<Vec<String>, AgentError> {
        if self.unread_of_helpers(project).await?.is_empty() {
            return Ok(Vec::new());
        }
        let state = self.agent_state();
        Ok((state.update(project, |state| self.unread_in(state))).await?)
    }

    fn unread_in(&self, state: &mut AgentState) -> Vec<String> {
        let unread = |line: &Value| line["to"].as_str().is_some_and(|to| self.has_ended(to));
        let (left, rest) = std::mem::take(&mut state.inbox)
            .into_iter()
            .partition(unread);
        state.inbox = left;
        self.free_notes_of_ended_helpers(state);
        let taken = crate::notes::read_inbox(state, &CallerContext::for_channel("mcp"));
        state.inbox = rest;
        let words = taken.iter().filter_map(|line| line["text"].as_str());
        words.map(str::to_string).collect()
    }
}
