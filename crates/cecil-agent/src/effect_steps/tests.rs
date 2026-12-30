//! Tests of effects: the ones that come with cecil, and one saved, used and changed by an agent.

use serde_json::{Value, json};

use super::{PROGRAMS, ready};
use crate::test_support::{TempWorkspace, create_sample_project, edit_call};
use crate::{AgentService, CallerContext, ToolResponse, ToolVerb};

#[test]
fn effects_that_come_with_cecil_are_whole() {
    for effect in ready() {
        assert_eq!(effect.look.check(), Ok(()), "{}", effect.name);
        for step in &effect.look.steps {
            let code = step["code"].as_str().unwrap_or("fn");
            assert!(!code.starts_with("file:"), "{}: {code}", effect.name);
        }
    }
    for (_, code) in PROGRAMS {
        // Every setting a program is given is one it declares, checked when it is put on a layer.
        assert!(code.contains("fn paint("));
    }
}

async fn manage(svc: &AgentService, project: &str, options: Value) -> ToolResponse {
    let input = json!({ "action": "manage", "id": project, "options": options });
    let caller = CallerContext::for_channel("test");
    let answer = svc.call(ToolVerb::Project, input, caller).await;
    answer.unwrap_or_else(|e| ToolResponse::error("refused", e.to_string()))
}

async fn layers(svc: &AgentService, project: &str) -> Vec<cecil_schema::Layer> {
    let entry = svc.store().get_project(project).await.expect("read");
    entry.expect("project").document.scenes[0].layers.clone()
}

/// The middle pixel of a rendered frame.
async fn middle(svc: &AgentService, project: &str) -> [u8; 3] {
    let input = json!({ "mode": "frame", "t": 1, "width": 320, "project": project });
    let caller = CallerContext::for_channel("test");
    let seen = svc.call(ToolVerb::Look, input, caller).await.expect("look");
    assert!(seen.ok, "{}", seen.text);
    let picture = image::open(seen.data["path"].as_str().expect("path"))
        .expect("a picture")
        .to_rgb8();
    picture
        .get_pixel(picture.width() / 2, picture.height() / 2)
        .0
}

#[test]
fn an_effect_is_saved_used_and_changed() {
    // Rendering runs deep: the body gets a thread with a larger stack than the test default.
    let body = || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        runtime.expect("runtime").block_on(Box::pin(saved_used()));
    };
    let thread = std::thread::Builder::new().stack_size(32 << 20).spawn(body);
    let done = thread.expect("thread").join();
    done.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}

async fn saved_used() {
    let ws = TempWorkspace::new("effect-steps");
    let svc = ws.service();
    let project = create_sample_project(&svc, "Shots").await;
    let steps = json!([
        { "op": "add_layer", "layerType": "rectangle", "name": "sheet", "start": "$clip.start",
          "duration": "$clip.length", "properties": { "x": "$clip.x", "y": "$clip.y",
          "width": "$clip.width", "height": "$clip.height", "fill": "$color" } },
        { "op": "reorder_layer", "layer": "sheet", "above": "$clip" },
        { "op": "add_layer", "layerType": "rectangle", "name": "dot", "properties": { "x": 0, "y": 0, "width": 9, "height": 9 } },
        { "op": "reorder_layer", "layer": "dot", "above": "sheet" },
    ]);
    let color = json!([{ "name": "color", "kind": "color", "say": "Color", "default": "#ff0000" }]);
    let save = |steps: Value, settings: Value| json!({ "resource": "pieces", "action": "save", "name": "Sheet", "steps": steps, "settings": settings });

    // A blank nothing fills is refused, and so is a setting nothing reads.
    let lost = manage(&svc, &project, save(steps.clone(), json!([]))).await;
    assert!(!lost.ok && lost.text.contains("$color"), "{}", lost.text);
    let saved = manage(&svc, &project, save(steps, color)).await;
    assert!(saved.ok, "{}", saved.text);
    let list = json!({ "resource": "pieces", "action": "list" });
    let listed = manage(&svc, &project, list).await.text;
    assert!(
        listed.contains("Sheet (effect)") && listed.contains("Neon outline (effect)"),
        "{listed}"
    );

    let edit = |ops: Value| {
        let input = json!({ "project": project, "ops": ops });
        edit_call(&svc, input)
    };
    let shot = json!([
        { "op": "add_layer", "layerType": "image", "name": "Shot", "properties": { "x": 0, "y": 0, "width": 1280, "height": 720 } },
        { "op": "add_layer", "layerType": "text", "name": "Title", "properties": { "text": "Hi", "x": 10, "y": 10 } },
    ]);
    assert!(edit(shot).await.ok);

    // The only picture is the clip. The look goes right above it, under the title, twice:
    // the second one on top of the first.
    let used = edit(
        json!([{ "op": "use_piece", "piece": "sheet" }, { "op": "use_piece", "piece": "Sheet" }]),
    )
    .await;
    assert!(
        used.ok && used.text.contains("change:\"Sheet\""),
        "{}",
        used.text
    );
    let names = |layers: Vec<cecil_schema::Layer>| -> Vec<String> {
        layers.into_iter().map(|layer| layer.name).collect()
    };
    let now = names(layers(&svc, &project).await);
    let stack = [
        "Shot",
        "Sheet sheet",
        "Sheet dot",
        "Sheet 2 sheet",
        "Sheet 2 dot",
        "Title",
    ];
    assert_eq!(now, stack);
    let red = middle(&svc, &project).await;
    assert!(red[0] > 240 && red[2] < 15, "{red:?}");

    // A changed setting is seen, and the layers stay where they were.
    let changed =
        edit(json!([{ "op": "use_piece", "change": "Sheet 2", "values": { "color": "#0000ff" } }]))
            .await;
    assert!(changed.ok, "{}", changed.text);
    let blue = middle(&svc, &project).await;
    assert!(blue[2] > 240 && blue[0] < 15, "{blue:?}");
    let after = names(layers(&svc, &project).await);
    assert_eq!(after, now);

    // A setting it does not have, and a value it can not take, say what fits.
    let change =
        |values: Value| edit(json!([{ "op": "use_piece", "change": "Sheet", "values": values }]));
    let wrong = change(json!({ "colour": "#ffffff" })).await;
    assert!(
        !wrong.ok && wrong.text.contains("Did you mean color?"),
        "{}",
        wrong.text
    );
    let wrong = change(json!({ "color": "blue" })).await;
    assert!(
        !wrong.ok && wrong.text.contains("#ff3d9a"),
        "{}",
        wrong.text
    );
    // The effect that comes with cecil has one name, so nobody's own hides it.
    let taken =
        json!({ "resource": "pieces", "action": "save", "name": "neon outline", "steps": [] });
    let taken = manage(&svc, &project, taken).await;
    assert!(
        !taken.ok && taken.text.contains("comes with cecil"),
        "{}",
        taken.text
    );
}
