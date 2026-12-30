//! What the last edit did, in the words of the question before it is undone. They come from the
//! video before and after the edit; an edit that fits none of them is counted, never guessed.

use cecil_agent::history::{LastEdit, last_edit};
use cecil_schema::{Document, Layer, LayerRole, LayerType};

use super::*;
use crate::undo_ask::UndoQuestion;

/// Asks the person about undoing the last edit, or says why nothing can be undone.
pub(super) async fn ask(ctx: &mut CommandCtx<'_>) {
    let Some(project_id) = ctx.service.current_project().read() else {
        ctx.fail("No open project to undo.".to_string());
        return;
    };
    match last_edit(ctx.service, &project_id).await {
        Ok(edit) => ctx.tell(LiveEvent::AskUndo {
            project_id,
            question: question_about(edit),
        }),
        Err(err) => ctx.fail(format!("Could not undo: {err}")),
    }
}

fn question_about(edit: LastEdit) -> UndoQuestion {
    let what = edit.documents.and_then(|(old, new)| only_change(old, new));
    let what = what.or_else(|| {
        let count = edit.changes.filter(|count| *count > 1)?;
        Some(format!("the last {count} changes"))
    });
    let plain = UndoQuestion::plain();
    UndoQuestion {
        words: what.map_or(plain.words, |what| format!("Should I undo {what}?")),
        turn_id: edit.turn,
    }
}

/// The one thing that differs between the two versions, or `None` when it is more than one thing
/// or nothing with a name.
fn only_change(mut old: Document, mut new: Document) -> Option<String> {
    let take = |doc: &mut Document| -> Vec<Vec<Layer>> {
        let scenes = doc.scenes.iter_mut();
        scenes.map(|s| std::mem::take(&mut s.layers)).collect()
    };
    let (was, is) = (take(&mut old), take(&mut new));
    // Something beside the layers changed too: the length, the background, the scenes.
    if old != new {
        return None;
    }
    let mut changed = (was.iter().zip(&is)).filter(|(was, is)| was != is);
    let (was, is) = changed.next()?;
    if changed.next().is_some() {
        return None;
    }
    let without = |layers: &[Layer], id: &str| -> Vec<Layer> {
        layers.iter().filter(|l| l.id != id).cloned().collect()
    };
    if is.len() == was.len() + 1 {
        let added = is.iter().find(|l| !was.iter().any(|w| w.id == l.id))?;
        return (without(is, &added.id) == *was).then(|| format!("adding the {}", thing(added)));
    }
    if was.len() == is.len() + 1 {
        let gone = was.iter().find(|l| !is.iter().any(|i| i.id == l.id))?;
        return (without(was, &gone.id) == *is).then(|| format!("removing the {}", thing(gone)));
    }
    if was.len() != is.len() {
        return None;
    }
    let mut pairs = (was.iter().zip(is)).filter(|(was, is)| was != is);
    let (was, is) = pairs.next()?;
    // Two that differ: two layers changed, or they changed places.
    (pairs.next().is_none() && was.id == is.id).then(|| how(was, is))
}

/// How one layer changed. `is` with only some fields put back must be `was`, so nothing else is
/// left out of the question.
fn how(was: &Layer, is: &Layer) -> String {
    let only = |put_back: fn(&mut Layer, &Layer)| {
        let mut back = is.clone();
        put_back(&mut back, was);
        back == *was
    };
    let thing = thing(is);
    let area = |l: &Layer| match l.layer_type {
        LayerType::Text => l.font_size * l.scale_y.abs(),
        _ => l.width * l.height * (l.scale_x * l.scale_y).abs(),
    };
    let moved: fn(&mut Layer, &Layer) = |l, was| (l.x, l.y) = (was.x, was.y);
    let sized: fn(&mut Layer, &Layer) = |l, was| {
        (l.x, l.y, l.width, l.height) = (was.x, was.y, was.width, was.height);
        (l.scale_x, l.scale_y) = (was.scale_x, was.scale_y);
        (l.font_size, l.letter_spacing) = (was.font_size, was.letter_spacing);
    };
    if only(moved) {
        format!("moving the {thing}")
    } else if only(sized) && area(is) > area(was) {
        format!("the bigger {thing}")
    } else if only(sized) && area(is) < area(was) {
        format!("the smaller {thing}")
    } else if only(|l, was| l.fill = was.fill.clone()) {
        format!("the new color of the {thing}")
    } else if only(|l, was| {
        l.text.clone_from(&was.text);
        // The box and the name follow the words.
        l.name.clone_from(&was.name);
        (l.x, l.y, l.width, l.height) = (was.x, was.y, was.width, was.height);
    }) {
        format!("rewriting the {thing}")
    } else if only(|l, was| l.volume = was.volume) {
        let way = if is.volume > was.volume { "up" } else { "down" };
        // A clip has a sound too.
        let heard = if thing == "music" { thing } else { "sound" };
        format!("turning the {heard} {way}")
    } else {
        format!("the change to the {thing}")
    }
}

/// What a person calls this layer.
fn thing(layer: &Layer) -> &'static str {
    let named = |word: &str| layer.name.to_lowercase().contains(word);
    match (layer.layer_type, layer.role) {
        (LayerType::Text, Some(LayerRole::Headline)) => "title",
        (LayerType::Text, Some(LayerRole::Caption)) => "caption",
        (LayerType::Text, _) if named("title") && !named("subtitle") => "title",
        (LayerType::Text, _) if named("caption") => "caption",
        (LayerType::Text, _) => "text",
        (LayerType::Audio, Some(LayerRole::Music)) => "music",
        (LayerType::Audio, _) if crate::lanes::is_music(&layer.name) => "music",
        (LayerType::Audio, _) => "sound",
        (LayerType::Video, _) => "clip",
        (LayerType::Image, _) => "image",
        (LayerType::Camera, _) => "camera",
        (LayerType::Rectangle | LayerType::Ellipse | LayerType::Star | LayerType::Path, _) => {
            "shape"
        }
        (LayerType::Group | LayerType::Component | LayerType::Script, _) => "animation",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cecil_schema::{create_document, create_layer_with_id};

    fn asked(change: impl Fn(&mut Document)) -> String {
        let mut old = create_document();
        let mut title = create_layer_with_id(LayerType::Text, "t");
        title.name = "End title".into();
        let mut song = create_layer_with_id(LayerType::Audio, "m");
        song.role = Some(LayerRole::Music);
        old.scenes[0].layers = vec![title, song];
        let mut new = old.clone();
        change(&mut new);
        let edit = LastEdit {
            turn: Some("T1".into()),
            documents: Some((old, new)),
            changes: Some(3),
        };
        question_about(edit).words
    }

    #[test]
    fn the_question_says_what_the_last_edit_really_did() {
        let layer = |at: usize, change: fn(&mut Layer)| {
            asked(move |doc| change(&mut doc.scenes[0].layers[at]))
        };
        let bigger = layer(0, |l| (l.font_size, l.width) = (l.font_size * 2.0, 900.0));
        assert_eq!(bigger, "Should I undo the bigger title?");
        let words = layer(0, |l| l.text = "Good night".into());
        assert_eq!(words, "Should I undo rewriting the title?");
        assert_eq!(layer(0, |l| l.x += 40.0), "Should I undo moving the title?");
        let quieter = layer(1, |l| l.volume *= 0.5);
        assert_eq!(quieter, "Should I undo turning the music down?");
        // Bigger and see-through: naming only one of them would not be true.
        let both = layer(0, |l| (l.font_size, l.opacity) = (l.font_size * 2.0, 0.5));
        assert_eq!(both, "Should I undo the change to the title?");
        let gone = asked(|doc| drop(doc.scenes[0].layers.remove(0)));
        assert_eq!(gone, "Should I undo removing the title?");
        // More than one thing is counted.
        let more = asked(|doc| {
            doc.scenes[0].layers.remove(0);
            doc.scenes[0].duration += 1.0;
        });
        assert_eq!(more, "Should I undo the last 3 changes?");
    }

    #[test]
    fn an_edit_nothing_is_known_about_gets_a_plain_question() {
        let edit = LastEdit {
            turn: None,
            documents: None,
            changes: None,
        };
        assert_eq!(question_about(edit), UndoQuestion::plain());
    }
}
