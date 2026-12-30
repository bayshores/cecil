//! The files given with `--picture`, put where a made-up screen needs them. Snapshot runs only.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{Context, RenderImage};

use super::shot_index_at;
use crate::shell::CecilWorkspaceView;

/// The files given with `--picture`, decoded once. In an editor state they are the shots in
/// order, and the one under the playhead is the stage's frame; in a state with no shots (Home)
/// they are the projects' posters in list order.
#[derive(Clone, Default)]
pub struct FixturePictures {
    files: Vec<(PathBuf, Arc<RenderImage>)>,
}

thread_local! {
    static SHOTS: RefCell<HashMap<String, Arc<RenderImage>>> = RefCell::new(HashMap::new());
    /// The film's shots in order, for `fixture_film_picture`: when each ends (0 to 1) and its id.
    static FILM: RefCell<Vec<(f64, String)>> = const { RefCell::new(Vec::new()) };
}

/// Snapshot runs only: the `--picture` of the shot at `share` (0 to 1) of the film.
pub fn fixture_film_picture(share: f64) -> Option<Arc<RenderImage>> {
    let shot = FILM.with_borrow(|film| {
        let shot = film.iter().find(|(end, _)| share < *end).or(film.last());
        shot.map(|(_, id)| id.clone())
    })?;
    fixture_shot_picture(&shot)
}

/// Snapshot runs only: the picture of the choice at `index`, the `--picture` of that shot.
pub fn fixture_choice_picture(index: usize) -> Option<Arc<RenderImage>> {
    let id = FILM.with_borrow(|film| film.get(index).map(|(_, id)| id.clone()))?;
    fixture_shot_picture(&id)
}

/// Snapshot runs only: the first two `--picture`s as the last change, before and after.
pub fn fixture_change() -> Option<crate::change_view::ChangePair> {
    Some(crate::change_view::ChangePair {
        moment: cecil_agent::change_pictures::ChangedMoment {
            scene_index: 0,
            time_secs: 0.0,
        },
        before: fixture_choice_picture(0)?,
        after: fixture_choice_picture(1)?,
    })
}

/// Snapshot runs only: the `--picture` of the shot `shot_id`. Always `None` in a normal launch.
pub fn fixture_shot_picture(shot_id: &str) -> Option<Arc<RenderImage>> {
    SHOTS.with(|shots| shots.borrow().get(shot_id).cloned())
}

impl FixturePictures {
    /// Reads the files (jpg, png or webp); the first one that cannot be read is the error.
    pub fn load(paths: &[PathBuf]) -> Result<Self, String> {
        let files = paths
            .iter()
            .map(|path| {
                crate::new_video::decode_poster_image(path)
                    .map(|image| (path.clone(), image))
                    .ok_or_else(|| format!("cannot read the picture {}", path.display()))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { files })
    }

    /// Puts the pictures where the shown state needs them. Does nothing without pictures.
    pub(crate) fn apply(
        &self,
        view: &mut CecilWorkspaceView,
        cx: &mut Context<CecilWorkspaceView>,
    ) {
        if self.files.is_empty() {
            return;
        }
        for work in &mut view.state.making {
            for (made, (path, _)) in work.tries.iter_mut().zip(&self.files) {
                made.picture.clone_from(path);
            }
        }
        let state = &view.state;
        let clips = state.decision.as_ref().filter(|asked| asked.quick.clips);
        if let Some(asked) = clips {
            // The clips of a question's answers, and the one that plays.
            let id = |index: usize| format!("choice-{index}");
            let files = || self.files.iter().enumerate();
            SHOTS.set((files().map(|(index, (_, image))| (id(index), image.clone()))).collect());
            FILM.set(files().map(|(index, _)| (1.0, id(index))).collect());
            let at = asked.watched_index.min(self.files.len() - 1);
            view.show_stage_image(Some(self.files[at].1.clone()));
        } else if state.storyboard.is_empty() {
            for (project, (path, _)) in state.projects.iter().zip(self.files.iter().cycle()) {
                if crate::projects::cached_poster(&project.id).is_none() {
                    crate::projects::store_poster(&project.id, project.rev, Some(path));
                }
            }
            view.show_stage_image(None);
        } else {
            SHOTS.with(|shots| {
                *shots.borrow_mut() = state
                    .storyboard
                    .iter()
                    .zip(&self.files)
                    .map(|(shot, (_, image))| (shot.id.clone(), image.clone()))
                    .collect();
            });
            let whole = state.project.duration_secs.max(0.1);
            let mut end = 0.0;
            FILM.set(
                (state.storyboard.iter())
                    .map(|shot| {
                        end += shot.duration_secs / whole;
                        (end, shot.id.clone())
                    })
                    .collect(),
            );
            // Of a storyboard's versions the one that is watched is on the stage.
            let open = state.board.as_ref().and_then(|board| board.open.as_ref());
            let at = open.map_or_else(
                || shot_index_at(state, state.playhead_secs),
                |open| open.shot + open.watched,
            );
            let at = at.min(self.files.len() - 1);
            view.show_stage_image(Some(self.files[at].1.clone()));
        }
        cx.notify();
    }
}
