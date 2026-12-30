//! The step that films the person's app: their message is about an app or a site, and the video
//! has no footage of it. cecil opens the page or the Mac app and films it (shoot.rs), so an agent
//! never has to draw a pretend screen or know beforehand that cecil can film. Ideas come after it
//! and show the app: a small model otherwise animates the app's name.

use std::path::PathBuf;
use std::sync::LazyLock;

use cecil_schema::{Layer, LayerType, Scene};
use cecil_store::{AgentState, FILM_APP, FILM_SITE, MediaRecord};
use regex_lite::Regex;
use serde_json::{Value, json};

use crate::{AgentError, ToolResponse};

/// An address on this Mac: nothing but the person's own page is there.
static LOCAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:https?://)?\b(?:localhost|127\.0\.0\.1)(?::\d+)?(?:/[^\s,;)>\x22']*)?")
        .unwrap()
});
static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:https?://(?:[a-z0-9-]+\.)+[a-z]{2,}|\b(?:[a-z0-9-]+\.)+(?:com|app|io|dev|ai|co|net|org|so|sh|me|edu)\b)(?::\d+)?(?:/[^\s,;)>\x22']*)?").unwrap()
});
/// Places that hold videos, songs and code. A link there is a reference or a file, not the app.
static ELSEWHERE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:youtube|youtu|vimeo|tiktok|instagram|twitter|x|reddit|spotify|soundcloud|pinterest|behance|dribbble|github|gitlab|drive\.google|dropbox)\.").unwrap()
});
/// The words before a link that only shows the style they want.
static STYLE_OF: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:like|as on|style of|inspired by|similar to|reference:?)\s+(?:the\s+)?$")
        .unwrap()
});
static APP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:my|our|this|the)\s+(?:[\w-]+\s+){0,2}(?:apps?|web\s?sites?|sites?|saas|dashboard|landing page)\b",
        r"|\b(?:demo|walkthrough)\s+(?:video\s+)?(?:of|for)\b",
    ))
    .unwrap()
});
/// They want none of it on screen.
static NO_FOOTAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:no|without|avoid|don['\u{2019}]?t|do not|never)\s+(?:[\w-]+\s+){0,2}(?:footage|record\w*|film\w*|screens?|screencasts?)\b").unwrap()
});
/// They bring footage.
static OWN_FOOTAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(?:my|our|these|this|the|attached)\s+(?:[\w-]+\s+){0,2}(?:clips?|footage|recordings?|screencasts?)\b",
        r"|\bI(?:['\u{2019}]ve| have)?\s+(?:already\s+)?(?:filmed|recorded)\b",
    ))
    .unwrap()
});

/// What the message asks to show, when that is an app nobody filmed.
#[derive(Debug, PartialEq)]
enum Shown {
    At(String),
    /// An app with no address given.
    App,
    /// An app on this Mac, by its name.
    Named(String),
}

/// cecil never films itself: a click there could press Allow. The person has to bring that.
const ITSELF: &str = "cecil";

/// The video words that make an app's name before or after them what the video is about: "a Tide
/// trailer", "an ad for Tide". A name alone is not enough, as many are everyday words.
const ABOUT: &str = r"trailers?|teasers?|promos?|ads?|adverts?|commercials?|demos?|walkthroughs?|launch (?:video|film)s?|product (?:video|film)s?";

/// The installed app whose name stands beside a video word.
fn named(words: &str, installed: &[String]) -> Option<String> {
    let about = installed.iter().filter(|name| {
        let name = regex_lite::escape(name);
        let pattern = format!(
            r"(?i)\b{name}(?:\s+app)?\s+(?:{ABOUT})\b|\b(?:{ABOUT})\s+(?:video\s+)?(?:for|of|about)\s+(?:the\s+)?{name}\b"
        );
        Regex::new(&pattern).is_ok_and(|about| about.is_match(words))
    });
    about.max_by_key(|name| name.len()).cloned()
}

/// The apps a person put on this Mac, by name. Apple's own are left out: "Music", "Notes".
fn installed_apps() -> Vec<String> {
    if !cfg!(target_os = "macos") {
        return Vec::new();
    }
    let own = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Applications"));
    [Some(PathBuf::from("/Applications")), own]
        .into_iter()
        .flatten()
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flatten()
        .flatten()
        .filter_map(|entry| {
            Some(
                entry
                    .file_name()
                    .to_str()?
                    .strip_suffix(".app")?
                    .to_string(),
            )
        })
        .filter(|name| name.chars().count() >= 3)
        .collect()
}

/// The app the message asks to show, unless they want no footage.
fn about_app(words: &str, installed: &[String]) -> Option<Shown> {
    if NO_FOOTAGE.is_match(words) {
        return None;
    }
    let trimmed = |text: &str| Shown::At(text.trim_end_matches(['.', '!', '?', ':']).to_string());
    if let Some(found) = LOCAL.find(words) {
        return Some(trimmed(found.as_str()));
    }
    if !APP.is_match(words) {
        return named(words, installed).map(Shown::Named);
    }
    let own = LINK.find_iter(words).find(|link| {
        let before = &words[..link.start()];
        // The end of a mail address is no site.
        !before.ends_with('@') && !ELSEWHERE.is_match(link.as_str()) && !STYLE_OF.is_match(before)
    });
    Some(own.map_or_else(
        || named(words, installed).map_or(Shown::App, Shown::Named),
        |link| trimmed(link.as_str()),
    ))
}

fn asked(state: &AgentState) -> String {
    let asks = crate::brief::load_brief(state).asks;
    let words: Vec<&str> = asks.iter().map(|ask| ask.text.as_str()).collect();
    words.join("\n")
}

/// What cecil has to film for this message.
fn shown(words: &str, installed: &[String]) -> Option<Shown> {
    about_app(words, installed).filter(|_| !OWN_FOOTAGE.is_match(words))
}

/// The person was asked for a recording, or anything else the video lacks.
fn asked_for_material(state: &AgentState) -> bool {
    let items = state.extra.get("needs").map(|needs| &needs["items"]);
    items
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty())
}

/// The step and its call, or None when the message shows no app or the project cannot or need not
/// film one.
pub(crate) fn film_step(
    state: &AgentState,
    files: crate::order::Picture,
) -> Option<(String, Value)> {
    let app = shown(&asked(state), &installed_apps())?;
    // Screenshots can carry a video about "our app". They cannot carry one about an address.
    let stills_do = !matches!(app, Shown::At(_));
    if !files.can_film(stills_do) {
        return None;
    }
    let clips = json!(["<what the first clip shows>", "<the next>"]);
    let film = |options: Value| json!({ "tool": "project", "input": { "action": "record", "options": options } });
    let (step, url) = match app {
        Shown::Named(name) if name.eq_ignore_ascii_case(ITSELF) => {
            return (!asked_for_material(state)).then(|| {
                (
                    "there is no footage of cecil yet, and cecil never films itself: ask the person for a recording".into(),
                    ask_for_recording(),
                )
            });
        }
        Shown::Named(name) => {
            return Some((
                format!("there is no footage of {name} yet: film it, cecil opens the app itself"),
                film(json!({ "step": "shoot", "app": name, "clips": clips })),
            ));
        }
        Shown::At(url) => (
            "there is no footage of the app yet: film it, cecil opens the page itself",
            url,
        ),
        Shown::App => (
            "there is no footage of the app yet: film it, cecil opens it itself (url for one that runs in a browser, app for a Mac app; ask the person when you cannot tell)",
            "<its address, such as http://localhost:3000. For a Mac app send app with its name, and no url>".to_string(),
        ),
    };
    Some((
        step.into(),
        film(json!({ "step": "shoot", "url": url, "clips": clips })),
    ))
}

fn ask_for_recording() -> Value {
    json!({ "tool": "notes", "input": { "action": "needs", "items": [{
        "what": "a screen recording of cecil",
        "why": "The video should show the app itself.",
        "ask": "Do you have a screen recording of someone using cecil?",
        "options": [{ "do": "No, use the website cecil.run", "cost": "You won't see the app in the video.", "recommended": true }],
    }] } })
}

/// How often an agent is sent to film before its ideas are taken without the app: a Mac where
/// filming cannot work must not stop the video.
const SENT_MOST: u64 = 2;
/// Where the agent state counts it.
const SENT: &str = "filmFirst";
pub(crate) const NOT_ON_SCREEN: &str = "does not show the app: put one of its clips in the idea (look {mode:\"source\"} lists them) and let your program work on that clip";

/// The answer an agent gets instead of a sheet of ideas while the app it is about is not filmed.
pub(crate) async fn before_ideas(
    svc: &crate::AgentService,
    project_id: &str,
    state: &AgentState,
) -> Result<Option<ToolResponse>, AgentError> {
    if about_app(&asked(state), &installed_apps()).is_none() {
        return Ok(None);
    }
    if let Some(id) = person_has(svc, project_id, state) {
        let text = format!(
            "Ideas for a video about an app start from the app on screen, and the person still has your question about that ({id}) in cecil. Tell them in one line and end your turn: go on when they answered."
        );
        return Ok(Some(ToolResponse::error("app_not_filmed", text)));
    }
    let sent = state.extra.get(SENT).and_then(Value::as_u64).unwrap_or(0);
    if sent >= SENT_MOST {
        return Ok(None);
    }
    let files = crate::order::ProjectFiles { svc, project_id };
    let Some((step, call)) = film_step(state, &files) else {
        return Ok(None);
    };
    (svc.agent_state())
        .update(project_id, |state| {
            state.extra.insert(SENT.to_string(), json!(sent + 1));
        })
        .await?;
    let text = format!("Ideas for a video about an app start from the app on screen. {step}.");
    let answer = ToolResponse::error("app_not_filmed", text);
    Ok(Some(answer.with_next(crate::brief_save::call_text(&call))))
}

/// The question about filming, or about a recording they may have, that waits for the person.
fn person_has(svc: &crate::AgentService, project_id: &str, state: &AgentState) -> Option<String> {
    let questions = svc.dashboard_state().approvals(Some(project_id));
    let film = questions
        .into_iter()
        .find(|asked| asked.films_by_itself() && asked.status == "pending");
    film.map(|asked| asked.id).or_else(|| {
        let open = crate::needs::open_needs(state);
        let item = open.iter().find(|item| item["status"] != "planned")?;
        item["id"].as_str().map(str::to_string)
    })
}

/// Whether every idea has to show the app: the message is about one, and there is footage.
pub(crate) fn ideas_show_app(
    svc: &crate::AgentService,
    project_id: &str,
    state: &AgentState,
) -> bool {
    about_app(&asked(state), &installed_apps()).is_some()
        && crate::order::product_picture(svc, project_id).is_some()
}

/// A clip or a picture is in the idea's scene.
pub(crate) fn on_screen(scene: &Scene) -> bool {
    let pictured = |layer: &Layer| matches!(layer.layer_type, LayerType::Video | LayerType::Image);
    scene.layers.iter().any(pictured)
}

/// Whether filming can help this project now: no clip in it (with `stills_do`, which also means
/// that the app can be a Mac app, no picture either), and the person neither said no nor still has the question.
pub(crate) fn can_film(svc: &crate::AgentService, project_id: &str, stills_do: bool) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    let dashboard = svc.dashboard_state();
    let settings = dashboard.settings();
    let never = |kind| settings.policy_for(kind) == cecil_schema::ApprovalPolicy::Deny;
    if never(FILM_SITE) && (!stills_do || never(FILM_APP)) {
        return false;
    }
    if dashboard.filming_stopped(project_id) {
        return false;
    }
    let questions = dashboard.approvals(Some(project_id));
    let last = questions
        .iter()
        .filter(|asked| asked.films_by_itself())
        .max_by(|a, b| a.created_at.cmp(&b.created_at));
    if last.is_some_and(|asked| asked.status != "allowed") {
        return false;
    }
    if stills_do {
        return crate::order::product_picture(svc, project_id).is_none();
    }
    let video = |record: &MediaRecord| {
        (record.mime.as_deref()).is_some_and(|mime| mime.starts_with("video/"))
            && cecil_store::media_allowed_in(record, project_id)
    };
    (svc.media().read_all_records()).is_ok_and(|media| !media.iter().any(video))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_nobody_filmed_is_filmed_and_other_videos_are_not() {
        let at = |url: &str| Some(Shown::At(url.to_string()));
        let named = |name: &str| Some(Shown::Named(name.to_string()));
        let installed = ["Harbor", "Harbor Master"].map(String::from);
        for (words, found) in [
            ("make a demo of localhost:3000", at("localhost:3000")),
            (
                "Trailer for http://localhost:5173/app. 20 s",
                at("http://localhost:5173/app"),
            ),
            ("an ad for my app, tidelist.app!", at("tidelist.app")),
            (
                "ad for our site https://tide.example.com/new, like https://youtu.be/abc",
                at("https://tide.example.com/new"),
            ),
            ("an ad for my app like example.com", Some(Shown::App)),
            ("a launch video for my new app", Some(Shown::App)),
            ("promo for our app, mail me@tide.com", Some(Shown::App)),
            ("a demo of my app from my screen recordings", None),
            ("an ad for my app, no footage, only type", None),
            ("demo of localhost:3000, I recorded it already", None),
            ("a skate edit like https://youtube.com/watch?v=1", None),
            ("explain how tides work", None),
            ("make me a harbor trailer", named("Harbor")),
            ("20 s ad for Harbor Master, loud", named("Harbor Master")),
            ("a launch video for my app Tide", Some(Shown::App)),
            ("a film about a harbor at dawn", None),
            ("make me a harbor trailer, no footage", None),
        ] {
            assert_eq!(shown(words, &installed), found, "{words}");
        }
        let own = "a harbor trailer from my recordings";
        assert_eq!(shown(own, &installed), None);
        assert_eq!(about_app(own, &installed), named("Harbor"));
    }
}
