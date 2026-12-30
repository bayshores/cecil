//! The waves of the sounds on screen: asks for the ones that are missing and hands the kept ones to
//! the timeline and the desk.

use super::CecilWorkspaceView;
use crate::timeline::song_rows;

impl CecilWorkspaceView {
    /// Asks for the waveform peaks of the first sound clip the open timeline shows (nearest the
    /// playhead first) whose file has none here yet. One file at a time, and only while the
    /// window is in front with the timeline open; the answer redraws the clips
    /// (`LiveEvent::SoundPeaks`).
    pub(super) fn request_sound_peaks(&mut self) {
        if self.sound_peaks_job || !self.window_active {
            return;
        }
        // A song on the stage's desk first: the desk shows it while there is no picture yet.
        // Skip songs whose peaks were already populated (for example from soundtrack measure.energy).
        let desk_song = self.state.desk.iter().find_map(|entry| match &entry.item {
            crate::desk::DeskItem::Sound { src, peaks, .. }
                if peaks.is_empty()
                    && !src.starts_with("soundtrack:")
                    && !self.sound_peaks.has(src) =>
            {
                Some(src.clone())
            }
            _ => None,
        });
        if let (Some(src), Some(bridge)) = (desk_song, &self.live_bridge) {
            bridge.request_sound_peaks(src);
            self.sound_peaks_job = true;
            return;
        }
        if self.ask_stage_song() {
            return;
        }
        if !self.state.timeline_open || !self.state.timeline_ready() || !self.video_on_screen() {
            return;
        }
        let (Some(bridge), Some(doc)) = (&self.live_bridge, &self.shown.document) else {
            return;
        };
        let Some(scene) = doc.scenes.get(self.state.active_scene_index) else {
            return;
        };
        let view = self.timeline_glide.view(
            self.state.project.duration_secs,
            self.timeline_zoom,
            crate::motion::now(),
        );
        // No more files than are kept, so a scene with many never asks for the same ones again.
        let wanted = crate::sound_waves::shown_sources(
            scene,
            &self.state.lanes.voice_ids,
            self.state.playhead_secs,
            view,
        )
        .into_iter()
        .take(crate::sound_waves::KEPT_FILES)
        .find(|src| !self.sound_peaks.has(src))
        // A song's beats may be measured after its wave was read: one more look per revision.
        .or_else(|| {
            let music = &self.state.lanes.music_ids;
            scene
                .layers
                .iter()
                .filter(|layer| music.contains(&layer.id))
                .map(|layer| &layer.src)
                .find(|src| self.sound_peaks.lacks_beats(src, self.document_count))
                .cloned()
        });
        if let Some(src) = wanted {
            bridge.request_sound_peaks(src);
            self.sound_peaks_job = true;
        } else if let Some(src) = self.wanted_song_parts(scene) {
            bridge.request_song_parts(src);
            self.sound_peaks_job = true;
        }
    }

    /// Gives each song on the stage's desk its wave from the kept peaks (the bridge sends them
    /// without, so this runs again after each sync; at most `DESK_MAX` songs).
    pub(super) fn refresh_desk_sounds(&mut self) {
        for entry in &mut self.state.desk {
            if let crate::desk::DeskItem::Sound { src, peaks, .. } = &mut entry.item
                && peaks.is_empty()
                && let Some(kept) = self.sound_peaks.peaks(src)
            {
                *peaks = crate::desk::wave_bars(&kept.peaks, crate::desk::WAVE_BARS);
            }
        }
    }

    /// Makes the shown scene's sound clip waves from the kept peaks when the document, the scene
    /// or the peaks changed, or the lanes were built again without them.
    pub(super) fn refresh_sound_waves(&mut self) {
        if !self.state.timeline_open || !self.state.timeline_ready() {
            return;
        }
        let key = (
            self.document_count,
            self.state.active_scene_index,
            self.sound_peaks.answers(),
        );
        if key == self.sound_waves_key && !self.state.lanes.waves.is_empty() {
            return;
        }
        let Some(doc) = self.shown.document.clone() else {
            return;
        };
        let Some(scene) = doc.scenes.get(self.state.active_scene_index) else {
            return;
        };
        self.state.lanes.waves =
            crate::sound_waves::waves_for(scene, &self.state.lanes.voice_ids, &self.sound_peaks);
        self.state.lanes.beats =
            crate::sound_waves::beats_for(scene, &self.state.lanes.music_ids, &self.sound_peaks);
        let music = &self.state.lanes.music_ids;
        let parts = song_rows::waves_for(scene, music, &self.sound_peaks);
        self.state.song.marks = song_rows::marks_for(scene, music);
        self.state.lanes.waves.extend(parts);
        self.sound_waves_key = key;
    }
}
