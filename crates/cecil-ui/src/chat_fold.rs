//! A long message in the chat shows its first lines; the rest opens with "Read the rest".

/// A message up to this many characters shows whole.
const WHOLE: usize = 320;
/// The first lines of a longer one end at the last sentence within this many characters.
const LEAD: usize = 240;
/// A question at the end stays in sight up to this many characters.
const QUESTION: usize = 220;

/// What a long message shows while it is folded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Folded {
    pub(crate) lead: String,
    /// The question it ends with: the person is asked for something, so it is never hidden.
    pub(crate) question: Option<String>,
}

/// The folded message, or `None` when it is short enough to show whole.
pub(crate) fn fold(text: &str) -> Option<Folded> {
    if text.chars().count() <= WHOLE {
        return None;
    }
    let lead = lead_of(text);
    let rest = text[lead.len()..].trim();
    let last = rest.rsplit("\n\n").next().unwrap_or_default().trim();
    let asks = last.ends_with('?') && last.chars().count() <= QUESTION;
    let question = asks.then(|| last.to_string());
    // Nothing would be left to open.
    (question.as_deref() != Some(rest) && !rest.is_empty()).then(|| Folded {
        lead: lead.trim_end().to_string(),
        question,
    })
}

/// The start of `text` that shows: whole paragraphs, else whole sentences, else whole words.
fn lead_of(text: &str) -> &str {
    let end = text
        .char_indices()
        .nth(LEAD)
        .map_or(text.len(), |(at, _)| at);
    // Code and tables read wrong when they are cut, so the lead ends before them.
    let end = ["\n```", "\n|"]
        .iter()
        .filter_map(|mark| text[..end].find(mark))
        .fold(end, usize::min);
    let head = &text[..end];
    let paragraph = head.rfind("\n\n").filter(|at| *at >= 20);
    let sentence = head
        .char_indices()
        .filter(|(at, c)| {
            let next = text[at + c.len_utf8()..].chars().next();
            matches!(c, '.' | '!' | '?') && next.is_none_or(char::is_whitespace)
        })
        .map(|(at, c)| at + c.len_utf8())
        .next_back()
        .filter(|at| *at >= 20);
    let word = || head.rfind(char::is_whitespace);
    let cut = paragraph.max(sentence).or_else(word).unwrap_or(end);
    &text[..cut]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_message_shows_its_first_sentences_and_the_question_it_ends_with() {
        assert_eq!(fold("Done. The title is bigger now."), None);

        let middle = "I tried it at three sizes and kept the middle one. ".repeat(8);
        let text = format!("The title is bigger. It stays to the end.\n\n{middle}\n\nKeep it?");
        let folded = fold(&text).expect("it is long");
        assert!(folded.lead.starts_with("The title is bigger."));
        assert!(folded.lead.ends_with('.') && folded.lead.chars().count() <= LEAD);
        assert_eq!(folded.question.as_deref(), Some("Keep it?"));

        // Code is never cut in half, and a text without any sentence ends on a whole word.
        let code = format!("Here is the look I wrote for it.\n```\n{middle}\n```");
        assert_eq!(
            fold(&code).unwrap().lead,
            "Here is the look I wrote for it."
        );
        let words = "tall blue doors ".repeat(40);
        assert!(
            ["tall", "blue", "doors"]
                .iter()
                .any(|w| fold(&words).unwrap().lead.ends_with(w))
        );
    }
}
