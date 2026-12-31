//! What the person does with the song's parts in the timeline: opens them, hears one alone or the
//! song as recorded, points at a stretch and puts the original back.

use std::sync::Arc;

use cecil_agent::timeline_edit::TimelineEditOp;
use cecil_schema::{Document, LayerType, SongPart, StemMixSpec};

use super::CecilWorkspaceView;
use crate::live_bridge::UiCommand;
use crate::timeline::TimelineEvent;
use crate::timeline::song_rows::{self, SongAbout};

/// As low as a part goes: nothing of it is heard.
const OFF_DB: f64 = -60.0;

impl CecilWorkspaceView {
    pub(super) fn song_event(&mut self, event: TimelineEvent) {
        match event {
            TimelineEvent::PointPart { part, start, end } => {
                self.state.pointed_range = Some((start, end));
                self.state.song.pointed = Some(part);
                self.state.song.about = None;
            }
            TimelineEvent::HearAlone(part) => {
                let song = &mut self.state.song;
                song.alone = (song.alone != Some(part)).then_some(part);
                song.original_until = None;
                self.sound_document = 0;
            }
            TimelineEvent::HearOriginal => {
                let Some((start, end)) = self.state.pointed_range else {
                    return;
                };
                self.state.song.original_until = Some(end);
                self.state.song.before = None;
                self.state.song.alone = None;
                self.sound_document = 0;
                self.seek_to(start);
            }
            TimelineEvent::PutOriginalBack => {
                let (Some((from, to)), Some(part)) =
                    (self.state.pointed_range, self.state.song.pointed)
                else {
                    return;
                };
                self.forget_song_range();
                self.send_bridge_cmd(UiCommand::TimelineEdit(TimelineEditOp::OriginalSong {
                    scene_index: self.state.active_scene_index,
                    part,
                    from,
                    to,
                }));
            }
            _ => {}
        }
    }

    pub(super) fn toggle_song_parts(&mut self) {
        let open = song_rows::shown(&self.state);
        self.state.song.open = Some(!open);
        if open && self.state.song.alone.take().is_some() {
            self.sound_document = 0;
        }
    }

    /// The message is about something else now.
    pub(super) fn forget_song_range(&mut self) {
        self.forget_song_about();
        if self.state.song.pointed.take().is_some() {
            self.state.pointed_range = None;
            self.comment_on_frame = false;
        }
    }

    /// What goes in front of a message about the song, so the agent knows which part or pieces of it
    /// are meant. `range` is what the message points at; seconds of the recording are not the
    /// video's, so they leave it.
    pub(super) fn about_song(&mut self, range: &mut Option<(f64, f64)>) -> Option<String> {
        self.song_stage
            .message_is_sent(self.state.song.about.is_some());
        let song = &mut self.state.song;
        let (part, about) = (song.pointed.take(), song.about.take());
        let (from, to) = (*range)?;
        match about {
            // Ids and parts as `remix_song` names them.
            Some(SongAbout::Pieces { ids, .. }) => {
                let pieces = if ids.len() == 1 { "Piece" } else { "Pieces" };
                Some(format!("[{pieces} {} of the remix]\n", ids.join(", ")))
            }
            Some(SongAbout::Original) => {
                *range = None;
                let seconds = crate::timeline::range_label(from, to);
                Some(format!("[The original song, {seconds}]\n"))
            }
            // The part's name in `mix_song`.
            None => part.map(|part| format!("[Only the {} of the song]\n", part.name())),
        }
    }

    /// The song plays as recorded only up to the end of the stretch the person asked for.
    pub(super) fn end_original_song(&mut self, now: f64) {
        if self.state.song.original_until.is_some_and(|end| now >= end) {
            self.state.song.original_until = None;
            self.state.song.before = None;
            self.sound_document = 0;
        }
    }

    /// The first song whose parts are shown and not measured yet.
    pub(super) fn wanted_song_parts(&self, scene: &cecil_schema::Scene) -> Option<String> {
        let shown = song_rows::shown(&self.state)
            || !song_rows::marks_for(scene, &self.state.lanes.music_ids).is_empty();
        let music = |layer: &&cecil_schema::Layer| self.state.lanes.music_ids.contains(&layer.id);
        let missing =
            |src: &&String| !(self.sound_peaks).has(&song_rows::part_source(src, SongPart::Drums));
        (scene.layers.iter().filter(music).map(|layer| &layer.src))
            .find(missing)
            .filter(|_| shown)
            .cloned()
    }

    /// `document` as the person asked to hear it: one part alone, or the song without its mix.
    pub(super) fn heard_document(&self, document: Arc<Document>) -> Arc<Document> {
        let song = &self.state.song;
        if song.alone.is_none() && song.original_until.is_none() {
            return document;
        }
        let mut heard = (*document).clone();
        let Some(scene) = heard.scenes.get_mut(self.state.active_scene_index) else {
            return document;
        };
        for layer in &mut scene.layers {
            let music = self.state.lanes.music_ids.contains(&layer.id);
            match song.alone {
                Some(part) if music => {
                    let mix = layer.stem_mix.get_or_insert_with(StemMixSpec::default);
                    for (other, level) in [
                        (SongPart::Drums, &mut mix.drums_db),
                        (SongPart::Bass, &mut mix.bass_db),
                        (SongPart::Vocals, &mut mix.vocals_db),
                        (SongPart::Other, &mut mix.other_db),
                    ] {
                        if other != part {
                            *level = OFF_DB;
                        }
                    }
                }
                Some(_) if matches!(layer.layer_type, LayerType::Audio | LayerType::Video) => {
                    layer.volume = 0.0;
                    layer.animations.clear();
                }
                None if music => match (self.state.pointed_range, &song.before) {
                    (_, Some(before)) if layer.remix.is_some() => {
                        layer.src.clone_from(before);
                        layer.remix = None;
                    }
                    (Some((from, _)), None) if layer.remix.is_some() => recorded(layer, from),
                    _ => cecil_audio_plan::mix_song::without_mixes(layer),
                },
                _ => {}
            }
        }
        Arc::new(heard)
    }
}

/// `layer` plays the recording from the second `from` of the scene on: what its remix has there, as
/// it was before it was cut.
pub(super) fn recorded(layer: &mut cecil_schema::Layer, from: f64) {
    let Some(remix) = layer.remix.take() else {
        return;
    };
    let second = from - layer.media_start + layer.media_offset;
    let covers = |piece: &&cecil_schema::RemixPiece| {
        piece.at < second + 0.05 && piece.at + piece.seconds > second + 0.05
    };
    // The piece laid last is the one that is heard.
    let here = remix
        .pieces
        .iter()
        .filter(covers)
        .rfind(|p| p.from.is_some());
    let Some(piece) = here else {
        layer.volume = 0.0;
        return;
    };
    let in_song = piece.from.unwrap_or(0.0) + second - piece.at;
    layer.media_offset = in_song.max(0.0);
    layer.media_start = from;
    layer.media_source_duration = remix.song_seconds;
    layer.media_duration = remix.song_seconds - layer.media_offset;
    layer.src = remix.song;
    cecil_audio_plan::mix_song::without_mixes(layer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drawer::DrawerEvent;
    use crate::shell::tests::TestEngine;
    use crate::theme::BundledFonts;

    #[gpui::test]
    fn a_pointed_part_reaches_the_agent_and_its_original_comes_back(cx: &mut gpui::TestAppContext) {
        let (engine, bridge, mut commands) = TestEngine::start("cecil-shell-song");
        let state = crate::fixtures::fixture("song-parts").expect("the fixture");
        let (view, cx) = cx.add_window_view(|_, cx| {
            CecilWorkspaceView::with_exact_state(state, BundledFonts::default(), None, cx)
        });
        let singing = TimelineEvent::PointPart {
            part: SongPart::Vocals,
            start: 24.0,
            end: 28.0,
        };
        view.update_in(cx, |v, window, cx| {
            v.live_bridge = Some(bridge);
            v.handle_timeline_event(singing.clone(), cx);
            v.handle_timeline_event(TimelineEvent::WriteAboutRange, cx);
            v.chat_draft = "bring it back, but quieter".to_string();
            v.handle_drawer_event(DrawerEvent::QueueChat, window, cx);
            assert_eq!((v.state.song.pointed, v.state.pointed_range), (None, None));
        });
        let mut sent = std::iter::from_fn(|| commands.try_recv().ok());
        let told = sent.find_map(|command| match command {
            UiCommand::QueueChat { text, range, .. } => Some((text, range)),
            UiCommand::SendRangeMessage { text, start, end } => Some((text, Some((start, end)))),
            _ => None,
        });
        let (text, range) = told.expect("a note");
        assert_eq!(
            text,
            "[Only the vocals of the song]\nbring it back, but quieter"
        );
        assert_eq!(range, Some((24.0, 28.0)));

        view.update(cx, |v, cx| {
            v.handle_timeline_event(singing, cx);
            v.handle_timeline_event(TimelineEvent::PutOriginalBack, cx);
            assert_eq!((v.state.song.pointed, v.state.pointed_range), (None, None));
            // One part alone, then all of it again.
            v.handle_timeline_event(TimelineEvent::HearAlone(SongPart::Bass), cx);
            let mut document = cecil_schema::create_document();
            document.scenes[0].layers = ["song", "voice"]
                .map(|id| cecil_schema::create_layer_with_id(LayerType::Audio, id))
                .to_vec();
            let document = Arc::new(document);
            let heard = v.heard_document(Arc::clone(&document));
            let [song, voice] = &heard.scenes[0].layers[..] else {
                panic!("two layers");
            };
            let mix = song.stem_mix.as_ref().expect("a mix");
            assert_eq!(
                [mix.bass_db, mix.drums_db, voice.volume],
                [0.0, OFF_DB, 0.0]
            );
            v.handle_timeline_event(TimelineEvent::HearAlone(SongPart::Bass), cx);
            assert_eq!(*v.heard_document(Arc::clone(&document)), *document);
        });
        let put_back = std::iter::from_fn(|| commands.try_recv().ok()).any(|command| {
            matches!(
                command,
                UiCommand::TimelineEdit(TimelineEditOp::OriginalSong {
                    part: SongPart::Vocals,
                    from: 24.0,
                    to: 28.0,
                    ..
                })
            )
        });
        assert!(put_back);
        drop(engine);
    }
}
