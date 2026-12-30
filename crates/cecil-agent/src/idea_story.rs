//! An idea for a video with room for a story is that story: how it starts, what turns, how it
//! ends. Its sketch is a rough cut of all three, so the person picks a video, never one effect.
//! A short video (a logo sting) and one without a brief keep the sketch of a single moment.

use cecil_render_gpu::ffmpeg_pipe::RgbaFrameBuffer;
use cecil_schema::{Document, Scene};
use cecil_store::AgentState;
use serde_json::{Value, json};

use crate::explore::frame_change;

/// Videos from this length on have room for a story.
const ROOM_SECONDS: f64 = 15.0;
/// How long a sketched story plays.
pub(crate) const SECONDS: f64 = 10.0;
/// How much the part of the frame that changes most has to change (0 to 1) for another picture.
const ANOTHER: f32 = 0.1;

/// Each part of a story and what the agent writes there.
const PARTS: [(&str, &str); 3] = [
    ("start", "<what we see first, and what someone wants>"),
    ("middle", "<what happens because of it, and what changes>"),
    (
        "end",
        "<what they have at the end: for a product, what it made or did for them, on screen>",
    ),
];

/// What a list without stories is answered with.
pub(crate) const ASK: &str = "These say what an effect does, and the person picks a video. Tell each idea as a small story: start, middle, end, one short sentence each, that a friend could follow. For a product, the end shows what it made or did for someone.";
/// How the drawn ideas are sketched.
pub(crate) const HOW: &str = "Sketch each as a rough cut of 10 s: a shot for its start, one for its middle, one for its end, with real footage or things you draw. An effect carries one shot into the next; it is never the idea.";

/// The ops to fill in for one sketch.
pub(crate) fn ops_slots() -> Value {
    json!([
        "<the shot of the start, about 0 to 3 s>",
        "<the shots of the middle, about 3 to 7 s>",
        "<the shot of the end, about 7 to 10 s>",
    ])
}

/// Whether the ideas for this video are stories. Without `doc`, by the brief alone.
pub(crate) fn wanted(state: &AgentState, doc: Option<&Document>) -> bool {
    let asked = || state.brief.as_ref()?["length"]["seconds"].as_f64();
    let seconds = doc.map_or_else(
        || asked().unwrap_or(f64::INFINITY),
        |doc| crate::ideas_stop::seconds(state, doc),
    );
    crate::order::brief_saved(state) && seconds >= ROOM_SECONDS
}

/// The listed idea with its three parts, taken from `said` or left as slots to fill.
pub(crate) fn with_parts(mut idea: Value, said: &Value) -> Value {
    for (part, slot) in PARTS {
        idea[part] = json!(told(said, part).unwrap_or(slot));
    }
    idea
}

fn told<'a>(idea: &'a Value, part: &str) -> Option<&'a str> {
    let words = idea[part].as_str()?.trim();
    (!words.is_empty() && !words.starts_with('<')).then_some(words)
}

/// Whether every listed idea says its three parts.
pub(crate) fn all_told(ideas: &[Value]) -> bool {
    (ideas.iter()).all(|idea| PARTS.iter().all(|(part, _)| told(idea, part).is_some()))
}

/// The ops of a sketch, with a scene long enough for the whole story.
pub(crate) fn with_room(scene: &Scene, ops: &[Value]) -> Vec<Value> {
    let longer = json!({ "op": "update_scene", "properties": { "duration": SECONDS } });
    let longer = (scene.duration < SECONDS).then_some(longer);
    longer.into_iter().chain(ops.iter().cloned()).collect()
}

/// Why a sketch is no story yet: it shows fewer pictures than a story has parts.
pub(crate) fn untold(frames: &[RgbaFrameBuffer]) -> Option<String> {
    let mut pictures: Vec<&RgbaFrameBuffer> = Vec::new();
    for frame in frames {
        if (pictures.iter()).all(|seen| frame_change(seen, frame) >= ANOTHER) {
            pictures.push(frame);
        }
    }
    (pictures.len() < PARTS.len()).then(|| {
        format!(
            "no story yet: {} in {SECONDS} s. Give its start, middle and end a shot each, one after the other",
            crate::viewer::plural(pictures.len(), "picture")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_story_needs_its_three_parts_in_words_and_in_pictures() {
        let told = json!({ "start": "A bell hangs still", "middle": "It rings", "end": "The town is awake" });
        assert!(all_told(std::slice::from_ref(&told)));
        let half = with_parts(json!({ "name": "bell" }), &json!({ "start": "A bell" }));
        assert_eq!(half["start"], "A bell");
        assert!(
            !all_told(&[told, half]),
            "a slot left as it was says nothing"
        );

        let gray =
            |value: u8| RgbaFrameBuffer::new(64, 36, vec![value; 64 * 36 * 4]).expect("a frame");
        let effect = untold(&[gray(0), gray(4), gray(200), gray(200), gray(1)]);
        assert!(effect.is_some_and(|why| why.contains("2 pictures")));
        assert_eq!(untold(&[gray(0), gray(90), gray(90), gray(200)]), None);

        let scene = |seconds: f64| -> Scene {
            Scene {
                duration: seconds,
                ..cecil_schema::create_document().scenes.remove(0)
            }
        };
        let ops = [json!({ "op": "add_layer" })];
        assert_eq!(
            with_room(&scene(5.0), &ops)[0]["properties"]["duration"],
            SECONDS
        );
        assert_eq!(with_room(&scene(40.0), &ops), ops);
    }
}
