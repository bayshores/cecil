//! Any clickable box that lights up from inside like a button.

use super::*;

/// Any clickable box that lights up from inside like a button; made by [`lit_box`].
#[derive(IntoElement)]
pub struct LitBox {
    key: ElementId,
    el: Stateful<Div>,
    radius: f32,
    glow: Hsla,
    rest: f32,
    theme: Rc<CecilTheme>,
    inner: AnyElement,
    glass: bool,
    grows: bool,
}

impl LitBox {
    /// Made of what a button is made of: its fill, its silver edge and its light.
    pub fn glass(mut self) -> Self {
        self.glass = true;
        self
    }

    /// As tall as what is in it, for words that may take more than one line.
    pub fn grows(mut self) -> Self {
        self.grows = true;
        self
    }
}

/// Lights `el` from inside under the pointer, with `inner` drawn over the light and out to the
/// box's edges. `rest` is how strong the light is with no pointer near. Give `el` its size, fill,
/// role and click; it is reached by keyboard and shows the same ring as a button.
pub fn lit_box(
    key: impl Into<ElementId>,
    el: Stateful<Div>,
    radius: f32,
    glow: Hsla,
    rest: f32,
    theme: &CecilTheme,
    inner: impl IntoElement,
) -> LitBox {
    LitBox {
        key: key.into(),
        el,
        radius,
        glow,
        rest,
        theme: Rc::new(*theme),
        inner: inner.into_any_element(),
        glass: false,
        grows: false,
    }
}

impl RenderOnce for LitBox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ring = ink(&self.theme);
        let el = self
            .el
            .relative()
            .rounded(px(self.radius))
            .border_2()
            .border_color(transparent_black())
            // reach: allow (the box handed in says what it is)
            .cursor_pointer()
            .tab_index(0)
            .focus_visible(move |s| s.border_color(ring));
        let (radius, glow, rest, theme) = (self.radius, self.glow, self.rest, self.theme);
        let glassy = self.glass;
        window
            .with_element_namespace(self.key, |window| match glassy {
                true => glass(el, radius, glow, (rest, 1.0), true, &theme, window, cx),
                false => lit(el, radius, glow, rest, &theme, window, cx),
            })
            .child(match self.grows {
                true => div().m(px(-RING)).child(self.inner),
                false => div().absolute().inset(px(-RING)).child(self.inner),
            })
    }
}
