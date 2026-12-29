//! Buttons for controls everyone knows (full screen, pause, stop, close, undo): a round one with
//! its mark. Under the pointer it glides open and shows its word beside the mark. The open part is
//! drawn over the row and only looks: the round button keeps its place, and so do the ones beside
//! it. Every other button has its words in full (`cinema::button`).

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, Hsla, SharedString, Window, deferred,
    div, prelude::*, px,
};

use crate::cinema::{Button, ButtonSize, button, ink, label_width, soft_fill};
use crate::icons::{Icon, icon};
use crate::motion::{hover_tween, lerp};
use crate::theme::CecilTheme;

/// Between the word and the mark, and between the word and the end of the open button.
const WORD_GAP: f32 = 8.0;
const WORD_END: f32 = 16.0;

/// A round button with a mark; made by [`icon_button`].
#[derive(IntoElement)]
pub struct IconButton {
    /// Of the hover, apart from the button's own id.
    id: ElementId,
    base: Button,
    mark: Icon,
    word: SharedString,
    size: ButtonSize,
    opens_right: bool,
    theme: CecilTheme,
}

/// A round button that shows `mark`, and `word` under the pointer. A screen reader says `word`.
pub fn icon_button(
    id: impl Into<ElementId>,
    mark: Icon,
    word: impl Into<SharedString>,
    theme: &CecilTheme,
) -> IconButton {
    let (id, word) = (id.into(), word.into());
    IconButton {
        id: ElementId::NamedChild(std::sync::Arc::new(id.clone()), "open".into()),
        base: button(id, word.clone(), theme).folded(true),
        mark,
        word,
        size: ButtonSize::Medium,
        opens_right: false,
        theme: *theme,
    }
}

impl IconButton {
    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    /// Opens to the right, for a button at the left end of its row.
    pub fn opens_right(mut self) -> Self {
        self.opens_right = true;
        self
    }

    pub fn lit(mut self, strength: f32) -> Self {
        self.base = self.base.lit(strength);
        self
    }

    /// What a screen reader says, when the word alone is not enough.
    pub fn spoken(mut self, label: impl Into<SharedString>) -> Self {
        self.base = self.base.spoken(label);
        self
    }

    pub fn on_click(
        mut self,
        click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.base = self.base.on_click(click);
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        let (side, _, words, _) = self.size.numbers();
        let ink = ink(&self.theme);
        let mark = move |kind| icon(kind, words + 4.0, ink);
        let round = self.base.size(self.size).width(side).mark(mark(self.mark));
        let full = WORD_END
            + label_width(&self.word, words, window)
            + WORD_GAP
            + side / 2.0
            + (words + 4.0) / 2.0;
        let (kind, word, right, theme) = (self.mark, self.word, self.opens_right, self.theme);
        hover_tween(self.id, move |t| {
            let open = (t > 0.0).then(|| {
                let word = div().opacity(((t - 0.3) / 0.7).clamp(0.0, 1.0)).child(word);
                open_pill((side, lerp(side, full, t)), right, word, mark(kind), &theme)
                    .opacity((t * 4.0).min(1.0))
            });
            div()
                .relative()
                .size(px(side))
                .flex_shrink_0()
                .text_size(px(words))
                .child(round)
                .children(open.map(|open| deferred(open).with_priority(1)))
        })
    }
}

/// The fill of a resting button over the page, without anything showing through.
pub(crate) fn solid_soft(theme: &CecilTheme) -> Hsla {
    theme.bg0.blend(soft_fill(theme))
}

/// The open button of `size` (height, width) with its mark where the round one has it.
fn open_pill(
    (side, width): (f32, f32),
    right: bool,
    word: Div,
    mark: Div,
    theme: &CecilTheme,
) -> Div {
    let mark = div()
        .size(px(side))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(mark);
    let word = word.flex_shrink_0().whitespace_nowrap();
    let parts: [AnyElement; 2] = if right {
        [mark.into_any_element(), word.into_any_element()]
    } else {
        [word.into_any_element(), mark.into_any_element()]
    };
    div()
        .absolute()
        .top_0()
        .map(|el| if right { el.left_0() } else { el.right_0() })
        .w(px(width))
        .h(px(side))
        .rounded(px(side / 2.0))
        .overflow_hidden()
        // Nothing under the word may show through it.
        .bg(solid_soft(theme))
        .text_color(ink(theme))
        .font_weight(FontWeight::MEDIUM)
        .flex()
        .items_center()
        .map(|el| if right { el } else { el.justify_end() })
        .children(parts)
}
