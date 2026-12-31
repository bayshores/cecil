//! The commands behind "/" in the chat's message box and in Home's prompt box: what a typed slash
//! finds, what Enter does with it, and the list over the box. The commands themselves are the command palette's
//! (`overlays::palette_commands`), run by the shell's `run_palette_command`.

use gpui::{
    Anchor, App, FontWeight, Role, ScrollHandle, SharedString, Window, anchored, deferred, div,
    point, prelude::*, px,
};

use cecil_schema::ApprovalMode;

use crate::motion::{MotionSpec, lerp, place_on_screen, presence_keep, tween, tween_on};
use crate::overlays::{
    PALETTE_PICK, PaletteCommand, hold_message, overlay_glass_sheet, palette_commands, picked_fill,
    sheet_fill, side_question, swarm_goal,
};
use crate::reach::Reach;
use crate::state::AppState;
use crate::theme::CecilTheme;

/// Where the message box was drawn, for `place_on_screen`.
pub(crate) const MESSAGE_BOX_PLACE: &str = "chat-message-box";

const ROW_H: f32 = 48.0;
const ROW_GAP: f32 = 2.0;
const PAD: f32 = 6.0;
/// Between the list and the message box.
const OVER_BOX: f32 = 8.0;
/// Six rows and the top half of the seventh's word, which shows that the list scrolls.
const MAX_H: f32 = 328.0;
/// Kept free over the list, for the window's own buttons.
const TOP_ROOM: f32 = 48.0;

// ---------------------------------------------------------------------------
// What is typed
// ---------------------------------------------------------------------------

/// The box the slash is typed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlashBox {
    /// The message box of a video's chat.
    Message,
    /// Home's prompt box, before there is a video.
    Home,
}

/// The commands that do something on Home, in the order "/" shows them there.
const HOME_COMMANDS: [&str; 9] = [
    "swarm",
    "model",
    "tools",
    "projects",
    "agents",
    "theme",
    "settings",
    "shortcuts",
    "permissions",
];

/// Every command of this box.
fn commands(state: &AppState, typed_in: SlashBox) -> Vec<PaletteCommand> {
    let mut all = palette_commands(state);
    if typed_in == SlashBox::Home {
        all.retain(|command| HOME_COMMANDS.contains(&command.id));
    }
    all
}

/// The words in "/swarm make a trailer": a message for one agent that leads helpers.
pub fn typed_swarm(draft: &str) -> Option<String> {
    swarm_goal(draft.strip_prefix('/')?)
}

/// One command the typed words found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlashRow {
    pub id: &'static str,
    /// What is typed after the slash.
    pub word: &'static str,
    pub hint: &'static str,
    /// What `run_palette_command` gets: the id, or "hold" with a message after it.
    pub run: String,
}

/// What Enter does with the message box's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlashEnter {
    /// They are a message for the agent, sent as they are.
    Message,
    /// A command, in the words `run_palette_command` takes.
    Run(String),
    /// A command that cannot do anything now, and why.
    Say(&'static str),
}

/// The one word that is typed for a command: its name, or its short id when the name is more
/// than one word ("/safe" for "safe area").
pub fn typed_word(command: &PaletteCommand) -> &'static str {
    if command.words.contains(' ') {
        command.id
    } else {
        command.words
    }
}

/// The words after the slash, in small letters. `None` when the message is not a slash command: the
/// slash has to be its first letter, with something other than a space after it.
fn slash_query(draft: &str) -> Option<String> {
    let typed = draft.strip_prefix('/')?;
    if typed.starts_with(char::is_whitespace) || typed.contains('\n') {
        return None;
    }
    Some(typed.trim_end().to_ascii_lowercase())
}

/// Every name a command is found by, the one that is typed first. "/export" is a render too.
fn names(command: &PaletteCommand) -> impl Iterator<Item = &'static str> {
    let second = match command.id {
        "render" => Some("export"),
        "side" => Some("btw"),
        _ => None,
    };
    [typed_word(command), command.words]
        .into_iter()
        .chain(second)
}

/// How well a command fits, the best lowest: 0 a name starts with the typed words, 1 a later word
/// of its name does, 2 a word of its description does. With it the length of the name that fits:
/// a shorter one is closer to what is typed.
fn match_rank(command: &PaletteCommand, query: &str) -> Option<(u8, usize)> {
    let starts = |word: &&str| word.to_ascii_lowercase().starts_with(query);
    let word = typed_word(command);
    let mut hint = command.hint.split(|c: char| !c.is_alphanumeric());
    if let Some(name) = names(command).find(starts) {
        Some((0, name.len()))
    } else if command.words.split(' ').any(|part| starts(&part)) {
        Some((1, word.len()))
    } else if hint.any(|part| starts(&part)) {
        Some((2, word.len()))
    } else {
        None
    }
}

/// The commands "/" shows first, before a letter is typed. The mode is the one that is off.
fn first_commands(state: &AppState, typed_in: SlashBox) -> Vec<&'static str> {
    if typed_in == SlashBox::Home {
        return HOME_COMMANDS.to_vec();
    }
    let other_mode = match state.approval_mode {
        ApprovalMode::Ask => "auto",
        ApprovalMode::Auto => "ask",
    };
    vec![
        "render", "side", "swarm", "model", "draft", other_mode, "hold", "rewind", "tools",
    ]
}

/// The commands a box's words find, best first. Empty when the words are for the agent.
pub fn slash_rows(state: &AppState, typed_in: SlashBox, draft: &str) -> Vec<SlashRow> {
    // "/swarm make a trailer": the row stays, and says what Enter starts.
    if typed_swarm(draft).is_some() {
        let all = commands(state, typed_in).into_iter();
        return all.filter(|c| c.id == "swarm").map(row_of).collect();
    }
    let Some(query) = slash_query(draft) else {
        return Vec::new();
    };
    // "/hold keep the logo": the words after it go with the hold.
    if typed_in == SlashBox::Message
        && let Some(note) = hold_message(&draft[1..])
    {
        return vec![SlashRow {
            id: "hold",
            word: "hold",
            hint: "Pause agent edits and leave this message",
            run: format!("hold {note}"),
        }];
    }
    // "/btw why this song?": the question goes to the side chat.
    if typed_in == SlashBox::Message
        && let Some(question) = side_question(&draft[1..])
    {
        return vec![SlashRow {
            id: "side",
            word: "side",
            hint: "Ask the AI a question while it works",
            run: format!("side {question}"),
        }];
    }
    let first = first_commands(state, typed_in);
    let mut found: Vec<((u8, usize), SlashRow)> = commands(state, typed_in)
        .into_iter()
        // The person is in the chat: "/chat" is found by its name only.
        .filter(|command| !query.is_empty() || command.id != "chat")
        .filter_map(|command| {
            let rank = if query.is_empty() {
                let place = first.iter().position(|id| *id == command.id);
                (0, place.unwrap_or(first.len()))
            } else {
                match_rank(&command, &query)?
            };
            Some((rank, row_of(command)))
        })
        .collect();
    // Commands that fit as well keep the palette's order.
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, row)| row).collect()
}

fn row_of(command: PaletteCommand) -> SlashRow {
    SlashRow {
        id: command.id,
        word: typed_word(&command),
        hint: command.hint,
        run: command.id.to_string(),
    }
}

/// What Enter does. `lit` is the row with the light on it while the list is open; with the list
/// closed only a command typed in full runs.
pub fn slash_enter(
    state: &AppState,
    typed_in: SlashBox,
    draft: &str,
    lit: Option<usize>,
) -> SlashEnter {
    // Words after "/swarm" are sent like any others.
    if typed_swarm(draft).is_some() {
        return SlashEnter::Message;
    }
    let Some(query) = slash_query(draft) else {
        return SlashEnter::Message;
    };
    let rows = slash_rows(state, typed_in, draft);
    if let Some(row) = lit.and_then(|lit| rows.get(lit)) {
        return SlashEnter::Run(row.run.clone());
    }
    // A hold with a message after it is typed in full.
    let in_message = typed_in == SlashBox::Message;
    if in_message && let Some(note) = hold_message(&draft[1..]) {
        return SlashEnter::Run(format!("hold {note}"));
    }
    if in_message && let Some(question) = side_question(&draft[1..]) {
        return SlashEnter::Run(format!("side {question}"));
    }
    let in_full = commands(state, typed_in)
        .into_iter()
        .find(|command| names(command).any(|name| name == query));
    match in_full {
        Some(command) => SlashEnter::Run(command.id.to_string()),
        None if in_message && query == "hold" => {
            SlashEnter::Say("Agent edits are on hold. Type /release.")
        }
        None if in_message && query == "release" => SlashEnter::Say("Agent edits are not on hold."),
        None => SlashEnter::Message,
    }
}

/// What Tab makes of the words: the row's command in full. One that takes words gets a space.
pub fn completed(row: &SlashRow) -> String {
    match row.word {
        "hold" | "swarm" | "side" => format!("/{} ", row.word),
        word => format!("/{word}"),
    }
}

/// Which row has the light, and whether Escape closed the list. Both belong to the words they
/// were set for, so one more letter puts the light on the first row and opens the list again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlashCursor {
    draft: String,
    lit: usize,
    closed: bool,
}

impl SlashCursor {
    pub fn lit(&self, draft: &str) -> usize {
        if self.draft == draft { self.lit } else { 0 }
    }

    pub fn is_closed(&self, draft: &str) -> bool {
        self.closed && self.draft == draft
    }

    /// Moves the light `by` rows among `count`, around the ends.
    pub fn step(&mut self, draft: &str, by: isize, count: usize) {
        let from = self.lit(draft) as isize;
        *self = Self {
            draft: draft.to_string(),
            lit: (from + by).rem_euclid(count.max(1) as isize) as usize,
            closed: false,
        };
    }

    pub fn close(&mut self, draft: &str) {
        *self = Self {
            draft: draft.to_string(),
            lit: 0,
            closed: true,
        };
    }
}

// ---------------------------------------------------------------------------
// The list
// ---------------------------------------------------------------------------

/// What the list asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlashEvent {
    Run(String),
    Close,
}

/// The open list, as it is drawn.
#[derive(Clone, Debug)]
pub struct SlashView {
    pub rows: Vec<SlashRow>,
    pub lit: usize,
    pub scroll: ScrollHandle,
}

impl SlashView {
    /// What a screen reader says when the list opens, gets shorter or its light moves. The typing
    /// stays in the message box, so nothing else tells about the list.
    pub(crate) fn spoken(&self) -> String {
        let lit = self.lit.min(self.rows.len().saturating_sub(1));
        let Some(row) = self.rows.get(lit) else {
            return String::new();
        };
        let (at, count) = (lit + 1, self.rows.len());
        let commands = if count == 1 { "command" } else { "commands" };
        format!("{}. {}. {at} of {count} {commands}", row.word, row.hint)
    }
}

/// How high the list may be: it never reaches the top of the window.
fn list_height(rows: usize, message_box_top: Option<f32>) -> f32 {
    let all = rows as f32 * (ROW_H + ROW_GAP) - ROW_GAP + 2.0 * PAD;
    let two = 2.0 * ROW_H + ROW_GAP + 2.0 * PAD;
    let room = message_box_top.map_or(MAX_H, |top| top - OVER_BOX - TOP_ROOM);
    all.min(room.clamp(two, MAX_H))
}

/// The list of commands over a text box, which was drawn at the place named `over`. It goes in a
/// `relative` parent that starts where the box does, and draws over what is above it. `None`
/// lets it leave.
pub(crate) fn render_slash_menu<F>(
    view: Option<SlashView>,
    over: &'static str,
    width: f32,
    theme: &CecilTheme,
    on_event: F,
) -> impl IntoElement
where
    F: Fn(SlashEvent, &mut Window, &mut App) + Clone + 'static,
{
    let theme = *theme;
    presence_keep("slash-menu", view, move |view, t| {
        let top = place_on_screen(over).map(|place| f32::from(place.origin.y));
        let height = list_height(view.rows.len(), top);
        let rise = lerp(MotionSpec::ITEM_RISE_PX, 0.0, t);
        div().absolute().top_0().left_0().child(
            deferred(
                anchored()
                    .anchor(Anchor::BottomLeft)
                    .offset(point(px(0.0), px(rise - OVER_BOX)))
                    .snap_to_window_with_margin(px(8.0))
                    // Fewer rows after one more letter: the list eases to its new height.
                    .child(tween("slash-height", height, move |height| {
                        slash_sheet(&view, over, width, height, &theme, on_event).opacity(t)
                    })),
            )
            .with_priority(1),
        )
    })
}

fn slash_sheet<F>(
    view: &SlashView,
    over: &'static str,
    width: f32,
    height: f32,
    theme: &CecilTheme,
    on_event: F,
) -> gpui::Stateful<gpui::Div>
where
    F: Fn(SlashEvent, &mut Window, &mut App) + Clone + 'static,
{
    let mut rows = div()
        .id("slash-rows")
        .size_full()
        .overflow_y_scroll()
        .track_scroll(&view.scroll)
        .flex()
        .flex_col()
        .gap(px(ROW_GAP));
    for (at, row) in view.rows.iter().enumerate() {
        let place = (at + 1, view.rows.len());
        rows = rows.child(slash_row(
            row,
            place,
            at == view.lit,
            theme,
            on_event.clone(),
        ));
    }
    overlay_glass_sheet(theme, 16.0, 0.0)
        // It lies on the conversation: none of its words may show through.
        .bg(sheet_fill(theme).alpha(1.0))
        .id("slash-menu-sheet")
        .role(Role::ListBox)
        .aria_label("Commands")
        .w(px(width))
        .h(px(height))
        // Around the scrolled rows, so the last one keeps its distance from the edge too.
        .p(px(PAD))
        .occlude()
        .on_mouse_down_out(move |press, window, cx| {
            // A press on the box goes on with the words: its Send runs the lit command.
            let on_box = place_on_screen(over).is_some_and(|place| place.contains(&press.position));
            if !on_box {
                on_event(SlashEvent::Close, window, cx);
            }
        })
        .child(rows)
}

fn slash_row<F>(
    row: &SlashRow,
    (at, count): (usize, usize),
    lit: bool,
    theme: &CecilTheme,
    on_event: F,
) -> impl IntoElement
where
    F: Fn(SlashEvent, &mut Window, &mut App) + 'static,
{
    let (theme, row) = (*theme, row.clone());
    tween_on(
        SharedString::from(format!("slash-lit-{}", row.id)),
        lit,
        move |t| {
            let run = row.run.clone();
            div()
                .id(SharedString::from(format!("slash-row-{}", row.id)))
                .control(
                    Role::ListBoxOption,
                    format!("{}. {}", row.word, row.hint),
                    &theme,
                )
                .aria_selected(lit)
                .aria_position_in_set(at)
                .aria_size_of_set(count)
                .relative()
                .w_full()
                .h(px(ROW_H))
                .flex_shrink_0()
                .px(px(10.0))
                .py(px(5.0))
                .rounded(px(10.0))
                .flex()
                .flex_col()
                .cursor_pointer()
                .bg(picked_fill(&theme, t))
                .on_click(move |_, window, cx| {
                    on_event(SlashEvent::Run(run.clone()), window, cx);
                })
                .children((!lit).then(|| crate::components::control_wash(10.0, false, &theme)))
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .text_size(px(15.0))
                        .line_height(px(20.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(row.word),
                )
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .text_size(px(14.0))
                        .line_height(px(18.0))
                        .child(row.hint),
                )
        },
    )
    .duration(PALETTE_PICK)
}

#[cfg(test)]
mod tests {
    use super::SlashBox::{Home, Message};
    use super::*;

    fn words(state: &AppState, draft: &str) -> Vec<&'static str> {
        slash_rows(state, Message, draft)
            .iter()
            .map(|row| row.word)
            .collect()
    }

    #[test]
    fn a_slash_finds_commands_by_name_first() {
        let state = AppState::demo_populated();
        // The slash alone lists what is used most first, then every other command but "chat", in
        // the palette's order, each as one word.
        let all = slash_rows(&state, Message, "/");
        assert_eq!(all.len(), palette_commands(&state).len() - 1);
        let first = [
            "render", "side", "swarm", "model", "draft", "auto", "hold", "rewind", "tools",
        ];
        assert_eq!(
            &words(&state, "/")[..10],
            [&first[..], &["moments"]].concat()
        );
        assert!(!all.iter().any(|row| row.id == "chat"));
        assert_eq!(words(&state, "/chat")[0], "chat");
        let mut in_auto = state.clone();
        in_auto.approval_mode = ApprovalMode::Auto;
        assert_eq!(words(&in_auto, "/")[5], "ask");
        for (at, row) in all.iter().enumerate() {
            assert!(!row.word.contains(' '), "{} is not one word", row.word);
            assert!(!all[..at].iter().any(|other| other.word == row.word));
            // Typed in full it is the first one, so Enter runs what the person typed.
            assert_eq!(words(&state, &format!("/{}", row.word))[0], row.word);
        }

        // Names that start with the letters, the shorter first; then the other matches.
        let found = words(&state, "/re");
        assert_eq!(&found[..3], ["render", "rewind", "references"]);
        assert!(found[3..].contains(&"cancel"), "{found:?}");
        assert_eq!(words(&state, "/REN")[0], "render");
        // "Export" is a second name of the render, not only a word of the draft.
        assert_eq!(&words(&state, "/export")[..2], ["render", "draft"]);
        assert_eq!(
            slash_enter(&state, Message, "/export", None),
            SlashEnter::Run("render".to_string())
        );
        // The whole name works too, for the commands that are typed as one word of it.
        assert_eq!(words(&state, "/safe ar"), ["safe"]);
        assert_eq!(words(&state, "/au")[0], "auto");
        assert_eq!(words(&state, "/ask")[0], "ask");
        // Two names for the side chat, each with the question after it.
        for typed in ["/btw why this song?", "/side why this song?"] {
            let asks = SlashEnter::Run("side why this song?".to_string());
            assert_eq!(slash_enter(&state, Message, typed, None), asks);
        }
        assert_eq!(words(&state, "/btw")[0], "side");
    }

    #[test]
    fn words_that_are_no_command_stay_a_note() {
        let state = AppState::demo_populated();
        for note in [
            "",
            "render",
            " /render",
            "/ render",
            "/foo bar",
            "/render it now",
            "/render\nplease",
            "/Users/me/clip.mp4 use this",
            "//",
        ] {
            assert!(
                slash_rows(&state, Message, note).is_empty(),
                "{note:?} opened"
            );
            assert_eq!(
                slash_enter(&state, Message, note, None),
                SlashEnter::Message,
                "{note:?}"
            );
            assert_eq!(
                slash_enter(&state, Message, note, Some(0)),
                SlashEnter::Message
            );
        }
    }

    #[test]
    fn swarm_takes_the_words_after_it_and_home_lists_only_what_works_there() {
        let state = AppState::demo_populated();
        for typed_in in [Message, Home] {
            // On its own it is a command, which asks for the words.
            let alone = slash_enter(&state, typed_in, "/swarm ", Some(0));
            assert_eq!(alone, SlashEnter::Run("swarm".to_string()));
            // With words it is a message, over any number of lines, and its row stays.
            let typed = "/Swarm make a trailer\nwith two songs";
            let goal = typed_swarm(typed);
            assert_eq!(goal.as_deref(), Some("make a trailer\nwith two songs"));
            assert_eq!(slash_rows(&state, typed_in, typed)[0].id, "swarm");
            let enter = slash_enter(&state, typed_in, typed, Some(0));
            assert_eq!(enter, SlashEnter::Message);
        }
        assert_eq!(typed_swarm("swarm of bees"), None);
        assert_eq!(typed_swarm("/swarms of bees"), None);

        let on_home = slash_rows(&state, Home, "/");
        let ids: Vec<_> = on_home.iter().map(|row| row.id).collect();
        assert_eq!(ids, HOME_COMMANDS);
        assert!(slash_rows(&state, Home, "/render").is_empty());
        assert_eq!(
            slash_enter(&state, Home, "/hold keep it", None),
            SlashEnter::Message
        );
    }

    #[test]
    fn enter_runs_the_lit_row_or_a_command_typed_in_full() {
        let mut state = AppState::demo_populated();
        state.held = false;
        let run = |id: &str| SlashEnter::Run(id.to_string());
        assert_eq!(slash_enter(&state, Message, "/ren", Some(0)), run("render"));
        assert_eq!(slash_enter(&state, Message, "/re", Some(1)), run("rewind"));
        // The list was closed: half a command is a message, a whole one still runs.
        assert_eq!(
            slash_enter(&state, Message, "/ren", None),
            SlashEnter::Message
        );
        assert_eq!(
            slash_enter(&state, Message, "/render ", None),
            run("render")
        );
        assert_eq!(
            slash_enter(&state, Message, "/cancel render", None),
            run("cancel")
        );

        // A screen reader hears the lit row and how many the letters found.
        let mut view = SlashView {
            rows: slash_rows(&state, Message, "/rew"),
            lit: 0,
            scroll: ScrollHandle::new(),
        };
        let rewind = "rewind. Go back to an earlier message.";
        assert_eq!(view.spoken(), format!("{rewind} 1 of 1 command"));
        view.rows = slash_rows(&state, Message, "/re");
        view.lit = 1;
        assert!(view.spoken().starts_with(&format!("{rewind} 2 of ")));

        // A hold takes the words after it along.
        let hold = run("hold keep the logo");
        assert_eq!(
            slash_enter(&state, Message, "/hold keep the logo", None),
            hold
        );
        assert_eq!(
            slash_enter(&state, Message, "/Hold keep the logo", Some(0)),
            hold
        );
        assert_eq!(slash_enter(&state, Message, "/hold", None), run("hold"));
        assert!(matches!(
            slash_enter(&state, Message, "/release", None),
            SlashEnter::Say(_)
        ));
        // On hold the command is "release", and "/hold" must not let the agent go on.
        state.held = true;
        assert_eq!(slash_enter(&state, Message, "/release", None), run("hold"));
        assert!(matches!(
            slash_enter(&state, Message, "/hold", Some(0)),
            SlashEnter::Say(_)
        ));
    }

    #[test]
    fn the_light_and_a_closed_list_belong_to_the_typed_words() {
        let mut cursor = SlashCursor::default();
        cursor.step("/re", -1, 5);
        assert_eq!(cursor.lit("/re"), 4);
        cursor.step("/re", 1, 5);
        assert_eq!(cursor.lit("/re"), 0);
        cursor.step("/re", 1, 5);
        assert_eq!(cursor.lit("/ren"), 0, "new words start at the top");
        cursor.close("/re");
        assert!(cursor.is_closed("/re") && !cursor.is_closed("/ren"));
    }

    #[test]
    fn the_list_keeps_clear_of_the_window_top() {
        assert_eq!(list_height(1, None), 60.0);
        assert_eq!(list_height(27, Some(700.0)), MAX_H);
        // The row that is cut off shows part of its word (it starts 5 pt down, 20 pt high).
        let cut = (MAX_H - 2.0 * PAD) % (ROW_H + ROW_GAP);
        assert!((14.0..20.0).contains(&cut), "{cut}");
        assert_eq!(list_height(27, Some(300.0)), 300.0 - OVER_BOX - TOP_ROOM);
        assert!(list_height(27, Some(60.0)) >= 2.0 * ROW_H);
    }
}
