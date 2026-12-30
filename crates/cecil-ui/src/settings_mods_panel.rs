//! The Mods panel: every mod in a list with a small picture, and beside it the one that is picked,
//! large: what it made, what it does, something to ask for, and its one button.

use std::rc::Rc;

use cecil_agent::mods::{Mod, ModState};
use gpui::{
    AnyElement, App, Div, FontWeight, IntoElement, RenderOnce, Role, SharedString, Window, div,
    prelude::*, px,
};

use crate::cinema::{ButtonSize, SlabTone, slab};
use crate::components::control_wash;
use crate::mod_pictures;
use crate::motion::{key_fade, tween, tween_on};
use crate::reach::{Reach, says};
use crate::settings::{PANEL_RADIUS, SettingsEvent};
use crate::settings_mods::{installed_words, part};
use crate::settings_panels::{button, word};
use crate::settings_tiles::inks;
use crate::state::AppState;
use crate::theme::{BundledFonts, CecilTheme};

/// Widest the panel gets.
pub(crate) const PANEL_W: f32 = 1120.0;
/// The height it takes where the window has it.
pub(crate) const PANEL_H: f32 = 680.0;
/// Under this width the list shows its pictures without their names.
const NARROW: f32 = 860.0;
/// The panel's title stands above the list.
const LIST_TOP: f32 = 122.0;
/// A small picture in the list.
const SMALL: (f32, f32) = (91.0, 52.0);
/// Room the words under the large picture need.
const WORDS_H: f32 = 278.0;

type Act = Rc<dyn Fn(SettingsEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
struct Mods {
    mods: Vec<Mod>,
    size: (f32, f32),
    theme: CecilTheme,
    fonts: BundledFonts,
    act: Act,
}

/// The panel's inside, `size` large, up to its edges.
pub(crate) fn mods_panel<F>(
    state: &AppState,
    size: (f32, f32),
    theme: &CecilTheme,
    fonts: &BundledFonts,
    on_event: &F,
) -> Div
where
    F: Fn(SettingsEvent, &mut Window, &mut App) + Clone + 'static,
{
    div().w(px(size.0)).h(px(size.1)).child(Mods {
        mods: state.mods.clone(),
        size,
        theme: *theme,
        fonts: fonts.clone(),
        act: Rc::new(on_event.clone()),
    })
}

/// How far a mod is, in the list.
fn state_words(one: &Mod) -> String {
    match one.state {
        ModState::Installed => "Installed".to_string(),
        ModState::Installing(percent) => format!("{percent}%"),
        ModState::Out | ModState::Failed(_) => format!("{} MB", one.mb),
    }
}

impl RenderOnce for Mods {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (w, h) = self.size;
        let picked = window.use_keyed_state("mods-picked", cx, |_, _| None::<&'static str>);
        let shown = picked
            .read(cx)
            .and_then(|key| self.mods.iter().find(|one| one.key == key));
        let Some(shown) = shown.or(self.mods.first()) else {
            return div().pt(px(LIST_TOP)).px(px(32.0)).child(word("Checking"));
        };
        let narrow = w < NARROW;
        let list_w = if narrow { 143.0 } else { 316.0 };
        let here: u64 = (self.mods.iter())
            .filter(|one| one.state == ModState::Installed)
            .map(|one| one.mb)
            .sum();
        let count = match here {
            0 => installed_words(&self.mods),
            mb => format!("{}, {mb} MB", installed_words(&self.mods)),
        };
        // Every mod stands in the list without scrolling, down to a small window.
        let list_top = if narrow { 84.0 } else { LIST_TOP };
        let row_h = ((h - list_top - 16.0) / self.mods.len() as f32 - 5.0)
            .clamp(if narrow { 36.0 } else { 56.0 }, 72.0);
        let list = self.mods.iter().map(|one| {
            let (picked, key) = (picked.clone(), one.key);
            row(one, one.key == shown.key, row_h, narrow, &self.theme).on_click(move |_, _, cx| {
                picked.update(cx, |picked, cx| {
                    *picked = Some(key);
                    cx.notify();
                });
            })
        });
        let list = div()
            .w(px(list_w))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(list_top))
                    .flex_shrink_0()
                    .pt(px(82.0))
                    .pl(px(32.0))
                    .text_size(px(17.0))
                    .font_weight(FontWeight::MEDIUM)
                    .when(!narrow, |el| el.child(says(count))),
            )
            .child(
                div()
                    .id("mods-list")
                    .role(Role::TabList)
                    .aria_label("Mods")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .px(px(16.0))
                    .pb(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .children(list),
            );
        div()
            .size_full()
            .flex()
            .child(list)
            .child(self.detail(shown, (w - list_w, h)))
    }
}

/// One mod in the list. A click shows it large.
fn row(one: &Mod, is_shown: bool, h: f32, narrow: bool, theme: &CecilTheme) -> gpui::Stateful<Div> {
    const RADIUS: f32 = 16.0;
    let state = state_words(one);
    let fill = theme.boxes.soft;
    let small_h = (h - 6.0).min(SMALL.1);
    let words = div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(
            div()
                .text_size(px(18.0))
                .line_height(px(23.0))
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .child(one.title),
        )
        .child(
            div()
                .text_size(px(16.0))
                .line_height(px(21.0))
                .font_weight(FontWeight::MEDIUM)
                .child(state.clone()),
        );
    div()
        .id(SharedString::from(format!("mod-row-{}", one.key)))
        .debug_selector(|| format!("mod-row-{}", one.key))
        .control(Role::Tab, format!("{}, {state}", one.title), theme)
        .aria_selected(is_shown)
        .relative()
        .w_full()
        .h(px(h))
        .flex_shrink_0()
        .rounded(px(RADIUS))
        .px(px(10.0))
        .flex()
        .items_center()
        .gap(px(14.0))
        .child(tween_on("picked", is_shown, move |t| {
            div()
                .absolute()
                .inset_0()
                .rounded(px(RADIUS))
                .bg(fill.opacity(t))
        }))
        .child(control_wash(RADIUS, false, theme))
        .child(mod_pictures::small(one.key, (SMALL.0, small_h)))
        .when(!narrow, |el| el.child(words))
}

impl Mods {
    /// The picked mod, large.
    fn detail(&self, one: &Mod, (w, h): (f32, f32)) -> Div {
        let picture_h = (w / 2.0).min(h - WORDS_H).max(150.0);
        let pad = if w < 640.0 { 24.0 } else { 36.0 };
        let how_far = part(one);
        let coming = matches!(one.state, ModState::Installing(_));
        let silver = inks(&self.theme);
        let picture = key_fade("mods-picture", one.key, move |before, key, t| {
            let large = |key| mod_pictures::large(key, (w, picture_h), PANEL_RADIUS);
            div()
                .absolute()
                .inset_0()
                .children(before.filter(|_| t < 1.0).map(large))
                .child(large(key).opacity(t))
        });
        // How much of it is here runs along the foot of its picture.
        let progress = tween(
            SharedString::from(format!("mods-progress-{}", one.key)),
            how_far,
            move |t| {
                let track = div().absolute().left_0().right_0().bottom_0().h(px(6.0));
                track.when(coming, |el| {
                    el.bg(crate::theme::hexa(0x070a0ed9))
                        .child(div().h_full().w(gpui::relative(t)).bg(silver.pale))
                })
            },
        );
        let picture = div()
            .id("mods-made")
            .role(Role::Image)
            .aria_label(mod_pictures::spoken(one.key))
            .relative()
            .w_full()
            .h(px(picture_h))
            .flex_shrink_0()
            .child(picture)
            .child(progress);
        let words = self.words(one, w - 2.0 * pad);
        div()
            .w(px(w))
            .h_full()
            .flex()
            .flex_col()
            .child(picture)
            .child(
                div()
                    .id("mods-words")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .px(px(pad))
                    .pt(px(22.0))
                    .pb(px(24.0))
                    .child(key_fade("mods-words", one.key, move |_, _, t| {
                        words.opacity(t)
                    })),
            )
    }

    /// What the picked mod does, its button, something to ask for, and what is missing without it.
    fn words(&self, one: &Mod, w: f32) -> Div {
        let name = div()
            .font_family(self.fonts.display.clone())
            .text_size(px(36.0))
            .line_height(px(46.0))
            .font_weight(FontWeight::SEMIBOLD)
            .child(says(one.title));
        let does = match &one.state {
            ModState::Failed(why) => why.clone(),
            _ => one.does.to_string(),
        };
        let title = |text: &'static str| {
            div()
                .text_size(px(18.0))
                .font_weight(FontWeight::SEMIBOLD)
                .child(says(text))
        };
        let ask = slab(SlabTone::Shade, &self.theme)
            .rounded(px(18.0))
            .min_h(px(64.0))
            .px(px(20.0))
            .py(px(12.0))
            .flex()
            .items_center()
            .text_size(px(18.0))
            .line_height(px(23.0))
            .font_weight(FontWeight::MEDIUM)
            .child(div().min_w_0().child(says(one.ask)));
        let without = div()
            .text_size(px(18.0))
            .line_height(px(24.0))
            .font_weight(FontWeight::MEDIUM)
            .child(says(one.without));
        let part = || div().flex().flex_col().gap(px(10.0));
        let beside = w >= 560.0;
        div()
            .w_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_x(px(20.0))
                    .child(name)
                    .child(self.act(one)),
            )
            .child(
                div()
                    .pt(px(4.0))
                    .text_size(px(20.0))
                    .line_height(px(26.0))
                    .font_weight(FontWeight::MEDIUM)
                    .child(says(does)),
            )
            .child(
                div()
                    .pt(px(28.0))
                    .flex()
                    .gap(px(if beside { 32.0 } else { 22.0 }))
                    .when(!beside, |el| el.flex_col())
                    .child(
                        part()
                            .when(beside, |el| el.w(gpui::relative(0.52)).flex_shrink_0())
                            .child(title("Ask your agent"))
                            .child(ask),
                    )
                    .child(
                        part()
                            .when(beside, |el| el.flex_1().min_w_0())
                            .child(title("Without this mod"))
                            .child(without),
                    ),
            )
    }

    /// Its size, and what can be done with it now.
    fn act(&self, one: &Mod) -> AnyElement {
        let size = match (&one.state, one.needs) {
            (ModState::Installing(percent), _) => format!("{percent}% of {} MB", one.mb),
            (ModState::Out | ModState::Failed(_), Some(needs)) => {
                format!("{} MB, needs {needs}", one.mb)
            }
            _ => format!("{} MB", one.mb),
        };
        let install = SettingsEvent::InstallMod(one.key);
        let (label, event) = match one.state {
            ModState::Installing(_) => (None, install),
            ModState::Out => (Some("Install"), install),
            ModState::Failed(_) => (Some("Try again"), install),
            ModState::Installed => (Some("Remove"), SettingsEvent::RemoveMod(one.key)),
        };
        let lit = if matches!(one.state, ModState::Installed) {
            0.0
        } else {
            0.6
        };
        let send = {
            let act = self.act.clone();
            move |event: SettingsEvent, window: &mut Window, cx: &mut App| act(event, window, cx)
        };
        let button = label.map(|label| {
            let button = button(format!("mod-{}", one.key), label, event, &self.theme, &send)
                .size(ButtonSize::Large)
                .width(124.0)
                .lit(lit)
                .spoken(format!("{label} {}", one.title));
            div()
                .debug_selector(|| format!("mod-{}", one.key))
                .child(button)
        });
        // The row keeps its height while there is nothing to press.
        div()
            .h(px(46.0))
            .flex()
            .items_center()
            .gap(px(18.0))
            .child(word(size).text_size(px(20.0)))
            .children(button)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    struct Panel {
        state: AppState,
        size: (f32, f32),
        asked: Rc<RefCell<Vec<SettingsEvent>>>,
    }

    impl Render for Panel {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            let asked = Rc::clone(&self.asked);
            let ask = move |event, _: &mut Window, _: &mut App| asked.borrow_mut().push(event);
            let fonts = BundledFonts::default();
            mods_panel(&self.state, self.size, &CecilTheme::dark(), &fonts, &ask)
        }
    }

    fn one(key: &'static str, state: ModState) -> Mod {
        Mod {
            key,
            title: "A mod",
            does: "Does one thing.",
            ask: "Do that one thing",
            without: "That one thing is missing.",
            needs: None,
            mb: 20,
            state,
        }
    }

    #[gpui::test]
    fn a_picked_mod_shows_large_and_one_press_installs_or_removes_it(
        cx: &mut gpui::TestAppContext,
    ) {
        let mods = vec![
            one("a", ModState::Out),
            one("b", ModState::Installing(43)),
            one("c", ModState::Installed),
            one("d", ModState::Failed("No internet.".into())),
        ];
        let state = AppState {
            mods,
            ..AppState::default()
        };
        let asked = Rc::<RefCell<Vec<SettingsEvent>>>::default();
        let sent = Rc::clone(&asked);
        cx.update(|cx| cx.set_reduce_motion(true));
        let size = (PANEL_W, PANEL_H);
        let (_, cx) = cx.add_window_view(|_, _| Panel { state, size, asked });
        let rows = ["mod-row-a", "mod-row-b", "mod-row-c", "mod-row-d"];
        let buttons = ["mod-a", "mod-b", "mod-c", "mod-d"];
        for (i, row) in rows.into_iter().enumerate() {
            let row = cx.debug_bounds(row).expect(row);
            cx.simulate_click(row.center(), gpui::Modifiers::default());
            for (j, button) in buttons.into_iter().enumerate() {
                let act = cx.debug_bounds(button);
                // The second one is on its way: nothing to press yet.
                assert_eq!(act.is_some(), j == i && j != 1, "{button} while {i} shows");
                if let Some(act) = act {
                    cx.simulate_click(act.center(), gpui::Modifiers::default());
                }
            }
        }
        let want = [
            SettingsEvent::InstallMod("a"),
            SettingsEvent::RemoveMod("c"),
            SettingsEvent::InstallMod("d"),
        ];
        assert_eq!(*sent.borrow(), want);
    }

    #[gpui::test]
    fn all_seven_mods_stand_in_the_panel(cx: &mut gpui::TestAppContext) {
        let keys = ["a", "b", "c", "d", "e", "f", "g"];
        let state = AppState {
            mods: keys.map(|key| one(key, ModState::Out)).to_vec(),
            ..AppState::default()
        };
        let asked = Rc::default();
        let size = (PANEL_W, 620.0);
        let (_, cx) = cx.add_window_view(|_, _| Panel { state, size, asked });
        let last = cx.debug_bounds("mod-row-g").expect("the last row");
        assert!(f32::from(last.bottom()) <= 620.0, "{last:?}");
    }
}
