//! The storyboard in the player and the timeline while the person decides about it: which other
//! versions its shots have, and which shot's versions are open. The shots themselves are
//! `OpenVideo::storyboard`, as for every video.

use serde::{Deserialize, Serialize};

use super::AppState;

/// What the person decides about. Neither moment lets them change the video by hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoardMoment {
    /// The storyboard's own film is on the screen. It is not the project: nothing exports it.
    Storyboard,
    /// The video is on the screen, with a look in it that the storyboard did not have.
    NewLook,
}

/// One way to make a shot. A is the one in the film now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardVersion {
    pub letter: char,
    pub name: String,
}

/// The versions of one shot that stand in the place of the lanes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenVersions {
    /// The shot, by its place in the film.
    pub shot: usize,
    /// The version that plays on the big picture, by its place in the shot's list.
    pub watched: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoardView {
    pub moment: BoardMoment,
    /// The question it belongs to ("C1").
    pub question: String,
    /// Where the playhead goes when the question comes.
    pub opens_at: f64,
    /// Each shot's versions, in film order.
    pub versions: Vec<Vec<BoardVersion>>,
    /// The picked shot, by its place in the film: the one at the playhead.
    #[serde(default)]
    pub picked: usize,
    #[serde(default)]
    pub open: Option<OpenVersions>,
}

impl BoardView {
    /// The version on the big picture, while a shot's versions are open.
    pub fn watched(&self) -> Option<&BoardVersion> {
        let open = self.open.as_ref()?;
        self.versions.get(open.shot)?.get(open.watched)
    }

    /// The picked shot has more than the one version in the film.
    pub fn picked_has_versions(&self) -> bool {
        (self.versions.get(self.picked)).is_some_and(|versions| versions.len() > 1)
    }
}

impl AppState {
    /// The storyboard's own film is on the screen, not the project.
    pub fn shows_storyboard_film(&self) -> bool {
        (self.board.as_ref()).is_some_and(|board| board.moment == BoardMoment::Storyboard)
    }

    /// The shot at the playhead, by its place in the film.
    pub fn shot_at_playhead(&self) -> Option<usize> {
        let spans = self.shot_spans();
        let at = (spans.iter()).position(|(_, end)| self.playhead_secs < *end);
        at.or(spans.len().checked_sub(1))
    }

    /// Picks the shot at the playhead, so the buttons always mean the shot on the big picture.
    /// Versions of a shot the playhead left are put away; gives whether that happened.
    pub(crate) fn pick_shot_at_playhead(&mut self) -> bool {
        if self.board.is_none() {
            return false;
        }
        let at = self.shot_at_playhead();
        for (index, shot) in self.video.storyboard.iter_mut().enumerate() {
            shot.selected = Some(index) == at;
        }
        let Some(board) = &mut self.video.board else {
            return false;
        };
        board.picked = at.unwrap_or_default();
        let left = board.open.as_ref().is_some_and(|o| Some(o.shot) != at);
        if left {
            board.open = None;
        }
        left
    }

    /// Takes over the storyboard the engine sends. Open versions stay while their shot still has
    /// them; a new question opens on its own moment.
    pub(crate) fn follow_board(&mut self, new: Option<BoardView>) {
        let old = self.video.board.take();
        self.video.board = new.map(|mut new| {
            match old.filter(|old| old.question == new.question) {
                Some(old) => {
                    new.open = (old.open)
                        .filter(|open| old.versions.get(open.shot) == new.versions.get(open.shot));
                }
                None => {
                    self.video.playing = false;
                    self.video.playhead_secs = new.opens_at;
                    self.video.opened_on_picture = false;
                }
            }
            new
        });
        if self.video.board.is_some() {
            // Only shots are picked on a storyboard.
            for layer in &mut self.video.layers {
                layer.selected = false;
            }
        }
        self.pick_shot_at_playhead();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_versions_last_as_long_as_their_shot_does() {
        let mut state = crate::fixtures::fixture("storyboard-versions").expect("fixture");
        let board = state.board.clone().expect("a storyboard");
        let shot = board.open.as_ref().expect("open versions").shot;
        assert_eq!(board.watched().map(|v| v.letter), Some('B'));

        // The same storyboard again keeps them open, and the playhead stays.
        let at = state.playhead_secs;
        let sent = BoardView {
            open: None,
            ..board.clone()
        };
        state.follow_board(Some(sent.clone()));
        assert_eq!(state.board, Some(board));
        assert_eq!(state.playhead_secs, at);

        // The shot has other versions now, or the playhead left it: they are put away.
        let mut changed = sent.clone();
        changed.versions[shot].pop();
        state.follow_board(Some(changed));
        assert!(state.board.as_ref().is_some_and(|b| b.open.is_none()));
        state.board.as_mut().expect("board").open = Some(OpenVersions { shot, watched: 0 });
        state.playhead_secs = 0.5;
        assert!(state.pick_shot_at_playhead());
        assert!(state.storyboard[0].selected && !state.storyboard[shot].selected);
    }

    /// The video was loaded behind Home already, where its picture shows another moment.
    #[test]
    fn a_video_opened_from_home_opens_where_the_new_look_shows() {
        let mut state = crate::fixtures::fixture("storyboard-new-look").expect("fixture");
        let opens_at = state.board.as_ref().expect("a question").opens_at;
        state.playhead_secs = 2.0;
        state.show_project(state.project.clone());
        assert_eq!(state.playhead_secs, opens_at);
    }
}
