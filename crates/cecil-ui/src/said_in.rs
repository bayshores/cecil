//! Where a part of the chat was said: here, or to an agent in a terminal.

use gpui::{Div, FontWeight, div, prelude::*, px};

use crate::cinema::ink;
use crate::theme::CecilTheme;

/// A line where the talk moves into a terminal, or back into cecil: `last` is where it was.
pub(crate) fn line<'a>(
    last: &mut Option<&'a str>,
    now: Option<&'a str>,
    theme: &CecilTheme,
) -> Option<Div> {
    if std::mem::replace(last, now) == now {
        return None;
    }
    let words = match now {
        Some(app) => format!("From {app} in Terminal"),
        None => "Back in the app".to_string(),
    };
    let line = div()
        .pt(px(14.0))
        .pb(px(8.0))
        .text_size(px(15.0))
        .line_height(px(20.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(ink(theme));
    Some(line.child(words))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_stands_only_where_the_talk_moves() {
        let theme = CecilTheme::dark();
        let mut last = None;
        let places = [
            None,
            Some("Codex"),
            Some("Codex"),
            Some("Claude Code"),
            None,
        ];
        let lines = places.map(|now| line(&mut last, now, &theme).is_some());
        assert_eq!(lines, [false, true, false, true, true]);
    }
}
