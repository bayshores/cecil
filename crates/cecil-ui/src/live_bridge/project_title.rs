//! The short name a new video gets from the request, by plain rules: no model is asked.

use crate::lanes::from_capital;

/// Most characters and words of a name. A request of one word more is kept whole.
const MAX_CHARS: usize = 28;
const MAX_WORDS: usize = 4;
/// Most characters of a name the person gave in quotes.
const MAX_GIVEN_CHARS: usize = 60;

/// What a video can be called. The first six say nothing about which one it is.
const KINDS: [&str; 25] = [
    "video",
    "videos",
    "film",
    "movie",
    "clip",
    "edit",
    "trailer",
    "teaser",
    "promo",
    "ad",
    "advert",
    "commercial",
    "reel",
    "short",
    "intro",
    "outro",
    "montage",
    "animation",
    "explainer",
    "demo",
    "recap",
    "slideshow",
    "vlog",
    "story",
    "tour",
];
const PLAIN_KINDS: usize = 6;
/// Words that stand for the video or its files and name nothing.
const EMPTY_WORDS: [&str; 10] = [
    "it",
    "this",
    "that",
    "these",
    "something",
    "one",
    "clips",
    "footage",
    "file",
    "files",
];
const MAKERS: [&str; 9] = [
    "make", "create", "generate", "produce", "build", "edit", "cut", "design", "animate",
];
/// The makers that are never the start of a name themselves.
const PLAIN_MAKERS: usize = 4;
const ARTICLES: [&str; 12] = [
    "a", "an", "the", "my", "our", "your", "his", "her", "their", "its", "some", "this",
];
const GREETINGS: [&str; 13] = [
    "hey", "hi", "hello", "please", "pls", "ok", "okay", "and", "so", "then", "now", "let's",
    "lets",
];
const ASKERS: [&str; 7] = ["i", "we", "i'd", "we'd", "can", "could", "would"];
const AFTER_ASKERS: [&str; 9] = [
    "you", "i", "we", "want", "need", "like", "to", "have", "please",
];
/// Words a new thought starts with: the name ends before them.
const BREAKS: [&str; 11] = [
    "which", "that", "who", "where", "while", "with", "using", "from", "because", "should", "but",
];
/// Words a name never ends on.
const LOOSE_ENDS: [&str; 24] = [
    "a", "an", "the", "my", "our", "your", "his", "her", "their", "its", "of", "for", "in", "on",
    "at", "and", "or", "to", "by", "is", "are", "about", "over", "&",
];
const LINKS: [&str; 4] = ["for", "about", "of", "on"];
const UNITS: [&str; 12] = [
    "s", "sec", "secs", "second", "seconds", "min", "mins", "minute", "minutes", "hour", "hours",
    "fps",
];
const NUMBERS: [&str; 8] = [
    "half", "one", "two", "three", "five", "ten", "thirty", "sixty",
];
const FILE_ENDINGS: [&str; 20] = [
    "mp4", "mov", "m4v", "webm", "mkv", "gif", "png", "jpg", "jpeg", "heic", "webp", "svg", "wav",
    "mp3", "m4a", "aac", "pdf", "txt", "md", "json",
];
const SITE_ENDINGS: [&str; 12] = [
    "com", "org", "net", "io", "app", "dev", "co", "ai", "run", "tv", "me", "edu",
];

fn is(list: &[&str], word: &str) -> bool {
    list.contains(&word.to_lowercase().as_str())
}

/// A short name for the video this request asks for: the name the person gave it, else what it
/// is about, else the name of the file or site it is made from.
pub(super) fn short_title(request: &str, starter: Option<&str>) -> String {
    let asked = if request.trim().is_empty() {
        starter.unwrap_or_default()
    } else {
        request
    };
    // A path from the terminal has a backslash before each space.
    let asked = asked
        .replace("\\ ", "_")
        .replace(['\u{2018}', '\u{2019}'], "'");
    if let Some(given) = given_name(&asked) {
        return given;
    }
    let (thoughts, place) = thoughts(&asked);
    let place = place.map(|place| from_capital(&place));
    let mut kind = None;
    // "make a ..." says best what is wanted, else the first words do.
    let asks = thoughts.iter().find_map(|words| after_make_a(words));
    let first =
        (thoughts.iter().map(|words| without_opener(words))).find(|words| !words.is_empty());
    for words in asks.into_iter().chain(first) {
        match words {
            [one] if is(&KINDS, one) => kind = kind.or(Some(one.to_lowercase())),
            _ => {
                let name = name_of(words);
                if !name.is_empty() && !name.split(' ').all(|w| is(&EMPTY_WORDS, w)) {
                    return from_capital(&name);
                }
            }
        }
    }
    let kind = kind.filter(|kind| !is(&KINDS[..PLAIN_KINDS], kind));
    match (place, kind) {
        (Some(place), Some(kind)) if fits(&[&place, &kind]) => format!("{place} {kind}"),
        (Some(place), _) => place,
        (None, Some(kind)) => format!("New {kind}"),
        (None, None) => "New video".to_string(),
    }
}

/// The name in "a trailer called Harbor Nights" or "call it Harbor Nights", as the person wrote it.
fn given_name(asked: &str) -> Option<String> {
    let words: Vec<&str> = asked.split_whitespace().collect();
    let at = words.windows(2).position(|pair| {
        (is(&KINDS, pair[0]) && is(&["called", "named", "titled"], pair[1]))
            || (is(&["call", "name"], pair[0]) && is(&["it"], pair[1]))
    })?;
    let rest = words[at + 2..].join(" ");
    let quote = rest.chars().next()?;
    let end = match quote {
        '"' | '\'' => Some(quote),
        '\u{201c}' => Some('\u{201d}'),
        _ => None,
    };
    if let Some(end) = end {
        let inside = rest[quote.len_utf8()..].split(end).next()?.trim();
        let name: String = inside.chars().take(MAX_GIVEN_CHARS).collect();
        return (!name.is_empty()).then_some(name);
    }
    let (thoughts, _) = thoughts(&rest);
    let words = thoughts.into_iter().next()?;
    let end = words.iter().position(|word| is(&LINKS[..2], word));
    let name = cut(&words[..end.unwrap_or(words.len())]);
    (!name.is_empty()).then_some(name)
}

/// The request in pieces that each end at a natural break, without addresses and lengths, and
/// the name of the first file or site in it.
fn thoughts(asked: &str) -> (Vec<Vec<&str>>, Option<String>) {
    let mut all = vec![Vec::new()];
    let mut place = None;
    for line in asked.lines() {
        all.push(Vec::new());
        let mut words = line.split_whitespace().peekable();
        while let Some(raw) = words.next() {
            let word = raw.trim_matches(|c: char| "\"'()[]{}<>,;:!?.\u{201c}\u{201d}".contains(c));
            // The slash or dots an address starts with belong to it.
            let address =
                raw.trim_matches(|c: char| "\"'()[]{}<>,;:!?\u{201c}\u{201d}".contains(c));
            if let Some(name) = place_of(address.trim_end_matches('.')) {
                place = place.or(Some(name).filter(|name| !name.is_empty()));
                all.push(Vec::new());
                continue;
            }
            if is_length(word, words.peek().copied()) {
                let counts = |next: &&str| {
                    let next = next.trim_matches(|c: char| !c.is_alphanumeric());
                    is(&UNITS, next) || is(&["long"], next)
                };
                while words.next_if(counts).is_some() {}
            } else if word.is_empty() || is(&BREAKS, word) {
                all.push(Vec::new());
            } else {
                all.last_mut().expect("one is there").push(word);
            }
            if raw.ends_with([',', ';', ':', '!', '?', '.', ')']) {
                all.push(Vec::new());
            }
        }
    }
    all.retain(|words| !words.is_empty());
    (all, place)
}

/// "30s", "40-50" before "seconds", "one" before "minute", "16:9", "1080p" and "4k".
fn is_length(word: &str, next: Option<&str>) -> bool {
    let unit_next =
        next.is_some_and(|next| is(&UNITS, next.trim_matches(|c: char| !c.is_alphanumeric())));
    if is(&NUMBERS, word) {
        return unit_next;
    }
    let lower = word.to_lowercase();
    let unit = lower.trim_start_matches(|c: char| c.is_ascii_digit() || "-.:\u{2013}".contains(c));
    if !lower.starts_with(|c: char| c.is_ascii_digit()) {
        return NUMBERS.iter().any(|n| {
            lower
                .strip_prefix(n)
                .and_then(|rest| rest.strip_prefix('-'))
                .is_some_and(|u| is(&UNITS, u))
        });
    }
    match unit {
        "" => unit_next || lower.contains(':'),
        "k" => matches!(lower.as_str(), "4k" | "8k"),
        "p" => true,
        unit => is(&UNITS, unit),
    }
}

/// The name of a file or a site, when `word` is one: "~/Movies/harbor-day.mp4" is "harbor day".
fn place_of(word: &str) -> Option<String> {
    let bare = word.strip_prefix("file://").unwrap_or(word);
    let ending =
        |list: &[&str], part: &str| part.rsplit_once('.').is_some_and(|(_, e)| is(list, e));
    let letters = word.chars().any(char::is_alphabetic);
    let host = bare.split_once("://").map_or(bare, |(_, rest)| rest);
    let host = host.split(['/', '?', '#', ':']).next().unwrap_or_default();
    let last = bare
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    let name = if bare.contains("://")
        || bare.starts_with("www.")
        || (!host.is_empty() && !host.starts_with('.') && ending(&SITE_ENDINGS, host))
    {
        // The longest part of the address: "www.sunny-cafe.com" is about "sunny-cafe".
        let parts = host.rsplit_once('.').map_or(host, |(parts, _)| parts);
        parts
            .split('.')
            .max_by_key(|part| part.len())
            .unwrap_or(host)
    } else if ending(&FILE_ENDINGS, last)
        || (letters
            && (["/", "~/", "./", "../"]
                .iter()
                .any(|start| bare.starts_with(start))))
        || (letters && bare.matches('/').count() > 1)
    {
        last.rsplit_once('.')
            .filter(|(stem, _)| !stem.is_empty())
            .map_or(last, |(stem, _)| stem)
    } else {
        return None;
    };
    Some(cut(&name
        .split(['-', '_', '.', '+', ' '])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()))
}

/// What follows "make a" or "make me a", anywhere in `words`.
fn after_make_a<'a, 'b>(words: &'b [&'a str]) -> Option<&'b [&'a str]> {
    let make = words.iter().position(|word| is(&MAKERS, word))?;
    let mut at = make + 1;
    if words.get(at).is_some_and(|word| is(&["me", "us"], word)) {
        at += 1;
    }
    let rest = words.get(at + 1..).filter(|rest| !rest.is_empty())?;
    is(&ARTICLES[..2], words[at]).then_some(rest)
}

/// `words` without what only asks: "hey", "can you", "I want", "create", "the".
fn without_opener<'a, 'b>(mut words: &'b [&'a str]) -> &'b [&'a str] {
    let mut asking = false;
    while let [word, rest @ ..] = words {
        let next_is = |list: &[&str]| rest.first().is_some_and(|next| is(list, next));
        let asks = is(&ASKERS[..4], word) || (is(&ASKERS, word) && next_is(&["you", "i", "we"]));
        let makes = is(&MAKERS[..PLAIN_MAKERS], word)
            || (is(&MAKERS, word) && (next_is(&ARTICLES) || next_is(&["me", "us"])));
        let opens = asks
            || makes
            || (asking && is(&AFTER_ASKERS, word))
            || is(&GREETINGS, word)
            || is(&ARTICLES, word)
            || is(&["me", "us"], word);
        if !opens {
            break;
        }
        asking |= asks;
        words = rest;
    }
    words
}

/// The name in a few words: "promo for my running club" is "running club promo".
fn name_of(words: &[&str]) -> String {
    let kind = (words.windows(2)).position(|pair| is(&KINDS, pair[0]) && is(&LINKS, pair[1]));
    let Some(kind) = kind else {
        return cut(words);
    };
    let subject = subject_of(&words[kind + 2..]);
    let asks = subject
        .first()
        .is_some_and(|word| is(&["how", "why", "what", "when"], word));
    if subject.is_empty() {
        return cut(&words[..=kind]);
    }
    if !asks {
        for kinds in [&words[..=kind], &words[kind..=kind]] {
            let whole = [subject, kinds].concat();
            if whole.len() <= MAX_WORDS && fits(&whole) {
                return whole.join(" ");
            }
        }
    }
    cut(subject)
}

/// What a video is about, without "my", and without "app called" before a name.
fn subject_of<'a, 'b>(mut words: &'b [&'a str]) -> &'b [&'a str] {
    while let [word, rest @ ..] = words
        && is(&ARTICLES, word)
    {
        words = rest;
    }
    match words {
        [_, called, name @ ..] if is(&["called", "named"], called) => name,
        ["app", name]
            if !is(
                &["launch", "store", "update", "release", "design", "idea"],
                name,
            ) =>
        {
            &words[1..]
        }
        _ => words,
    }
}

fn fits(words: &[&str]) -> bool {
    words.join(" ").chars().count() <= MAX_CHARS
}

/// The first whole words that fit, without a loose end. Only a word too long by itself is cut.
fn cut(words: &[&str]) -> String {
    if words.len() <= MAX_WORDS + 1 && fits(words) {
        return trimmed(words).join(" ");
    }
    let count = (1..=words.len().min(MAX_WORDS))
        .rev()
        .find(|n| fits(&words[..*n]));
    match count {
        Some(count) => trimmed(&words[..count]).join(" "),
        None => words
            .first()
            .map_or(String::new(), |word| word.chars().take(MAX_CHARS).collect()),
    }
}

fn trimmed<'a, 'b>(mut words: &'b [&'a str]) -> &'b [&'a str] {
    while let [rest @ .., last] = words
        && is(&LOOSE_ENDS, last)
    {
        words = rest;
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_video_gets_a_short_name_from_the_request() {
        for (request, name) in [
            (
                "make me a trailer for my app godspeed which is found in ~/Code/learnharness. should be 40-50 seconds long.",
                "Godspeed trailer",
            ),
            (
                "Can you make a 30 second promo for my running club?",
                "Running club promo",
            ),
            (
                "hey, could you please create a birthday video",
                "Birthday video",
            ),
            ("coastline teaser, slow and calm, 46s", "Coastline teaser"),
            (
                "a flight over the coast at dawn, slow, with music",
                "Flight over the coast",
            ),
            (
                "I want a video about how coffee is grown in the mountains",
                "How coffee is grown",
            ),
            (
                "use the clips in ~/Movies/trip and make a travel reel",
                "Travel reel",
            ),
            ("New York in the rain", "New York in the rain"),
            // A name the person gave stays as it is.
            (
                "make a trailer called \"The Long Way Home Again\" for my film",
                "The Long Way Home Again",
            ),
            (
                "make a video named harbor Nights, 20 seconds",
                "harbor Nights",
            ),
            // Only a file or a link: its own name.
            ("~/Movies/harbor-day_final.mp4", "Harbor day final"),
            (
                "make a video from https://www.sunny-cafe.com/menu?x=1",
                "Sunny cafe",
            ),
            ("make me a video", "New video"),
            ("", "New video"),
        ] {
            assert_eq!(short_title(request, None), name, "{request}");
        }
        assert_eq!(short_title("", Some("product promo")), "Product promo");
        for request in [
            "incomprehensibilities notwithstanding counterrevolutionaries everywhere",
            "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz",
        ] {
            let name = short_title(request, None);
            assert!((1..=28).contains(&name.chars().count()), "{name}");
        }
    }
}
