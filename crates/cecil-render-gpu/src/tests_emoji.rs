//! Emoji of today's fonts: filled outlines with gradients.

use cecil_schema::{Paint, StrokeAlign};
use cecil_text::registry::{FontRegistrationMetadata, FontRegistry};
use cecil_text::{FontSpec, TextLayoutInput, layout_text};
use tiny_skia::{Pixmap, Transform};

use crate::raster_cache::draw_glyph_slice;

/// `text` at 100 px, drawn `zoom` times as large.
fn drawn(text: &str, zoom: f32) -> Pixmap {
    let mut fonts = FontRegistry::new();
    let file = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/test-fixtures/fonts/noto-color-emoji-subset.ttf"
    );
    let family = Some("Emoji".to_string());
    let named = FontRegistrationMetadata {
        family: family.clone(),
        ..Default::default()
    };
    fonts.register_file(file, named).expect("the test font");
    let input = TextLayoutInput {
        text: text.to_string(),
        font: FontSpec {
            family: "Emoji".to_string(),
            ..Default::default()
        },
        font_size: 100.0,
        ..Default::default()
    };
    let glyphs = layout_text(&input, &fonts).unwrap().lines[0].glyphs.clone();
    assert_eq!(glyphs.len(), 1, "{text} is one picture");
    assert!(!glyphs[0].missing, "{text} is no box");
    let side = (140.0 * zoom) as u32;
    let mut picture = Pixmap::new(side, side).unwrap();
    let none = Paint::solid("#000000");
    let (align, w) = (StrokeAlign::Center, side as f32);
    let place = Transform::from_translate(5.0 - glyphs[0].x as f32, 115.0 - glyphs[0].y as f32)
        .post_scale(zoom, zoom);
    draw_glyph_slice(
        &mut picture,
        &glyphs,
        &none,
        true,
        &none,
        0.0,
        align,
        &[],
        w,
        w,
        (0.0, 0.0),
        place,
    );
    picture
}

/// How many pixels `is` holds for, of `[r, g, b, a]`.
fn count(picture: &Pixmap, is: impl Fn([u8; 4]) -> bool) -> usize {
    let pixels = picture.pixels().iter();
    pixels
        .filter(|p| is([p.red(), p.green(), p.blue(), p.alpha()]))
        .count()
}

#[test]
fn emoji_with_gradients_are_drawn_in_their_colors_and_stay_sharp() {
    let thumb = drawn("\u{1F44D}", 1.0);
    let yellow = count(&thumb, |[r, g, b, _]| r > 200 && g > 140 && b < 110);
    assert!(yellow > 3000, "a yellow hand: {yellow}");

    // The flag's stripes are cut to its wave by a mask.
    let flag = drawn("\u{1F1F0}\u{1F1ED}", 1.0);
    let blue = count(&flag, |[r, g, b, a]| a > 200 && b > 90 && r < 80 && g < 90);
    let red = count(&flag, |[r, g, b, a]| a > 200 && r > 170 && g < 80 && b < 90);
    let clear = count(&flag, |[_, _, _, a]| a == 0);
    assert!(blue > 800 && red > 800, "blue {blue}, red {red}");
    assert!(clear > 6000, "nothing around the flag: {clear}");

    // Eight times as large, its edge is still about one pixel wide.
    let large = drawn("\u{1F44D}", 8.0);
    let edge = count(&large, |[_, _, _, a]| a > 0 && a < 255);
    let small = count(&thumb, |[_, _, _, a]| a > 0 && a < 255);
    assert!(edge < small * 12, "edge {edge}, small {small}");
}
