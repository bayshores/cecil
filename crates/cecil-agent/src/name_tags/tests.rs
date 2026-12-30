use serde_json::json;

use cecil_schema::{LayerPin, LayerType, create_layer, create_scene_with_id};

use super::*;

/// A scene with one 200 x 50 tag for each head path, laid out.
fn laid(heads: &[&dyn Fn(f64) -> [f64; 3]]) -> Vec<LayerPin> {
    let mut scene = create_scene_with_id("s1");
    (scene.width, scene.height) = (1920.0, 1080.0);
    let mut tracks = Vec::new();
    for (n, head) in heads.iter().enumerate() {
        let samples = (0..=40).map(|i| {
            let t = f64::from(i) / 10.0;
            let [x, y, sure] = head(t);
            [t, x, y, 60.0, 80.0, sure]
        });
        let track =
            json!({ "name": format!("person {n}"), "samples": samples.collect::<Vec<_>>() });
        tracks.push(serde_json::from_value(track).expect("track"));
        let mut layer = create_layer(LayerType::Rectangle);
        (layer.width, layer.height) = (200.0, 50.0);
        let pin =
            json!({ "track": format!("person {n}"), "above": true, "path": [[0, 0, 0, 1, 1, 1]] });
        layer.pin = Some(serde_json::from_value(pin).expect("pin"));
        scene.layers.push(layer);
    }
    scene.tracks = Some(tracks);
    lay_scene(&mut scene, None);
    scene.layers.into_iter().filter_map(|l| l.pin).collect()
}

/// The most two tags of the scene reach into each other, in pixels.
fn worst_meeting(pins: &[LayerPin]) -> f64 {
    let mut worst = 0.0_f64;
    for (a, one) in pins.iter().enumerate() {
        for other in &pins[a + 1..] {
            for (p, q) in one.path.iter().zip(&other.path) {
                if p[5].min(q[5]) > 0.3 {
                    let [x, y] = meeting([p[1], p[2]], [200.0, 50.0], [q[1], q[2]], [200.0, 50.0]);
                    worst = worst.max(x.min(y));
                }
            }
        }
    }
    worst
}

#[test]
fn a_tag_sits_over_its_head_and_hides_with_the_person() {
    let pins = laid(&[&|t| [900.0, 500.0, f64::from(u8::from(!(1.5..2.5).contains(&t)))]]);
    let at = |t: f64| pins[0].path[(t * FPS) as usize];
    // The head is 460 to 540 high: the tag's lower edge is just over it.
    let [_, x, y, _, _, sure] = at(0.5);
    assert!(
        (x - 900.0).abs() < 0.2 && (y + 25.0 - 445.0).abs() < 1.0,
        "{x} {y}"
    );
    assert_eq!(
        (sure, at(2.0)[5]),
        (1.0, 0.0),
        "gone while hidden, then back"
    );
    assert_eq!(at(3.5)[5], 1.0);
}

#[test]
fn tags_of_people_who_stand_close_or_cross_never_meet() {
    let still = laid(&[&|_| [800.0, 500.0, 1.0], &|_| [880.0, 505.0, 1.0], &|_| {
        [960.0, 498.0, 1.0]
    }]);
    assert!(worst_meeting(&still) < 1.0, "{}", worst_meeting(&still));
    let crossing = laid(&[&|t| [600.0 + 150.0 * t, 500.0, 1.0], &|t| {
        [1200.0 - 150.0 * t, 510.0, 1.0]
    }]);
    assert!(
        worst_meeting(&crossing) < 1.0,
        "{}",
        worst_meeting(&crossing)
    );
    // A tag glides: no hop from one moment to the next.
    for pin in crossing.iter().chain(&still) {
        for two in pin.path.windows(2) {
            assert!((two[1][2] - two[0][2]).abs() < 4.0, "{two:?}");
        }
    }
}

#[test]
fn a_tag_goes_when_its_clip_is_over() {
    let pins = laid(&[&|_| [900.0, 500.0, 1.0]]);
    let mut layer = create_layer(LayerType::Rectangle);
    layer.pin = Some(pins[0].clone());
    let shown = |t: f64| {
        let mut at = layer.clone();
        cecil_anim::evaluate::apply_pin(&mut at, &layer, t);
        at.opacity
    };
    assert_eq!((shown(0.0), shown(4.1), shown(4.5)), (1.0, 1.0, 0.0));
}

#[test]
fn a_head_at_the_top_of_the_picture_has_its_tag_under_the_chin() {
    let pins = laid(&[&|_| [900.0, 45.0, 1.0]]);
    assert!(pins[0].path[0][2] > 85.0, "{:?}", pins[0].path[0]);
}

#[test]
fn a_tag_comes_back_down_once_there_is_room() {
    // Three stand together at first; then the two others walk away.
    let away = |t: f64| 250.0 * (t - 1.0).clamp(0.0, 3.0);
    let pins = laid(&[
        &|_| [900.0, 500.0, 1.0],
        &|t| [960.0 + away(t), 500.0, 1.0],
        &|t| [840.0 - away(t), 500.0, 1.0],
    ]);
    assert!(worst_meeting(&pins) < 1.0, "{}", worst_meeting(&pins));
    for pin in &pins {
        let last = pin.path.last().expect("a path");
        assert!(
            (last[2] - 420.0).abs() < 2.0,
            "over the head again: {last:?}"
        );
    }
}

#[test]
fn someone_half_out_of_the_picture_has_no_tag() {
    let pins = laid(&[&|t| [1915.0 - 200.0 * t, 500.0, 1.0]]);
    let path = &pins[0].path;
    assert_eq!(path[0][5], 0.0);
    assert_eq!(path[path.len() - 1][5], 1.0);
    let edge = 1920.0 * (1.0 - SAFE) - 100.0;
    assert!(
        path.iter().all(|row| row[1] <= edge + 0.1),
        "all of it shows"
    );
}

#[test]
fn a_tag_made_of_a_group_is_as_wide_as_what_is_in_it() {
    let mut group = create_layer(LayerType::Group);
    (group.width, group.height) = (100.0, 40.0);
    let mut plate = create_layer(LayerType::Rectangle);
    (plate.x, plate.y, plate.parent_id) = (0.0, 0.0, Some(group.id.clone()));
    (plate.width, plate.height) = (100.0, 40.0);
    let mut long = plate.clone();
    (long.id, long.x, long.width) = ("long".into(), 20.0, 280.0);
    let all = [group.clone(), plate, long];
    assert_eq!(drawn(&group, &all, None), [[300.0, 40.0], [100.0, 0.0]]);
}

#[test]
fn tags_last_through_a_scene_of_four_minutes() {
    let mut scene = create_scene_with_id("s1");
    (scene.width, scene.height) = (1920.0, 1080.0);
    let samples: Vec<[f64; 6]> = (0..=240)
        .map(|t| [f64::from(t), 900.0, 500.0, 60.0, 80.0, 1.0])
        .collect();
    let track = json!({ "name": "person 1", "samples": samples });
    scene.tracks = Some(vec![serde_json::from_value(track).expect("track")]);
    let mut layer = create_layer(LayerType::Rectangle);
    let pin = json!({ "track": "person 1", "above": true, "path": [[0, 0, 0, 1, 1, 1]] });
    layer.pin = Some(serde_json::from_value(pin).expect("pin"));
    scene.layers.push(layer);
    lay_scene(&mut scene, None);
    let path = &scene.layers[0].pin.as_ref().expect("pin").path;
    assert!(path.len() <= crate::track_op::MAX_PIN_SAMPLES);
    assert!(
        path[path.len() - 1][0] > 239.9,
        "{:?}",
        path[path.len() - 1]
    );
}
