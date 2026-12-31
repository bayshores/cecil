//! What has the stage: the video, a question, or the page or app cecil films.

use std::borrow::Cow;

use cecil_agent::shoot_screen::ShootNow;
use serde::{Deserialize, Serialize};

use super::{
    AppScreen, AppState, DecisionKind, DecisionPayload, DecisionTarget, NeedsItem, StageMode,
};

/// The one shoot there is, as a button that leads to it needs it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FilmedVideo {
    pub project: String,
    /// It waits for the person to sign in.
    pub signs_in: bool,
}

/// What the agent does about the person's last answer, while the video has no picture to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentNext {
    StartsOver,
    ChangesIt,
    Decides,
    TriesElse,
    MakesVideo,
    /// The person said yes to the rough cut.
    Finishes,
}

impl AgentNext {
    pub fn words(self) -> &'static str {
        match self {
            Self::StartsOver => "The agent is starting over.",
            Self::ChangesIt => "The agent is changing it now.",
            Self::Decides => "The agent will decide.",
            Self::TriesElse => "The agent is trying something else.",
            Self::MakesVideo => "The agent is making your video now.",
            Self::Finishes => "The agent is finishing your video now.",
        }
    }
}

/// An agent's words for its next step ("Write the plan") as one sentence it says.
fn says_next(words: &str) -> Option<String> {
    let words = words.trim().trim_end_matches('.');
    let first = words.split_whitespace().next()?;
    if first.ends_with("ing") {
        return Some(format!("Next: {words}"));
    }
    let mut letters = words.chars();
    let start = letters.next()?;
    let rest = letters.as_str();
    // A name in capitals keeps them.
    let plain = rest.starts_with(|c: char| c.is_lowercase() || c.is_whitespace());
    let start = if plain {
        start.to_ascii_lowercase()
    } else {
        start
    };
    Some(format!("Next, I'll {start}{rest}."))
}

impl DecisionKind {
    /// The question is which of a few made versions the person wants.
    pub fn is_round_of_versions(self) -> bool {
        matches!(self, Self::TrySketch | Self::Variants)
    }
}

impl AppState {
    /// True while the stage shows the video itself. A question that only needs words or a yes
    /// is asked in the side panel, so the video stays; comparing two takes and the reference need the
    /// stage.
    pub fn stage_shows_video(&self) -> bool {
        self.stage_mode == StageMode::Live || self.asks_in_panel() || self.has_pick()
    }

    /// The agent waits for the person to pick one of a few made versions.
    fn has_pick(&self) -> bool {
        matches!(self.stage_mode, StageMode::Decision(kind) if kind.is_round_of_versions())
            && self
                .decision
                .as_ref()
                .is_some_and(|decision| !decision.options.is_empty())
    }

    /// True while the person picks one of a few made versions: they stand under the film, and the
    /// one under the pointer plays on it. The pick waits while the camera runs or the person signs
    /// in, because the buttons for those have the same place.
    pub fn picks_on_film(&self) -> bool {
        let shoot = self.filming.as_ref();
        self.has_pick() && shoot.is_none_or(|screen| screen.now == ShootNow::GettingReady)
    }

    /// True while a question with answers to tap waits: it stands over the message box.
    pub fn asks_quick(&self) -> bool {
        self.decision.is_some()
            && matches!(self.stage_mode, StageMode::Decision(kind) if kind.taps_answers())
    }

    /// True while the made versions of a choice, or the clips of a question, play on the big
    /// picture.
    pub fn plays_choices(&self) -> bool {
        let clips = |decision: &DecisionPayload| decision.quick.clips;
        self.picks_on_film() || (self.asks_quick() && self.decision.as_ref().is_some_and(clips))
    }

    /// True while the filming screen has the film's place.
    pub fn films_on_stage(&self) -> bool {
        self.film_moment().is_some()
    }

    /// True while the filming screen has the buttons that hold the agent and let it go on.
    pub fn steers_shoot(&self) -> bool {
        self.filming.is_some() && self.films_on_stage()
    }

    /// True while an agent works on the open video.
    pub fn any_agent_working(&self) -> bool {
        self.voice.working || self.crew.iter().any(|member| member.working)
    }

    /// True when a video and its controls are showing, not Home or Settings.
    pub fn video_on_screen(&self) -> bool {
        self.screen == AppScreen::YourVideo && self.stage_mode != StageMode::NewVideo
    }

    /// What cecil films while the person looks at something else.
    pub fn films_out_of_sight(&self) -> Option<&FilmedVideo> {
        let here = |filmed: &FilmedVideo| filmed.project == self.project.id;
        let filmed = self.filmed_video.as_ref();
        filmed.filter(|filmed| !self.video_on_screen() || !here(filmed))
    }

    /// True while an open question is shown in the side panel, over the conversation.
    pub fn asks_in_panel(&self) -> bool {
        matches!(
            self.stage_mode,
            StageMode::Decision(
                DecisionKind::TryQuestion
                    | DecisionKind::Material
                    | DecisionKind::Stop
                    | DecisionKind::Storyboard
                    | DecisionKind::RoughCut
                    | DecisionKind::NewLook
                    | DecisionKind::Approval
            )
        )
    }

    /// What waits for the person beside the round of made versions that is on the stage already.
    pub fn needs_beside_question(&self) -> impl Iterator<Item = &NeedsItem> {
        let round = self.decision.as_ref().filter(|_| self.has_pick());
        let round = round.map(|decision| &decision.target);
        (self.needs_items.iter()).filter(move |need| Some(&need.target()) != round)
    }

    /// True while anything in the open video waits for the person's answer.
    pub fn question_waits(&self) -> bool {
        self.decision.is_some() || self.needs_items.iter().any(|need| !need.elsewhere)
    }

    /// What the agent does while the video has nothing to show, in words. `None` when nobody works.
    pub fn agent_next_words(&self) -> Option<&'static str> {
        // Between two steps of an agent the work goes on.
        let between = self.just_worked.then_some(AgentNext::MakesVideo);
        let next = (self.agent_next.or(between)).filter(|_| self.agent_missing.is_none());
        next.map(AgentNext::words)
    }

    /// What comes next, while the agent works: on a new video what the person gets to see, else
    /// what the one agent at work said it does after its last call.
    pub fn next_to_see(&self) -> Option<Cow<'static, str>> {
        use cecil_agent::ideas_stop::ShowsNext;
        let next = self.shows_next.filter(|_| !self.question_waits());
        let words = next.map(|next| match next {
            ShowsNext::Ideas => "Next, I'll show you video ideas to pick from.",
            ShowsNext::Storyboard => "Next, I'll show a rough plan you can change.",
            ShowsNext::RoughCut => "Next, I'll show you a rough version of the video to check.",
        });
        words.map(Cow::from).or_else(|| {
            let mut at_work = self.crew.iter().filter(|agent| agent.working);
            let (Some(one), None) = (at_work.next(), at_work.next()) else {
                return None;
            };
            says_next(&one.next).map(Cow::from)
        })
    }

    /// True while the switch "Show me first" belongs over the message box: the video is new and has a
    /// stop left. A question has that place for its answers. Settings always has the switch.
    pub fn offers_show_first(&self) -> bool {
        !self.question_waits() && (self.stops_left || self.stage_awaiting_visuals())
    }

    /// What a chat without a message says.
    pub fn empty_chat_words(&self) -> Option<&'static str> {
        match self.chat_about_frames_only {
            true => Some("There aren't any messages with a time yet."),
            // The question says what to do now, or the agent does what it was told.
            false if self.question_waits() || self.agent_next.is_some() => None,
            false => Some("Tell me what you want, or drop a file in here."),
        }
    }

    /// True while the open question is about the storyboard or a new look in the video.
    pub fn asks_about_board(&self) -> bool {
        let kind = self.decision.as_ref().map(|decision| decision.kind);
        matches!(kind, Some(DecisionKind::Storyboard | DecisionKind::NewLook))
    }

    /// Takes over the question the engine sends. The made version on the big picture stays there
    /// while the same round asks.
    pub(crate) fn follow_decision(&mut self, new: Option<DecisionPayload>) {
        let old = std::mem::replace(&mut self.video.decision, new);
        if let (Some(old), Some(new)) = (old, &mut self.video.decision)
            && old.target == new.target
        {
            new.watched_index = old.watched_index;
            new.quick.picked = old.quick.picked;
            new.quick.wrote = old.quick.wrote;
        }
    }

    fn agent_messages(&self) -> usize {
        self.chat_messages.iter().filter(|m| !m.is_user).count()
    }

    /// The person wrote to the open question: it steps back while the agent reads.
    pub(crate) fn note_reading(&mut self) {
        let said = self.agent_messages();
        if let Some(open) = &mut self.video.decision {
            open.quick.wrote = Some(said);
        }
    }

    /// The agent said something and its question is still open: it stands there again.
    pub(crate) fn follow_reading(&mut self) {
        let said = self.agent_messages();
        if let Some(open) = &mut self.video.decision
            && open.quick.wrote.is_some_and(|before| said > before)
        {
            open.quick.wrote = None;
        }
    }

    /// True while the open question is about the storyboard: it is asked where the talk ends, over
    /// the message box, because the message box is one of its answers.
    pub fn asks_over_message_box(&self) -> bool {
        matches!(
            self.stage_mode,
            StageMode::Decision(
                DecisionKind::Storyboard | DecisionKind::RoughCut | DecisionKind::NewLook
            )
        )
    }

    /// What the empty message box offers while something waits for the person's answer.
    pub fn other_answer_words(&self) -> Option<&'static str> {
        let wrote = (self.decision.as_ref()).is_some_and(|open| open.quick.wrote.is_some());
        if wrote && self.asks_over_message_box() {
            None
        } else if self.asks_over_message_box() {
            Some("Or tell me what to change")
        } else if self.picks_on_film() {
            let by_ear = (self.decision.as_ref()).is_some_and(|asked| !asked.mixes.is_empty());
            Some(if by_ear {
                "Or tell me what you want"
            } else {
                "Pick one or ask a question"
            })
        } else if self.asks_quick() {
            Some("Or tell me in your own words")
        } else if self.decision.is_some() || self.open_render_failed().is_some() {
            Some("Or tell me something else")
        } else {
            None
        }
    }

    /// True while what the person types is about the open question. The agent waits there, so words
    /// kept for "after this turn" would never reach it. A permission is only given by its buttons.
    pub fn words_go_to_question(&self) -> bool {
        let asks = |kind: DecisionKind| kind.taps_answers() || kind == DecisionKind::Stop;
        self.asks_over_message_box()
            || self.has_pick()
            || matches!(self.stage_mode, StageMode::Decision(kind) if asks(kind))
    }
}

impl NeedsItem {
    /// The project and item id that identify this waiting card across syncs and restarts.
    pub fn target(&self) -> DecisionTarget {
        DecisionTarget::new(self.project_id.clone(), self.id.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pick_waits_while_the_camera_runs() {
        let pick = crate::fixtures::fixture("pick").expect("the fixture");
        assert!(pick.picks_on_film());
        let mut state = crate::fixtures::fixture("filming").expect("the fixture");
        (state.stage_mode, state.decision) = (pick.stage_mode, pick.decision.clone());
        assert!(state.films_on_stage() && !state.picks_on_film());
        state.filming.as_mut().expect("a shoot").now = ShootNow::GettingReady;
        assert!(!state.films_on_stage() && state.picks_on_film());

        // The round on the stage has no second card in the panel; what else waits keeps its own.
        state.decision = AppState::demo_decision_try().video.decision;
        let round = state.decision.as_ref().expect("a round").target.clone();
        let waits = |id: &str| NeedsItem {
            id: id.to_string(),
            label: "Which idea?".to_string(),
            detail: String::new(),
            kind: "try".to_string(),
            project_id: round.project_id.clone(),
            elsewhere: false,
            options: Vec::new(),
        };
        state.needs_items = vec![waits("T1"), waits("C9")];
        let cards: Vec<_> = state
            .needs_beside_question()
            .map(|n| n.id.as_str())
            .collect();
        assert_eq!(cards, ["C9"]);
    }

    #[test]
    fn a_thinking_agent_says_what_it_does_next() {
        let agent = |next: &str| super::super::CrewMember {
            working: true,
            next: next.into(),
            ..Default::default()
        };
        let mut state = AppState::demo_populated();
        (state.shows_next, state.crew) = (None, vec![agent("fix the title")]);
        let says = |state: &AppState| state.next_to_see().map(Cow::into_owned);
        assert_eq!(says(&state).as_deref(), Some("Next, I'll fix the title."));
        let said = |next: &str| says_next(next).unwrap_or_default();
        assert_eq!(said("Write the plan."), "Next, I'll write the plan.");
        assert_eq!(said("fixing the title"), "Next: fixing the title");
        // Nothing is made up for one that did not say it, and two agents have no one next step.
        state.crew = vec![agent("")];
        assert_eq!(state.next_to_see(), None);
        state.crew = vec![agent("fix the title"), agent("cut the song")];
        assert_eq!(state.next_to_see(), None);
    }
}
