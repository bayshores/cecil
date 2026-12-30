//! What a viewer recognizes in a video, read from its document: words, their font and color, how
//! they move, shapes, pictures and clips, programs and effects, and how one shot changes to the
//! next. Two documents are compared by these, never by layer ids. Timing, places on the frame,
//! sound and color grading are left out on purpose: a change to those is no new look.

use cecil_anim::{PROGRAM_EFFECT, flatten_animations, shown_range};
use cecil_schema::{
    Animation, Document, Layer, LayerType, Paint, Scene, SceneMove, TextUnit, color::hex_rgba,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::shapes::{Shape, unmatched};

/// Text colors this close, in any of red, green and blue, look the same.
pub(super) const SAME_COLOR: u8 = 24;
/// Effects that mend a picture and add nothing to it.
const REPAIRS: [&str; 4] = ["sharpen", "deblock", "deband", "edge-fill"];

/// One thing a viewer can tell apart from another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Look {
    Shape(Shape),
    /// A plain color behind everything else.
    Ground([u8; 3]),
    /// A picture or clip, by its file: how it is cut and where it stands does not count.
    Media(String),
    /// Code that draws, by its shape: other numbers in it are the same program.
    Program(String),
    Effect(String),
    /// How words move ("fade", "place letters").
    Motion(String),
    /// How a shot comes in or goes ("fade").
    Entrance(String),
    Transition(String),
    Font(String),
    Color([u8; 3]),
    /// Words on screen, and the font and fill they have there.
    Words {
        text: String,
        font: String,
        fill: Paint,
    },
}

impl Look {
    pub(crate) fn shape(&self) -> Option<&Shape> {
        match self {
            Self::Shape(shape) => Some(shape),
            _ => None,
        }
    }
}

/// Where in the document a look comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Part {
    /// The layer itself: a shape, or a script.
    Layer,
    Words,
    Font,
    Color,
    TextLoop,
    /// The moving picture cecil draws in the layer (`procedural`).
    Backdrop,
    /// One of its animations, by id.
    Animation(String),
    /// What a transition added, by the transition's id in the scene.
    Transition(String),
}

/// A look at its place and time in the video, named for a person.
#[derive(Debug, Clone)]
pub(crate) struct Seen {
    pub look: Look,
    pub scene: String,
    pub layer: String,
    pub part: Part,
    pub name: String,
    pub from: f64,
    pub to: f64,
}

/// The looks a person approved: those of the storyboard's film, and those they kept since.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct FilmLook {
    pub film: Vec<Look>,
    #[serde(default)]
    pub kept: Vec<Look>,
}

impl FilmLook {
    pub(crate) fn of(film: &Document, kept: Vec<Look>) -> Self {
        let mut look = Self {
            film: Vec::new(),
            kept,
        };
        for seen in looks(film) {
            // Two shapes that look the same are two, and one that was approved before is still one.
            if let Look::Shape(shape) = &seen.look {
                let same = |own: &Look| own.shape().is_some_and(|own| own.same(shape));
                if let Some(at) = look.kept.iter().position(same) {
                    look.kept.remove(at);
                }
                look.film.push(seen.look);
            } else if !look.film.contains(&seen.look) {
                look.film.push(seen.look);
            }
        }
        let grounds = film.scenes.iter().filter(|scene| scene.background_enabled);
        for color in grounds.flat_map(|scene| colors(&scene.background)) {
            look.film.push(Look::Ground(color));
        }
        look
    }

    pub(crate) fn all(&self) -> impl Iterator<Item = &Look> {
        self.film.iter().chain(&self.kept)
    }

    /// What `doc` shows that this look does not have.
    pub(crate) fn news(&self, doc: &Document) -> Vec<Seen> {
        let words = self.words();
        let mut news = looks(doc);
        let shown: Vec<&Shape> = news.iter().filter_map(|seen| seen.look.shape()).collect();
        let own: Vec<&Shape> = self.all().filter_map(Look::shape).collect();
        let mut new_shapes = unmatched(&shown, &own, &words).into_iter();
        news.retain(|seen| match seen.look {
            Look::Shape(_) => new_shapes.next().unwrap_or(false),
            _ => !self.has(&seen.look, &words),
        });
        news
    }

    pub(crate) fn keep(&mut self, seen: impl IntoIterator<Item = Seen>) {
        for look in seen.into_iter().map(|seen| seen.look) {
            if look.shape().is_some() || !self.all().any(|own| *own == look) {
                self.kept.push(look);
            }
        }
    }

    /// Every word of it in the order it is shown, so words set in one layer or in several match.
    pub(crate) fn words(&self) -> String {
        let texts = self.all().filter_map(|look| match look {
            Look::Words { text, .. } => Some(text.as_str()),
            _ => None,
        });
        format!(" {} ", texts.collect::<Vec<_>>().join(" "))
    }

    pub(crate) fn has(&self, look: &Look, words: &str) -> bool {
        match look {
            Look::Words { text, .. } => has_words(words, text),
            Look::Color(color) => self
                .all()
                .any(|own| matches!(own, Look::Color(own) if close_colors(own, color, SAME_COLOR))),
            Look::Ground(color) => self.all().any(
                |own| matches!(own, Look::Ground(own) if close_colors(own, color, SAME_COLOR)),
            ),
            other => self.all().any(|own| own == other),
        }
    }
}

pub(super) fn close_colors(a: &[u8; 3], b: &[u8; 3], by: u8) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= by)
}

/// `words` holds `text` as whole words, or as the one or two letters of a word set apart.
pub(super) fn has_words(words: &str, text: &str) -> bool {
    words.contains(&format!(" {text} ")) || (text.chars().count() <= 2 && words.contains(text))
}

pub(super) fn share_words(own: &[String], by: &[String]) -> bool {
    let holds = |a: &str, b: &str| has_words(&format!(" {a} "), b);
    (own.iter()).any(|own| by.iter().any(|by| holds(own, by) || holds(by, own)))
}

/// Words as they are compared: small letters and digits, one space between words.
pub(crate) fn plain(text: &str) -> String {
    let kept: String = (text.chars())
        .filter(|c| !matches!(c, '\'' | '\u{2019}'))
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let words: Vec<&str> = kept.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

/// Words on screen with their box and time.
pub(super) struct Text {
    pub words: String,
    pub area: Area,
    pub time: (f64, f64),
    pub order: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Area {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Area {
    pub(super) fn of(scene: &Scene, layer: &Layer) -> Self {
        let mut area = Self {
            x: layer.x,
            y: layer.y,
            w: layer.width,
            h: layer.height,
        };
        for group in groups_of(scene, layer) {
            (area.x, area.y) = (area.x + group.x, area.y + group.y);
        }
        area
    }

    /// The area both cover, with `self` made larger by `by` on every side.
    pub(super) fn shared(&self, other: &Self, by: f64) -> f64 {
        let across = (self.x + self.w + by).min(other.x + other.w) - (self.x - by).max(other.x);
        let down = (self.y + self.h + by).min(other.y + other.h) - (self.y - by).max(other.y);
        across.max(0.0) * down.max(0.0)
    }
}

/// The groups a layer is in, the nearest first.
fn groups_of<'a>(scene: &'a Scene, layer: &'a Layer) -> impl Iterator<Item = &'a Layer> {
    let group = |layer: &&Layer| {
        let id = layer.parent_id.as_deref()?;
        scene.layers.iter().find(|layer| layer.id == id)
    };
    // As deep as groups go: a broken chain that loops ends too.
    std::iter::successors(group(&layer), move |layer| group(layer)).take(32)
}

/// True for a layer that never shows: hidden, see-through or outside the frame, itself or with its
/// group. What moves or fades may come in, so it counts as shown.
fn unseen(scene: &Scene, layer: &Layer) -> bool {
    let mut still = true;
    for own in std::iter::once(layer).chain(groups_of(scene, layer)) {
        still &= own
            .animations
            .iter()
            .all(|own| matches!(own, Animation::Show(_) | Animation::Hide(_)));
        if !own.visible || (own.opacity <= 0.0 && own.animations.is_empty()) {
            return true;
        }
    }
    let camera = |layer: &Layer| layer.layer_type == LayerType::Camera;
    let frame = Area {
        x: 0.0,
        y: 0.0,
        w: scene.width,
        h: scene.height,
    };
    still
        && layer.rotation == 0.0
        && !scene.layers.iter().any(camera)
        && Area::of(scene, layer).shared(&frame, layer.stroke_width.max(0.0)) <= 0.0
}

/// Everything a viewer recognizes in the video, in the order it is shown.
pub(crate) fn looks(doc: &Document) -> Vec<Seen> {
    let mut found = Vec::new();
    // Another shape of the video shows the same looks again.
    let own = |scene: &&Scene| (scene.variant.as_ref()).is_none_or(|of| of.of == scene.id);
    // A piece no scene uses is not on screen.
    let used = |scene: &&Scene| {
        let holds = |layer: &Layer| layer.component_scene_id.as_deref() == Some(&scene.id);
        !scene.is_component || (doc.scenes.iter()).any(|other| other.layers.iter().any(holds))
    };
    for scene in doc.scenes.iter().filter(own).filter(used) {
        looks_of(scene, &mut found);
    }
    found.sort_by(|a: &Seen, b: &Seen| a.from.total_cmp(&b.from));
    found
}

fn looks_of(scene: &Scene, found: &mut Vec<Seen>) {
    let drawn = |layer: &Layer| {
        !layer.is_mask
            && !matches!(layer.layer_type, LayerType::Audio | LayerType::Camera)
            && !unseen(scene, layer)
    };
    let shown: Vec<(usize, &Layer, (f64, f64))> = (scene.layers.iter().enumerate())
        .filter(|(_, layer)| drawn(layer))
        .filter_map(|(at, layer)| Some((at, layer, shown_range(layer, scene.duration)?)))
        .collect();
    let texts: Vec<Text> = (shown.iter())
        .filter(|(_, layer, _)| layer.layer_type == LayerType::Text)
        .map(|(order, layer, time)| Text {
            words: plain(&layer.text),
            area: Area::of(scene, layer),
            time: *time,
            order: *order,
        })
        .filter(|text| !text.words.is_empty())
        .collect();
    // A move that joins two shots names both. What it adds is part of that change.
    let joins = |change: &&SceneMove| {
        let named = |key: &str| change.settings.get(key).is_some_and(Value::is_string);
        named("from") && named("to")
    };
    let joined: Vec<&SceneMove> = scene.moves.iter().flatten().filter(joins).collect();
    let by_join = |layer: &Layer| {
        (layer.move_ref.as_ref())
            .is_some_and(|own| joined.iter().any(|change| change.id == own.instance))
    };
    for (order, layer, time) in &shown {
        let animations = flatten_animations(&layer.animations, true).unwrap_or_default();
        let mut on = On {
            scene,
            layer,
            time: *time,
            found: &mut *found,
        };
        let mut programs = on.animations(&animations);
        if let Some(drawn) = &layer.procedural {
            programs = true;
            let look = Look::Effect(format!("backdrop {:?}", drawn.preset));
            let name = called(&layer.name).unwrap_or_else(|| "a moving background".into());
            on.add(look, Part::Backdrop, name, *time);
        }
        match layer.layer_type {
            LayerType::Text => on.text(layer),
            LayerType::Script => {
                if let Some(code) = &layer.script {
                    let name = called(&layer.name).unwrap_or_else(|| "a moving drawing".into());
                    let look = Look::Program(cecil_program::shape_id(code));
                    on.add(look, Part::Layer, name, *time);
                }
            }
            _ if by_join(layer) => {}
            LayerType::Image | LayerType::Video => {
                let what = match layer.layer_type {
                    LayerType::Image => "a picture",
                    _ => "a clip",
                };
                let name = described(&layer.name).unwrap_or_else(|| what.into());
                on.add(Look::Media(layer.src.clone()), Part::Layer, name, *time);
            }
            // A program paints over the shape it is on: what is seen is the program.
            _ if programs => {}
            _ => {
                if let Some(shape) = Shape::of(scene, layer, *order, *time, &texts) {
                    if let Some(color) = shape.ground(layer) {
                        let name = format!("a plain {} background", color_word(color));
                        on.add(Look::Ground(color), Part::Layer, name, *time);
                    } else {
                        let name = shape.name(layer);
                        on.add(Look::Shape(shape), Part::Layer, name, *time);
                    }
                }
            }
        }
    }
    for change in joined {
        let prefix = format!("{}.", change.id);
        let own = |layer: &Layer| {
            (layer.move_ref.as_ref()).is_some_and(|own| own.instance == change.id)
                || (layer.animations.iter()).any(|made| made.id().starts_with(&prefix))
        };
        for layer in scene.layers.iter().filter(|layer| own(layer)) {
            let from = change.start.unwrap_or(0.0);
            found.push(Seen {
                look: Look::Transition(change.name.clone()),
                scene: scene.id.clone(),
                layer: layer.id.clone(),
                part: Part::Transition(change.id.clone()),
                name: format!(
                    "a special change between two shots ({})",
                    change.name.replace('-', " ")
                ),
                from,
                to: change.end.unwrap_or(from),
            });
        }
    }
}

/// The layer whose looks are read.
struct On<'a> {
    scene: &'a Scene,
    layer: &'a Layer,
    time: (f64, f64),
    found: &'a mut Vec<Seen>,
}

impl On<'_> {
    fn add(&mut self, look: Look, part: Part, name: String, (from, to): (f64, f64)) {
        self.found.push(Seen {
            look,
            scene: self.scene.id.clone(),
            layer: self.layer.id.clone(),
            part,
            name,
            from,
            to,
        });
    }

    /// The looks of these animations. True when one of them is a program.
    fn animations(&mut self, animations: &[Animation]) -> bool {
        let layer = self.layer;
        let mut programs = false;
        for animation in animations {
            let from = animation.start().max(self.time.0);
            let part = Part::Animation(animation.id().to_string());
            if let Animation::Effect(effect) = animation {
                let time = (from, (effect.start + effect.duration).min(self.time.1));
                let name = called(&effect.name).or_else(|| called(&layer.name));
                if effect.effect == PROGRAM_EFFECT {
                    programs = true;
                    let code = effect.code.as_deref().unwrap_or_default();
                    let name = name.unwrap_or_else(|| "a moving drawing".into());
                    self.add(
                        Look::Program(cecil_program::shape_id(code)),
                        part.clone(),
                        name,
                        time,
                    );
                } else if !cecil_quality::is_grade(&effect.effect)
                    && !REPAIRS.contains(&effect.effect.as_str())
                {
                    let label = cecil_anim::effect_definition(&effect.effect)
                        .map_or(effect.effect.as_str(), |known| known.label.as_str());
                    let name = described(&effect.name)
                        .unwrap_or_else(|| format!("the {} effect", label.to_lowercase()));
                    self.add(
                        Look::Effect(effect.effect.clone()),
                        part.clone(),
                        name,
                        time,
                    );
                }
                continue;
            }
            let time = (from, self.time.1);
            for (way, unit) in ways(animation) {
                match layer.layer_type {
                    LayerType::Text => {
                        let name = motion_name(way, unit);
                        self.add(
                            Look::Motion(format!("{way}{unit}")),
                            part.clone(),
                            name,
                            time,
                        );
                    }
                    LayerType::Image | LayerType::Video
                        if matches!(animation, Animation::In(_) | Animation::Out(_)) =>
                    {
                        let name = format!("a shot that {}", way_words(way));
                        self.add(Look::Entrance(way.to_string()), part.clone(), name, time);
                    }
                    _ => {}
                }
            }
            if let Animation::ChangeText(change) = animation {
                self.words(layer, &change.text, part.clone(), time);
            }
        }
        programs
    }

    fn words(&mut self, layer: &Layer, text: &str, part: Part, time: (f64, f64)) {
        let words = plain(text);
        if words.is_empty() {
            return;
        }
        let look = Look::Words {
            text: words,
            font: layer.font_family.clone(),
            fill: layer.fill.clone(),
        };
        self.add(look, part, format!("the words {}", quoted(text)), time);
    }

    fn text(&mut self, layer: &Layer) {
        if plain(&layer.text).is_empty() {
            return;
        }
        let on = quoted(&layer.text);
        self.words(layer, &layer.text, Part::Words, self.time);
        let ranges = || layer.text_style_ranges.iter().flatten();
        let fonts = ranges().filter_map(|range| range.style.font_family.as_ref());
        for font in std::iter::once(&layer.font_family).chain(fonts) {
            let look = Look::Font(font.to_lowercase());
            self.add(look, Part::Font, "a new font".to_string(), self.time);
        }
        let fills = ranges().filter_map(|range| range.style.fill.as_ref());
        let base = layer.fill_enabled.then_some(&layer.fill);
        for color in base.into_iter().chain(fills).flat_map(colors) {
            let name = format!("{} letters on {on}", color_word(color));
            self.add(Look::Color(color), Part::Color, name, self.time);
        }
        if let Some(turning) = &layer.text_loop {
            let look = Look::Motion(format!("loop {}", turning.style));
            let name = "words that keep moving".to_string();
            self.add(look, Part::TextLoop, name, self.time);
        }
    }
}

/// How a timed animation changes its layer, and by which parts of the words.
fn ways(animation: &Animation) -> Vec<(&'static str, &'static str)> {
    let timed = match animation {
        Animation::In(timed) | Animation::Out(timed) | Animation::Custom(timed) => timed,
        Animation::ChangeText(_) => return vec![("change", "")],
        Animation::Counter(_) => return vec![("count", "")],
        _ => return Vec::new(),
    };
    let unit = match timed.unit.unwrap_or_default() {
        TextUnit::Layer => "",
        TextUnit::Letters => " letters",
        TextUnit::Words => " words",
        TextUnit::Lines => " lines",
    };
    let families = cecil_quality::families_of(Some(&timed.from), Some(&timed.to));
    families.into_iter().map(|way| (way, unit)).collect()
}

fn way_words(way: &str) -> &'static str {
    match way {
        "fade" => "fades",
        "place" => "slides",
        "size" => "grows or shrinks",
        "turn" => "turns",
        "blur" => "goes in or out of a blur",
        "color" => "changes color",
        "reveal" => "is uncovered bit by bit",
        _ => "moves in another way",
    }
}

fn motion_name(way: &str, unit: &str) -> String {
    let how = match way {
        "change" => return "words that turn into other words".into(),
        "count" => return "a number that counts".into(),
        way => way_words(way),
    };
    match unit {
        " letters" => format!("text that {how}, letter by letter"),
        " words" => format!("text that {how}, word by word"),
        " lines" => format!("text that {how}, line by line"),
        _ => format!("text that {how}"),
    }
}

/// `called`, when the name is a whole description: "a light that spreads out".
pub(super) fn described(name: &str) -> Option<String> {
    called(name).filter(|name| !name.starts_with('"'))
}

/// The agent's own name for a thing when it reads as words: "a light that spreads out" as it is,
/// "Spreading light" in quotes. `None` for a code such as `ring_02` or `boardS3`.
fn called(name: &str) -> Option<String> {
    // A layer a storyboard shot made is named after its shot too: "board-S2-a ring of light".
    let made = name.strip_prefix(crate::board_op::BUILT_PREFIX);
    let name = (made.and_then(|own| own.split_once('-'))).map_or(name, |(_, own)| own);
    // cecil names a program nobody named after its layer: "sun program".
    let name = name.strip_suffix(" program").unwrap_or(name);
    let words: Vec<&str> = name.split_whitespace().collect();
    let word = |word: &&str| {
        let mut chars = word.chars();
        let first = chars.next().is_some_and(char::is_alphabetic);
        first && chars.all(|c| (c.is_alphabetic() && !c.is_uppercase()) || matches!(c, '\'' | '-'))
    };
    let length = name.chars().count();
    if !(2..=9).contains(&words.len())
        || length > 60
        || !words.iter().all(word)
        || !words.iter().any(|word| word.chars().count() >= 4)
    {
        return None;
    }
    let small = words.join(" ").to_lowercase();
    let article = matches!(words[0].to_lowercase().as_str(), "a" | "an" | "the");
    Some(if article {
        small
    } else {
        format!("\"{}\"", words.join(" "))
    })
}

fn quoted(text: &str) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = words.chars().take(40).collect();
    let more = if short.len() < words.len() { "..." } else { "" };
    format!("\"{}{more}\"", short.trim_end())
}

pub(crate) fn colors(paint: &Paint) -> Vec<[u8; 3]> {
    let of = |color: &str| hex_rgba(color).map(|[r, g, b, _]| [r, g, b]);
    match paint {
        Paint::Solid(color) => of(color).into_iter().collect(),
        Paint::Gradient(gradient) => (gradient.stops.iter())
            .filter_map(|stop| of(&stop.color))
            .collect(),
    }
}

/// The plain word for a color.
pub(super) fn color_word([r, g, b]: [u8; 3]) -> &'static str {
    let [r, g, b] = [r, g, b].map(|value| f64::from(value) / 255.0);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let (light, spread) = (f64::midpoint(most, least), most - least);
    if light > 0.93 {
        return "white";
    }
    if light < 0.08 {
        return "black";
    }
    if spread < 0.12 {
        return "gray";
    }
    let sixth = if most == r {
        ((g - b) / spread).rem_euclid(6.0)
    } else if most == g {
        (b - r) / spread + 2.0
    } else {
        (r - g) / spread + 4.0
    };
    match (sixth * 60.0) as u32 {
        15..=44 if light < 0.35 => "brown",
        15..=44 => "orange",
        45..=69 => "yellow",
        70..=164 => "green",
        165..=255 => "blue",
        256..=289 => "purple",
        290..=344 => "pink",
        _ => "red",
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const DRAW: &str = "fn effect(uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(uv, 0.5, 1.0); }";

    type Edit = fn(&mut Vec<Value>);

    fn film(layers: &[Value]) -> Document {
        let mut doc = cecil_schema::create_document();
        (doc.scenes[0].width, doc.scenes[0].height) = (1000.0, 1000.0);
        doc.scenes[0].duration = 10.0;
        doc.scenes[0].layers = (layers.iter().enumerate())
            .map(|(at, given)| {
                let kind = LayerType::from_str_name(given["type"].as_str().unwrap()).unwrap();
                let layer = cecil_schema::create_layer_with_id(kind, format!("l{at}"));
                let mut layer = serde_json::to_value(layer).unwrap();
                for (key, value) in given.as_object().unwrap() {
                    layer[key] = value.clone();
                }
                serde_json::from_value(layer).unwrap()
            })
            .collect();
        doc
    }

    fn words(text: &str, more: Value) -> Value {
        let mut layer = json!({ "type": "text", "text": text, "x": 300, "y": 400, "width": 400,
            "height": 100, "fill": "#ffffff" });
        for (key, value) in more.as_object().unwrap() {
            layer[key] = value.clone();
        }
        layer
    }

    fn shape(x: i32, y: i32, width: i32, height: i32) -> Value {
        json!({ "type": "rectangle", "x": x, "y": y, "width": width, "height": height })
    }

    fn moves(from: Value, to: Value) -> Value {
        json!([{ "kind": "in", "id": "a", "name": "In", "start": 0, "duration": 1,
            "easing": "linear", "from": from, "to": to }])
    }

    /// A yellow ring that spreads out, away from all words.
    fn ring() -> Value {
        json!({ "type": "ellipse", "x": 600, "y": 550, "width": 60, "height": 60,
            "fillEnabled": false, "stroke": "#ffd400", "strokeWidth": 6,
            "animations": moves(json!({ "scaleX": 1, "scaleY": 1 }), json!({ "scaleX": 4, "scaleY": 4 })) })
    }

    fn clip(src: &str) -> Value {
        json!({ "type": "video", "src": src, "mediaDuration": 10, "width": 1000, "height": 1000 })
    }

    fn effect(effect: &str, code: Option<&str>) -> Value {
        json!([{ "kind": "effect", "id": "e", "name": "E", "effect": effect, "start": 2,
            "duration": 3, "easing": "linear", "code": code }])
    }

    /// The approved film: words that fade in over a box, words without one, a program, a shot and a
    /// blue circle away from the words for the first half.
    fn approved() -> Vec<Value> {
        vec![
            json!({ "type": "video", "src": "/api/media/a.mp4", "mediaDuration": 10, "width": 1000, "height": 1000 }),
            shape(280, 380, 440, 140),
            words(
                "Open daily",
                json!({ "animations": moves(json!({ "opacity": 0 }), json!({ "opacity": 1 })) }),
            ),
            words("Ring the bell", json!({ "y": 800 })),
            json!({ "type": "ellipse", "x": 0, "y": 0, "width": 50, "height": 50, "animations": effect("program", Some(DRAW)) }),
            json!({ "type": "ellipse", "x": 100, "y": 150, "width": 100, "height": 100, "fill": "#3060ff", "animations": shows(0, 10) }),
        ]
    }

    fn shows(from: i32, to: i32) -> Value {
        json!([{ "kind": "show", "id": "s", "name": "Show", "start": from },
            { "kind": "hide", "id": "h", "name": "Hide", "start": to }])
    }

    fn news(change: impl FnOnce(&mut Vec<Value>)) -> Vec<String> {
        let mut layers = approved();
        let film = |layers: &[Value]| {
            let mut film = film(layers);
            film.scenes[0].duration = 20.0;
            film
        };
        let look = FilmLook::of(&film(&layers), Vec::new());
        change(&mut layers);
        let news = look.news(&film(&layers));
        news.into_iter().map(|seen| seen.name).collect()
    }

    #[test]
    fn what_a_viewer_would_not_call_new_is_not() {
        let same: [(&str, Edit); 18] = [
            ("nothing", |_| {}),
            ("a nudge", |l| l[2]["x"] = json!(320)),
            ("other times", |l| {
                l[2]["animations"][0]["duration"] = json!(0.4)
            }),
            ("a grade", |l| {
                l[0]["animations"] = effect("color-grade", None)
            }),
            ("a sound", |l| {
                l.push(json!({ "type": "audio", "src": "/api/media/b.wav", "mediaDuration": 3 }))
            }),
            ("a color nobody can tell apart", |l| {
                l[2]["fill"] = json!("#f4f4f4")
            }),
            ("other numbers in the program", |l| {
                l[4]["animations"] = effect("program", Some(&DRAW.replace("0.5", "0.7")));
            }),
            ("the words in two layers", |l| {
                l[2]["text"] = json!("Open");
                l.push(words("DAILY!", json!({})));
            }),
            ("a mask by the words", |l| {
                l.push(json!({ "type": "rectangle", "x": 300, "y": 800, "isMask": true }));
            }),
            ("the circle nudged next to the words", |l| {
                (l[5]["x"], l[5]["y"]) = (json!(190), json!(290));
            }),
            ("the circle far away and later", |l| {
                (l[5]["x"], l[5]["y"]) = (json!(850), json!(600));
                l[5]["animations"] = shows(3, 5);
            }),
            ("the circle far away next to words", |l| {
                (l[5]["x"], l[5]["y"]) = (json!(710), json!(810));
            }),
            ("the circle in two parts", |l| {
                l.push(l[5].clone());
                l[5]["animations"] = shows(0, 4);
                l[6]["animations"] = shows(4, 10);
            }),
            ("a shot trimmed, moved and cut in two", |l| {
                (l[0]["mediaDuration"], l[0]["x"]) = (json!(4), json!(-30));
                l.insert(1, clip("/api/media/a.mp4"));
                (l[1]["mediaStart"], l[1]["mediaDuration"]) = (json!(4), json!(5));
            }),
            ("a ring outside the frame", |l| {
                l.push(ring());
                (l[6]["x"], l[6]["animations"]) = (json!(1200), json!([]));
            }),
            ("a ring nobody can see", |l| {
                l.push(ring());
                (l[6]["opacity"], l[6]["animations"]) = (json!(0), json!([]));
            }),
            ("a ring in a hidden group", |l| {
                l.push(ring());
                l[6]["parentId"] = json!("l7");
                l.push(json!({ "type": "group", "visible": false }));
            }),
            ("a plain background in the film's color", |l| {
                l.insert(0, shape(0, 0, 1000, 1000));
                l[0]["fill"] = json!(cecil_schema::create_document().scenes[0].background);
            }),
        ];
        for (what, change) in same {
            assert_eq!(news(change), Vec::<String>::new(), "{what}");
        }
    }

    #[test]
    fn what_a_viewer_would_call_new_is_named_in_plain_words() {
        let new: [(&str, Edit); 15] = [
            ("a yellow ring that grows", |l| l.push(ring())),
            // One circle was approved, not two.
            ("a blue circle", |l| {
                l.push(l[5].clone());
                l[6]["x"] = json!(800);
            }),
            // The same place at another time is another circle.
            ("a blue circle", |l| {
                l[5]["animations"] = shows(0, 3);
                l.push(l[5].clone());
                l[6]["animations"] = shows(12, 15);
            }),
            ("a clip", |l| {
                l.insert(1, clip("/api/media/b.mp4"));
            }),
            ("a picture", |l| {
                l.push(json!({ "type": "image", "src": "/api/media/c.png", "x": 700, "y": 100 }));
            }),
            ("a plain red background", |l| {
                l.insert(0, shape(0, 0, 1000, 1000));
                l[0]["fill"] = json!("#e02020");
            }),
            // The film has a box, but not behind these words.
            ("a box behind the words", |l| {
                l.insert(1, shape(280, 780, 440, 140))
            }),
            ("a line next to the words", |l| {
                l.push(shape(300, 910, 400, 6))
            }),
            ("the words \"Closed\"", |l| {
                l.push(words("Closed", json!({ "x": 0, "y": 100, "width": 90 })))
            }),
            ("a new font", |l| l[2]["fontFamily"] = json!("Oswald")),
            ("yellow letters on \"Open daily\"", |l| {
                l[2]["fill"] = json!("#ffe000")
            }),
            ("text that slides, letter by letter", |l| {
                l[3]["animations"] = moves(json!({ "y": 900 }), json!({ "y": 800 }));
                l[3]["animations"][0]["unit"] = json!("letters");
            }),
            ("a shot that fades", |l| {
                l[0]["animations"] = moves(json!({ "opacity": 0 }), json!({ "opacity": 1 }));
            }),
            ("the glow effect", |l| {
                l[0]["animations"] = effect("glow", None)
            }),
            ("a moving drawing", |l| {
                let other =
                    "fn effect(uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(sin(uv.x)); }";
                l[0]["animations"] = effect("program", Some(other));
            }),
        ];
        for (name, change) in new {
            assert_eq!(news(change), [name]);
        }
    }

    #[test]
    fn a_name_is_taken_only_when_it_reads_as_words() {
        for code in [
            "ring_02",
            "boardS3",
            "Rectangle",
            "GPU pass",
            "light-v2 fx",
            "L3",
        ] {
            assert_eq!(called(code), None, "{code}");
        }
        assert_eq!(
            called("A light that spreads out").unwrap(),
            "a light that spreads out"
        );
        assert_eq!(
            called("board-S2-a ring of light").unwrap(),
            "a ring of light"
        );
        assert_eq!(called("Spreading light").unwrap(), "\"Spreading light\"");
    }
}
