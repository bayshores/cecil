//! What a checkpoint's long ask, written for the agent, says to the person.

use crate::state::format_short_time;

/// The stage headline of a waiting stop: a few words, never the whole ask (the ask is written
/// for the agent and can run past a thousand characters). A storyboard reads "Storyboard: 14
/// shots, 0:30"; another stop keeps the first sentence of its ask.
pub(crate) fn stop_headline(kind: &str, ask: &str) -> String {
    let first = ask.lines().next().unwrap_or("").trim();
    if kind == "board" || first.starts_with("The storyboard is ready") {
        // The ask opens "The storyboard is ready (C1): 14 shots, 30 s, 1920x1080, ...".
        let words: Vec<&str> = first
            .split([' ', ','])
            .filter(|word| !word.is_empty())
            .collect();
        let number_before = |unit: &str| {
            words
                .windows(2)
                .find(|pair| pair[1] == unit)
                .and_then(|pair| pair[0].parse::<f64>().ok())
        };
        let mut facts = Vec::new();
        if let Some(shots) = number_before("shots") {
            facts.push(format!("{shots} shots"));
        }
        if let Some(secs) = number_before("s") {
            facts.push(format_short_time(secs));
        }
        return if facts.is_empty() {
            "Storyboard".to_string()
        } else {
            format!("Storyboard: {}", facts.join(", "))
        };
    }
    let sentence = first.split(". ").next().unwrap_or(first);
    if sentence.chars().count() > 80 {
        let cut: String = sentence.chars().take(79).collect();
        format!("{}\u{2026}", cut.trim_end())
    } else {
        sentence.to_string()
    }
}

/// The lines of a stop's ask only the person can answer (the shape cecil guessed, the bans the
/// agent guessed), shown under the headline; the rest stays the agent's.
pub(crate) fn stop_person_lines(ask: &str) -> Option<String> {
    let lines: Vec<&str> = ask
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with("Shape:") || line.starts_with("Bans I guessed"))
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}
