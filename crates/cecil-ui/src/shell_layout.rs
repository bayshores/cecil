//! Where the stage, timeline and side panel go in wide, medium and narrow windows, and the
//! edges between them that can be dragged.

use gpui::{AnyElement, Context, Window, div, prelude::*, px};

use super::pages::PANEL_SETTLE_PX;
use super::side::PanelRoom;
use super::{ActiveResize, CecilWorkspaceView, PanelResizeDrag, PanelResizeKind};
use crate::motion::lerp;
use crate::shoot_strips::UNDER_H;
use crate::stage::{
    FILM_SIDE, StageOptions, TRANSPORT_BELOW_H, render_stage_with_options, transport_row,
};
use crate::theme::{Breakpoint, CecilTheme, Geometry};
use crate::topbar::PanelIs;

/// The least height of the side panel beside the film: its head, a message and the message box.
const PANEL_BESIDE_FILM_MIN_H: f32 = 340.0;
/// The panel ends with the film, over a timeline as wide as the window, only where a question
/// with all its answers fits beside the film; in a lower window it takes the full height.
const PANEL_ENDS_WITH_FILM_H: f32 = 520.0;
/// How near the timeline's height has to be to the one that fits the picture to snap to it.
const TIMELINE_SNAP: f32 = 16.0;

/// How far the side panel stands in from the right: its right edge is then `FILM_SIDE` from the
/// window's, as far as the film is from the left.
const PANEL_IN: f32 = FILM_SIDE - Geometry::PANEL_PAD;

impl CecilWorkspaceView {
    pub(super) fn apply_panel_resize(
        &mut self,
        kind: PanelResizeKind,
        next: f32,
        viewport_w: f32,
        viewport_h: f32,
    ) {
        let body_h = viewport_h;
        match kind {
            PanelResizeKind::DrawerWidth => {
                let clamped = match Geometry::breakpoint_for_width(viewport_w) {
                    Breakpoint::Wide => {
                        Geometry::clamp_drawer_width_wide(Some(next), viewport_w, 0.0)
                    }
                    Breakpoint::Medium => {
                        Geometry::clamp_drawer_width_medium(Some(next), viewport_w, 0.0)
                    }
                    Breakpoint::Narrow => {
                        next.clamp(Geometry::DRAWER_MIN_W_MED, Geometry::DRAWER_MAX_W)
                    }
                };
                self.state.panel_sizes.drawer_width = Some(clamped);
            }
            PanelResizeKind::TimelineHeight => {
                let min_stage = match Geometry::breakpoint_for_width(viewport_w) {
                    Breakpoint::Wide => Geometry::STAGE_MIN_H_WIDE,
                    Breakpoint::Medium => Geometry::STAGE_MIN_H_MED,
                    Breakpoint::Narrow => 160.0,
                };
                let clamped = Geometry::clamp_timeline_height(
                    Some(next),
                    body_h,
                    body_h,
                    0.0,
                    min_stage,
                    next,
                );
                self.state.panel_sizes.timeline_height = Some(clamped);
            }
            PanelResizeKind::StackedDrawerHeight => {
                // The layout keeps the message box and the picture their room (`shell_narrow.rs`).
                self.state.panel_sizes.stacked_drawer_height = Some(next.clamp(0.0, body_h));
            }
        }
    }

    pub(super) fn render_panel_splitter(
        &self,
        id: &'static str,
        kind: PanelResizeKind,
        start_size: f32,
        vertical: bool,
        theme: &CecilTheme,
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let active = self.active_resize.is_some_and(|r| r.kind == kind);
        let cursor = if vertical {
            gpui::CursorStyle::ResizeLeftRight
        } else {
            gpui::CursorStyle::ResizeUpDown
        };
        let line = if vertical {
            div().w(px(2.0)).h_full()
        } else {
            div().h(px(2.0)).w_full()
        }
        .bg(if active {
            theme.accent.opacity(0.8)
        } else {
            theme.fg1.opacity(0.35)
        })
        .opacity(if active { 1.0 } else { 0.0 })
        .group_hover(id, |s| s.opacity(1.0));

        div()
            .id(id)
            .group(id)
            .flex()
            .items_center()
            .justify_center()
            .cursor(cursor)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |view, event: &gpui::MouseDownEvent, _window, cx| {
                    if event.click_count == 2 {
                        view.reset_panel_size(kind, cx);
                    } else {
                        let start_pointer = if vertical {
                            f32::from(event.position.x)
                        } else {
                            f32::from(event.position.y)
                        };
                        view.active_resize = Some(ActiveResize {
                            kind,
                            start_pointer,
                            start_size,
                        });
                    }
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_drag(
                PanelResizeDrag {
                    kind,
                    start_pointer: 0.0,
                    start_size: 0.0,
                },
                |_, _, _, cx| cx.new(|_| gpui::Empty),
            )
            .child(line)
    }

    /// What every layout hands the stage. The first two flags are off here: each layout sets
    /// its own and takes the rest with `..self.stage_options(..)`.
    pub(super) fn stage_options(&self, window_w: f32, redo_popover_t: f32) -> StageOptions {
        StageOptions {
            window_w,
            compact_under_stage: false,
            grow: self.stage_max_anim.value_at(crate::motion::now()),
            saved: self.film.saved.value_at(crate::motion::now()),
            row_gone: self.row_gone(),
            row_apart: false,
            film_alone: false,
            desk_top: 0.0,
            show_voice_caption: false,
            show_safe_area: self.show_safe_area,
            show_grid: self.show_grid,
            show_bounds: self.show_bounds,
            pin_armed: self.comment_on_frame || crate::spot_message::can_pick(&self.state),
            redo_popover_t,
            frame_size: self.stage_frame_size.clone(),
            frame_place: self.stage_frame_place.clone(),
            picture_away: self.stage_picture_away(),
            leaving: self.leaving_picture(),
            away: self.away.pairs().to_vec(),
            beside: self.drawing_beside(),
            word: self.stage_word,
            on_event: Some(self.stage_event_handler()),
        }
    }

    /// Windows from `BREAKPOINT_MEDIUM` up: the video stands under the window buttons, the side
    /// panel beside it, and the transport row and the timeline under both, as wide as the window.
    /// Where that would leave the panel less than `PANEL_ENDS_WITH_FILM_H`, it takes the full
    /// height on the right and the row and the timeline stay under the video.
    pub(super) fn render_wide_stage(
        &mut self,
        theme: &CecilTheme,
        viewport_w: f32,
        viewport_h: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let reduce_motion = self.state.settings.reduce_motion;
        self.stage_origin = (0.0, 0.0);
        let wide = viewport_w >= Geometry::BREAKPOINT_WIDE;
        let across = wide
            && viewport_h - Geometry::EDITOR_TIMELINE_MIN_H - TRANSPORT_BELOW_H
                >= PANEL_ENDS_WITH_FILM_H;
        let sizes = &self.state.panel_sizes;
        let (full_drawer_w, min_stage_h) = if wide {
            (
                Geometry::clamp_drawer_width_wide(
                    Some(sizes.drawer_width.unwrap_or_else(|| {
                        Geometry::drawer_width_beside_film(viewport_w, viewport_h)
                    })),
                    viewport_w,
                    0.0,
                ),
                if across {
                    PANEL_BESIDE_FILM_MIN_H + TRANSPORT_BELOW_H
                } else {
                    Geometry::STAGE_MIN_H_WIDE
                },
            )
        } else {
            (
                Geometry::clamp_drawer_width_medium(sizes.drawer_width, viewport_w, 0.0),
                Geometry::STAGE_MIN_H_MED,
            )
        };
        let left_w = viewport_w - full_drawer_w;
        let mut fits_film = Geometry::editor_timeline_height(viewport_h, left_w);
        if across {
            // The panel keeps its room when it is so wide that the picture gets small.
            fits_film = fits_film.min(viewport_h - min_stage_h);
        }
        // A height close to the one that lets the picture fill its column snaps to it.
        let asked = (sizes.timeline_height).filter(|h| (h - fits_film).abs() > TIMELINE_SNAP);
        let open_timeline_h = Geometry::clamp_timeline_height(
            asked,
            viewport_h,
            viewport_h,
            0.0,
            min_stage_h,
            fits_film,
        );
        let open_timeline_h = self.song_height(open_timeline_h, viewport_h - min_stage_h);
        // The side chat stands between the film and the main chat, and is `aside` (0 to 1) of the
        // way in.
        let aside = self.side_chat_shown(wide, window);
        let beside = self.side_chat_room(
            (viewport_w, viewport_h),
            (full_drawer_w, open_timeline_h, across),
        );
        let full_drawer_w = lerp(full_drawer_w, beside.main_w, aside);
        let open_timeline_h = lerp(open_timeline_h, beside.timeline_h, aside);
        // How far the timeline has left the room under the chats, and how far they have grown
        // into it: the one is done before the other starts, so nothing crosses.
        let apart = if beside.across { 0.0 } else { aside };
        let (left, grown) = ((apart / 0.4).min(1.0), ((apart - 0.4) / 0.6).max(0.0));
        let max_timeline_h = Geometry::max_timeline_height(viewport_h, 0.0, min_stage_h);
        let timeline_h = self.timeline_height(open_timeline_h, max_timeline_h, window);
        let timeline_h = self.shoot_height(timeline_h, UNDER_H - TRANSPORT_BELOW_H);

        let show_drawer = self.state.drawer_open;

        // A film that plays grows over the timeline and the panel; `keep` is what is left of them.
        let keep = 1.0
            - self
                .stage_max_anim
                .sample(window, reduce_motion)
                .clamp(0.0, 1.0);
        let row_shown = self.timeline_shown(window, reduce_motion);
        let timeline_h = timeline_h * row_shown;
        // What is in the panel stays where it is while the film grows over it.
        let panel_h = if across {
            // The room under the message box lies below the film, so both end on one line. An empty
            // video has no row under it: the panel reaches the window's edge.
            let below = TRANSPORT_BELOW_H - Geometry::PANEL_PAD;
            let ends_with_film = (viewport_h - timeline_h - below * row_shown).max(200.0);
            lerp(ends_with_film, viewport_h, grown)
        } else {
            viewport_h
        };
        let timeline_h = timeline_h * keep;
        let stage_h = (viewport_h - timeline_h).max(200.0);

        let drawer_w = self.side_width(full_drawer_w, window) * keep;
        let side_w = Geometry::SIDE_CHAT_W * aside * keep;
        let left_col_w = (viewport_w - drawer_w - side_w).max(320.0);
        // The width of what is under the film.
        let under_w = if across {
            lerp(viewport_w, left_col_w, left)
        } else {
            left_col_w
        };
        self.toast_stage_box = Some((
            0.0,
            viewport_w - left_col_w,
            // Above the bar of a grown film.
            timeline_h + TRANSPORT_BELOW_H + 14.0 + 40.0 * (1.0 - keep),
        ));

        self.redo_popover_anim.animate_popover(
            self.state.redo_popover_open,
            crate::motion::now(),
            reduce_motion,
        );
        let redo_popover_t = self.redo_popover_anim.sample(window, reduce_motion);
        // Edits and Export stay in the panel while it glides and come up at its place as
        // the last of it goes, so they never jump from one place to the other.
        const PANEL_GONE_W: f32 = 36.0;
        let side = ((drawer_w - PANEL_GONE_W)
            / (full_drawer_w * keep.max(0.01) - PANEL_GONE_W).max(1.0))
        .clamp(0.0, 1.0);
        let head_shown = (1.0 - side / 0.35).clamp(0.0, 1.0);
        let head_floats = !show_drawer;
        // The panel and the timeline are gone halfway, so they never stand over the grown film.
        let shown = (keep * 2.0 - 1.0).clamp(0.0, 1.0);
        let row_gone = self.timeline_gone();
        let row_options = self.stage_options(viewport_w, redo_popover_t);
        let transport = self
            .state
            .stage_shows_video()
            .then(|| transport_row(&self.state, theme, under_w, &row_options))
            .flatten()
            .filter(|_| self.shoot_shown() < 0.5);
        let stage_el = render_stage_with_options(
            &self.state,
            theme,
            &self.fonts,
            left_col_w,
            stage_h,
            self.stage_picture(),
            StageOptions {
                compact_under_stage: !wide,
                row_apart: true,
                show_voice_caption: head_floats
                    && keep > 0.5
                    // Only once the panel's own words are gone.
                    && drawer_w <= 1.0
                    && self.agent_acts(),
                ..self.stage_options(viewport_w, redo_popover_t)
            },
        );
        let left_column = div()
            .relative()
            .w(px(left_col_w))
            .h(px(stage_h))
            .flex_shrink_0()
            // The growing film reaches past this column, under the panel that fades away.
            .when(keep >= 1.0, |el| el.overflow_hidden())
            .children(self.choice_mat((left_col_w, stage_h)))
            .child(self.stage_or_page(theme, (left_col_w, stage_h), stage_el));

        let mut row = div()
            .relative()
            .w_full()
            .h(px(viewport_h))
            .flex()
            .flex_row()
            .items_start()
            .overflow_hidden()
            .child(left_column);

        if timeline_h >= 1.0 && row_gone <= 0.996 {
            // Its width stays what it is beside the panel, so nothing in it moves as it fades.
            let chats_w = self.side_width(full_drawer_w, window) + Geometry::SIDE_CHAT_W * aside;
            let beside_chats = (viewport_w - chats_w).max(320.0);
            let timeline_w = if across {
                lerp(viewport_w, beside_chats, left)
            } else {
                beside_chats
            };
            let timeline_el =
                self.render_timeline_interactive(theme, timeline_w, open_timeline_h, window, cx);
            let settle = self.panel_settle(1);
            row = row.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(stage_h + settle * PANEL_SETTLE_PX))
                    .w(px(under_w))
                    .h(px(timeline_h))
                    .overflow_hidden()
                    .when(settle > 0.0 || row_gone > 0.0, |el| {
                        el.opacity((1.0 - settle) * (1.0 - row_gone))
                    })
                    .child(timeline_el),
            );
            if self.timeline_resizes() && keep >= 0.99 {
                let splitter = self
                    .render_panel_splitter(
                        "wide-timeline-splitter",
                        PanelResizeKind::TimelineHeight,
                        open_timeline_h,
                        false,
                        theme,
                        cx,
                    )
                    .absolute()
                    .left_0()
                    .w(px(under_w))
                    // Over the edge, so the ruler under it takes every press on it.
                    .top(px(stage_h - Geometry::SPLITTER_HIT_PX))
                    .h(px(Geometry::SPLITTER_HIT_PX));
                row = row.child(splitter);
            }
        }

        if side_w > 1.0 {
            let size = (Geometry::SIDE_CHAT_W, panel_h);
            row = row.child(self.side_chat_beside(theme, size, aside * keep, cx));
        }
        if drawer_w > 1.0 {
            let drawer_reveal = self.drawer_reveal.sample(window, reduce_motion);
            let drawer = self.render_gliding_drawer(
                theme,
                (drawer_w, full_drawer_w),
                PanelRoom {
                    height: panel_h,
                    head: true,
                    message_h: None,
                    controls: true,
                    question: true,
                },
                drawer_reveal,
                (viewport_w, viewport_h),
                cx,
            );
            // While an opened video grows in, the side panel slides in from the right edge
            // just after the timeline.
            let settle = self.panel_settle(2);
            row = row.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .relative()
                    .left(px(settle * PANEL_SETTLE_PX * 1.4 - PANEL_IN))
                    .when(settle > 0.0 || shown < 1.0, |el| {
                        el.opacity((1.0 - settle) * shown)
                    })
                    .child(drawer),
            );
            // Beside a side chat it has its width from there.
            if show_drawer && keep >= 0.99 && aside <= 0.0 {
                let splitter = self
                    .render_panel_splitter(
                        "wide-drawer-splitter",
                        PanelResizeKind::DrawerWidth,
                        full_drawer_w,
                        true,
                        theme,
                        cx,
                    )
                    .absolute()
                    .left(px(left_col_w - Geometry::SPLITTER_HIT_PX * 0.5))
                    .top_0()
                    .w(px(Geometry::SPLITTER_HIT_PX))
                    .h(px(panel_h));
                row = row.child(splitter);
            }
        }
        // Over the panel, so the reasons to redo a shot may open in front of it.
        let under_film = (under_w, open_timeline_h + TRANSPORT_BELOW_H);
        row = row
            .children(transport.map(|transport| {
                div()
                    .absolute()
                    .left_0()
                    .top(px(stage_h - TRANSPORT_BELOW_H))
                    .w(px(under_w))
                    .h(px(TRANSPORT_BELOW_H))
                    .child(transport)
            }))
            .child(self.film_saving(theme, under_film))
            .child(self.film_choices(theme, under_film, !self.state.drawer_open))
            .child(self.drawings_row(theme, (under_w, open_timeline_h)))
            .children(self.film_shoot(theme, under_film));
        let head_shown = head_shown * shown;
        if head_shown > 0.01 {
            let mut build = || self.floating_head(theme, drawer_w, left_col_w, PanelIs::Shut, cx);
            // The panel's own row still counts until the last of it is gone.
            let head = if drawer_w > 1.0 {
                crate::ui_rules::without_claims(&mut build)
            } else {
                build()
            };
            row = row.child(head.when(head_shown < 1.0, |el| el.opacity(head_shown)));
        }
        row.children(self.title_pill(theme, (viewport_w, left_col_w), shown, cx))
            .children(self.film_overlay(theme, (viewport_w, viewport_h), window, cx))
            .into_any_element()
    }

    /// The agent works or is paused: worth a word on the video while the panel is shut.
    fn agent_acts(&self) -> bool {
        self.state.voice.working || self.state.held
    }

    /// Edits, Export and what needs the person, at the window's top right: for when the side
    /// panel, their usual place, is shut, folded or under the stage. `right` is what the
    /// panel's rail takes there.
    pub(super) fn floating_head(
        &self,
        theme: &CecilTheme,
        right: f32,
        room_w: f32,
        panel: PanelIs,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let (left, _, pill_w, _) = crate::cinema::TRAFFIC_PILL;
        let taken = left + pill_w + crate::topbar::title_w(room_w + right);
        let max_w = (room_w - taken - 2.0 * Geometry::PANEL_PAD).max(200.0);
        div()
            .absolute()
            .top(px(Geometry::PANEL_PAD))
            .right(px(right + FILM_SIDE))
            .max_w(px(max_w))
            .child(self.panel_head(&theme.over_picture(), panel, cx))
    }
}
