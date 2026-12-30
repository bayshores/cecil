//! What stands under the shots of the open timeline: the song, and the bars of everything else
//! while something is picked.

use std::time::Instant;

use gpui::{AnyElement, App, MouseButton, SharedString, Window, prelude::*};

use super::layout::RowPlan;
use super::sound::{beat_marks, wave_marks};
use super::{
    Rows, Shades, TimelineEvent, TimelineFrame, TimelineHitBox, Track, block_marks,
    clip_drag_handles, outline, over, plain, preview_layer_span,
};
use crate::lanes::LaneBlock;
use crate::reach::Reach;
use crate::state::TimelineLayer;
use crate::timeline_paint::{Mark, Place, Sheet};

pub(super) struct Bars<'a, F> {
    pub frame: TimelineFrame<'a>,
    pub track: Track,
    pub plan: RowPlan,
    pub playhead_x: f32,
    pub now: Instant,
    pub shades: Shades,
    pub on_event: F,
}

impl<F> Bars<'_, F>
where
    F: Fn(TimelineEvent, &mut Window, &mut App) + Clone + 'static,
{
    /// A line along the foot of a bar.
    fn foot(&self, rows: &mut Rows, place: Place) {
        let line = Place::new(
            place.x + 5.0,
            place.y + place.h - 2.0,
            (place.w - 10.0).max(2.0),
            2.0,
        );
        rows.sheet.add(
            1.0,
            Mark::Box {
                place: line,
                radius: 1.0,
                fill: self.frame.theme.accent,
                line: None,
            },
        );
    }

    /// A lane of words; a press goes to their moment. Gives where the next row starts.
    pub fn words(
        &self,
        rows: &mut Rows,
        y: f32,
        id: &str,
        blocks: &[LaneBlock],
        who: Option<&str>,
    ) -> f32 {
        let at = self.frame.state.playhead_secs;
        for (index, block) in blocks.iter().enumerate() {
            let Some((left, w)) = self.track.span(block.start, block.end) else {
                continue;
            };
            let place = Place::new(left, y, (w - 3.0).max(3.0), self.plan.lane_h);
            let here = who.is_some() || (at >= block.start && at < block.end);
            let words = who.unwrap_or(&block.text).to_string();
            let here = if here { 1.0 } else { 0.0 };
            block_marks(&mut rows.sheet, place, &words, here, self.shades);
            if who.is_some() {
                self.foot(rows, place);
            }
            let (to, on_block) = (block.start, self.on_event.clone());
            let on_key = self.on_event.clone();
            rows.hits.push(
                over(place)
                    .id(SharedString::from(format!("{id}-{index}")))
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(words)
                    .also_by_key(move |window, cx| {
                        on_key(TimelineEvent::SeekTo(to), window, cx);
                    })
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        on_block(TimelineEvent::SeekTo(to), window, cx);
                        cx.stop_propagation();
                    })
                    .into_any_element(),
            );
        }
        y + self.plan.lane_h
    }

    /// What the pointer meets on a clip, and the line that says an agent changed it.
    fn hits(&self, rows: &mut Rows, layer: &TimelineLayer, span: (f64, f64), place: Place) {
        rows.boxes
            .push(TimelineHitBox::of(Some(layer.id.clone()), None, place));
        let handles: AnyElement = clip_drag_handles(
            layer,
            span,
            place,
            self.track,
            self.frame.edit.show_selection_bar,
            self.on_event.clone(),
        )
        .into_any_element();
        rows.hits.push(handles);
        if layer.changed && self.frame.state.board.is_none() {
            self.foot(rows, place);
        }
    }

    /// The pictures and words of the film, a bar each.
    pub fn clips(&self, rows: &mut Rows, mut y: f32, lanes: &[Vec<TimelineLayer>]) -> f32 {
        let at = self.frame.state.playhead_secs;
        for lane in lanes {
            for layer in lane {
                let (from, to) = preview_layer_span(layer, self.frame.edit.preview);
                let Some((left, w)) = self.track.span(from, to) else {
                    continue;
                };
                let place = Place::new(left, y, (w - 3.0).max(3.0), self.plan.lane_h);
                let picked = self.frame.glide.picked(&layer.id, self.now);
                let here = if at >= from && at < to { 1.0 } else { picked };
                let mut own = Sheet::default();
                block_marks(&mut own, place, &layer.name, here, self.shades);
                own.add(1.0, outline(place, 6.0, picked, self.shades.ink));
                rows.sheet.join(own, shown(layer));
                self.hits(rows, layer, (from, to), place);
            }
            y += self.plan.lane_h + self.plan.lane_gap;
        }
        self.after(y, lanes)
    }

    /// The song, or the other sounds, `height` high.
    pub fn sounds(
        &self,
        rows: &mut Rows,
        mut y: f32,
        lanes: &[Vec<TimelineLayer>],
        (height, is_song): (f32, bool),
    ) -> f32 {
        let state = self.frame.state;
        for lane in lanes {
            for layer in lane {
                let (from, to) = preview_layer_span(layer, self.frame.edit.preview);
                let Some((left, w)) = self.track.span(from, to) else {
                    continue;
                };
                let place = Place::new(left, y, (w - 2.0).max(3.0), height);
                let picked = self.frame.glide.picked(&layer.id, self.now);
                let mut own = Sheet::default();
                let wave = (state.lanes.waves.get(&layer.id)).filter(|wave| !wave.is_empty());
                match wave {
                    // Loud stretches of a song stand on the light; a short sound gets its box.
                    Some(wave) => {
                        if !is_song {
                            own.add(0.6, plain(place, 6.0, self.shades.rest));
                        }
                        let (track, ink) = (self.track, self.shades.ink);
                        wave_marks(&mut own, wave, place, track, self.playhead_x, ink, |_| {
                            false
                        });
                    }
                    // Its loudness is not measured yet: its name, no drawing of a sound.
                    None => block_marks(&mut own, place, &layer.name, 0.0, self.shades),
                }
                own.add(1.0, outline(place, 6.0, picked, self.shades.ink));
                rows.sheet.join(own, shown(layer));
                self.hits(rows, layer, (from, to), place);
            }
            if is_song && state.board.is_none() {
                beat_marks(&mut rows.sheet, state, self.track, y, self.frame.theme);
            }
            y += height + self.plan.lane_gap;
        }
        self.after(y, lanes)
    }

    /// Where the next group starts.
    fn after(&self, y: f32, lanes: &[Vec<TimelineLayer>]) -> f32 {
        match lanes.is_empty() {
            true => y,
            false => y + self.plan.group_gap - self.plan.lane_gap,
        }
    }
}

fn shown(layer: &TimelineLayer) -> f32 {
    if layer.muted { 0.42 } else { 1.0 }
}
