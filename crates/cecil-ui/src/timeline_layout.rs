//! How the rows of the open timeline share its height: large shots and the song, the bars under
//! them while something is picked, or the agents at work in the place of the bars.

use std::time::Instant;

use super::board::BOARD_DENSITY;
use super::{FOOT_H, RULER_H, TimelineFrame, TimelineLayer, crew, song_rows};
use crate::state::LayerKind;

/// Rows lower than this hold only the shots, as high as there is room; the lanes under them scroll.
const ROWS_LOW: f32 = 70.0;
/// The least room for the shots with the agents under them.
const CREW_ROOM: f32 = 40.0 + 3.0 + crew::CREW_H;
/// Row sizes for one density step, roomiest first:
/// `(film, lane, sound, gap between groups, gap between lanes)`.
pub(super) const DENSITY: [(f32, f32, f32, f32, f32); 5] = [
    (82.0, 22.0, 42.0, 6.0, 5.0),
    (68.0, 22.0, 34.0, 6.0, 4.0),
    (58.0, 20.0, 30.0, 5.0, 4.0),
    (48.0, 20.0, 26.0, 4.0, 3.0),
    (40.0, 20.0, 22.0, 3.0, 2.0),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RowPlan {
    pub film_h: f32,
    pub lane_h: f32,
    pub sound_h: f32,
    pub group_gap: f32,
    pub lane_gap: f32,
}

/// One group of rows: the shots, `n` lanes of words (captions, moves, voice, agents) or `n` lanes
/// of sound.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum RowGroup {
    Film,
    Lanes(usize),
    Sounds(usize),
    /// The agents at work, as characters, and over them what they say.
    Crew(f32),
}

impl RowPlan {
    pub fn group_h(&self, group: RowGroup) -> f32 {
        let stack = |n: usize, h: f32| {
            if n == 0 {
                0.0
            } else {
                n as f32 * h + (n - 1) as f32 * self.lane_gap
            }
        };
        match group {
            RowGroup::Film => self.film_h,
            RowGroup::Lanes(n) => stack(n, self.lane_h),
            RowGroup::Sounds(n) => stack(n, self.sound_h),
            RowGroup::Crew(h) => h,
        }
    }

    pub fn total(&self, groups: &[RowGroup]) -> f32 {
        let gaps = groups.len().saturating_sub(1) as f32 * self.group_gap;
        groups.iter().map(|g| self.group_h(*g)).sum::<f32>() + gaps
    }
}

/// Picks the roomiest row sizes that fit `avail_h`; the tightest step when none fits (rows scroll).
/// Under `ROWS_LOW` the shots take it all.
pub(super) fn plan_rows(
    avail_h: f32,
    groups: &[RowGroup],
    density: [(f32, f32, f32, f32, f32); 5],
) -> RowPlan {
    let steps = density.map(|(film_h, lane_h, sound_h, group_gap, lane_gap)| RowPlan {
        film_h,
        lane_h,
        sound_h,
        group_gap,
        lane_gap,
    });
    let tightest = steps[steps.len() - 1];
    if avail_h < ROWS_LOW {
        return RowPlan {
            film_h: avail_h - tightest.group_gap,
            ..tightest
        };
    }
    steps
        .iter()
        .copied()
        .find(|plan| plan.total(groups) <= avail_h)
        .unwrap_or(tightest)
}

/// Packs `(start, end)` spans into as few lanes as possible, keeping the given order.
/// Returns, per lane, the indexes of the spans it holds.
pub(super) fn pack_lanes(spans: &[(f64, f64)]) -> Vec<Vec<usize>> {
    let mut lanes: Vec<Vec<usize>> = Vec::new();
    for (idx, &(start, end)) in spans.iter().enumerate() {
        let free = lanes.iter().position(|lane| {
            lane.iter().all(|&other| {
                let (o_start, o_end) = spans[other];
                end <= o_start + 1e-6 || start >= o_end - 1e-6
            })
        });
        match free {
            Some(lane_idx) => lanes[lane_idx].push(idx),
            None => lanes.push(vec![idx]),
        }
    }
    lanes
}

/// The timeline's height with room for the shots, the agents under them and the song.
pub(crate) fn crew_room(song: bool) -> f32 {
    let (_, _, sound, gap, _) = DENSITY[4];
    let song = if song { gap + sound } else { 0.0 };
    RULER_H + CREW_ROOM + crew::SAYS_H + song + FOOT_H
}

/// The rows while agents work: the shots, the agents, and the song under them. In a low window
/// the song goes first, then what the agents say.
fn plan_crew(rows_h: f32, music: usize) -> (RowPlan, Vec<RowGroup>) {
    let says = crew::CREW_H + crew::SAYS_H;
    let least = [RowGroup::Film, RowGroup::Crew(crew::CREW_H)];
    [(says, music), (says, 0), (crew::CREW_H, music)]
        .into_iter()
        .map(|(crew_h, music)| {
            let mut groups = vec![RowGroup::Film, RowGroup::Crew(crew_h)];
            groups.extend((music > 0).then_some(RowGroup::Sounds(music)));
            (plan_rows(rows_h, &groups, DENSITY), groups)
        })
        .find(|(plan, groups)| plan.total(groups) <= rows_h)
        .unwrap_or_else(|| (plan_rows(rows_h, &least, DENSITY), least.to_vec()))
}

/// How high the shots and each of the `songs` are while the bars are closed: all the room there is.
fn at_rest(rows_h: f32, songs: usize) -> (f32, f32) {
    if songs == 0 {
        return (rows_h.min(160.0), 0.0);
    }
    let (_, _, _, group_gap, lane_gap) = DENSITY[0];
    let song = (rows_h * 0.3 / songs as f32).clamp(14.0, 56.0);
    let gaps = group_gap + (songs - 1) as f32 * lane_gap;
    let film = rows_h - gaps - song * songs as f32;
    (film.clamp(30.0, 160.0), song)
}

/// What the open timeline shows and how high each row is.
pub(super) struct Layout {
    pub rows_h: f32,
    pub content_h: f32,
    pub plan: RowPlan,
    /// What the rows over the shots take.
    pub agents_h: f32,
    /// How far the agents at work took the place of the bars, 0 to 1.
    pub turn: f32,
    /// How far what stands under the shots is in view.
    pub half: f32,
    pub bars: bool,
    /// How far the bars are in view, once there is room for them.
    pub bars_in: f32,
    /// How far the shots and the song made room for them.
    pub open: f32,
    pub song_h: f32,
    /// How high the row of the agents is.
    pub crew_h: f32,
    pub visual: Vec<Vec<TimelineLayer>>,
    pub music: Vec<Vec<TimelineLayer>>,
    pub sound: Vec<Vec<TimelineLayer>>,
}

pub(super) fn lay_out(frame: TimelineFrame<'_>, now: Instant) -> Layout {
    let TimelineFrame {
        state, glide, edit, ..
    } = frame;
    let on_board = state.board.is_some();
    let lanes = &state.lanes;
    // The open song stands right under the shots, with all the room there is.
    let in_parts = song_rows::shown(state);
    let rows_h = (frame.height - RULER_H - FOOT_H).max(40.0);
    // While agents work they have the room of the bars. A click on a part brings those back.
    let has_room = rows_h >= CREW_ROOM && !on_board && !in_parts && !edit.show_selection_bar;
    // The bars fade out first, then the agents fade in; the shots change their size over both.
    let turn = if has_room { glide.crew_shown(now) } else { 0.0 };
    let crew_works = turn > 0.5;
    let half = (turn * 2.0 - 1.0).abs();
    let open = if in_parts { 1.0 } else { glide.bars_open(now) };
    let bars = !in_parts && !crew_works && open > 0.0;
    let elsewhere = |id: &String| lanes.caption_ids.contains(id) || lanes.shot_ids.contains(id);
    let visual: Vec<&TimelineLayer> = state
        .layers
        .iter()
        .filter(|_| !on_board && !in_parts)
        .filter(|l| l.kind != LayerKind::Audio && !elsewhere(&l.id))
        .collect();
    // Sound splits into the voice lane (drawn from its sentences), music and the other sounds.
    let audio = |music: bool| -> Vec<&TimelineLayer> {
        state
            .layers
            .iter()
            .filter(|l| {
                l.kind == LayerKind::Audio
                    && !lanes.voice_ids.contains(&l.id)
                    && lanes.music_ids.contains(&l.id) == music
                    && (music || !(on_board || in_parts))
            })
            .collect()
    };
    let packed = |layers: Vec<&TimelineLayer>| -> Vec<Vec<TimelineLayer>> {
        let spans: Vec<(f64, f64)> = layers.iter().map(|l| (l.start_secs, l.end_secs)).collect();
        pack_lanes(&spans)
            .into_iter()
            .map(|lane| lane.into_iter().map(|i| layers[i].clone()).collect())
            .collect()
    };
    let (mut visual, mut music, mut sound) =
        (packed(visual), packed(audio(true)), packed(audio(false)));

    // A lane with nothing in it is not shown.
    let all_groups = [
        RowGroup::Lanes(lanes.agents.len()),
        RowGroup::Film,
        RowGroup::Lanes(usize::from(!in_parts && !lanes.captions.is_empty())),
        RowGroup::Lanes(usize::from(!in_parts && !lanes.effects.is_empty())),
        RowGroup::Lanes(visual.len()),
        RowGroup::Lanes(usize::from(!in_parts && !lanes.voice.is_empty())),
        RowGroup::Sounds(if in_parts { 4 } else { music.len() }),
        RowGroup::Sounds(sound.len()),
    ]
    .into_iter()
    .filter(|group| match group {
        RowGroup::Film => !state.storyboard.is_empty(),
        RowGroup::Lanes(n) | RowGroup::Sounds(n) => *n > 0,
        RowGroup::Crew(_) => true,
    });
    let of_bars: Vec<RowGroup> = all_groups.collect();
    let density = match (on_board, in_parts) {
        (true, _) => BOARD_DENSITY,
        (_, true) => song_rows::density(),
        _ => DENSITY,
    };
    let bars_plan = plan_rows(rows_h, &of_bars, density);
    let (crew_plan, of_crew) = plan_crew(rows_h, music.len());
    let (mut plan, groups) = match crew_works {
        true => (crew_plan, &of_crew[..]),
        false => (bars_plan, &of_bars[..]),
    };
    let agents_h = match lanes.agents.len() {
        0 => 0.0,
        n => bars_plan.group_h(RowGroup::Lanes(n)) + bars_plan.group_gap,
    };
    let (rest_film, rest_song) = at_rest(rows_h, music.len());
    let content_h = match crew_works || open > 0.0 {
        true => plan.total(groups).max(rows_h),
        false => rows_h,
    };
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let film_h = mix(rest_film, bars_plan.film_h, open);
    plan.film_h = mix(film_h, crew_plan.film_h, turn);
    let song_h = match crew_works {
        true => plan.sound_h,
        false => mix(rest_song, bars_plan.sound_h, open),
    };
    let crew_h = match of_crew[1] {
        RowGroup::Crew(h) => h,
        _ => 0.0,
    };
    if crew_works || open == 0.0 {
        visual.clear();
        sound.clear();
    }
    if crew_works && of_crew.len() < 3 {
        music.clear();
    }
    Layout {
        rows_h,
        content_h,
        plan,
        agents_h,
        turn,
        half,
        bars,
        open,
        bars_in: (open * 2.0 - 1.0).max(0.0),
        song_h,
        crew_h,
        visual,
        music,
        sound,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_song_stays_under_the_agents_while_there_is_room() {
        let all = crew_room(true) - RULER_H - FOOT_H;
        let (plan, groups) = plan_crew(all, 1);
        assert_eq!(groups.last(), Some(&RowGroup::Sounds(1)));
        assert!(plan.total(&groups) <= all && plan.film_h >= 40.0);
        // Lower: the song goes, then the bubbles.
        let bare = RowGroup::Crew(crew::CREW_H);
        let says = RowGroup::Crew(crew::CREW_H + crew::SAYS_H);
        assert_eq!(plan_crew(all - 10.0, 1).1, [RowGroup::Film, says]);
        assert_eq!(plan_crew(CREW_ROOM, 1).1, [RowGroup::Film, bare]);
    }

    #[test]
    fn closed_bars_give_their_room_to_the_pictures() {
        let (film, song) = at_rest(130.0, 1);
        assert!(film > 80.0 && (film + 6.0 + song - 130.0).abs() < 0.1);
        assert_eq!(at_rest(130.0, 0).0, 130.0);
    }

    #[test]
    fn layers_share_lanes_and_rows_shrink_until_they_fit() {
        // Overlapping layers go to separate lanes; a later layer takes the first lane that is free.
        let lanes = pack_lanes(&[(0.0, 4.5), (2.0, 8.5), (4.0, 14.5), (9.0, 18.0)]);
        assert_eq!(lanes, vec![vec![0, 3], vec![1], vec![2]]);
        // Rows shrink a density step at a time until they fit.
        use RowGroup::{Film, Lanes, Sounds};
        let usual = [Film, Lanes(1), Lanes(1), Sounds(1)];
        assert_eq!(plan_rows(187.0, &usual, DENSITY).film_h, 82.0);
        // The tightest step still shows a film row, four layer lanes and the sound row.
        let tight = plan_rows(187.0, &[Film, Lanes(4), Sounds(1)], DENSITY);
        assert!(tight.total(&[Film, Lanes(4), Sounds(1)]) <= 187.0);
    }
}
