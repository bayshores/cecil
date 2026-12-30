//! Color glyphs drawn as filled outlines (`COLR`), in version 1 with gradients as today's emoji
//! fonts are, written as the SVG cecil draws for any other color glyph.

use std::fmt::Write;

use read_fonts::tables::colr::{CompositeMode, Extend};
use read_fonts::types::{BoundingBox, GlyphId};
use read_fonts::{FontRef, TableProvider};
use skrifa::MetadataProvider;
use skrifa::color::{Brush, ColorPainter, ColorStop, Transform};
use skrifa::instance::{LocationRef, Size};

use crate::TextBox;
use crate::color_font::{ColorGlyphData, ColorGlyphMetrics};
use crate::outline::extract_glyph_outline_unscaled;
use crate::registry::RegisteredFace;

/// Letters of one glyph's SVG: a drawing past this is no letter.
const MAX_SVG: usize = 2 * 1024 * 1024;
/// The palette entry that stands for the text's own color.
const TEXT_COLOR: u16 = 0xFFFF;

impl RegisteredFace {
    /// The color glyph `glyph_id`, `None` when it has only an outline.
    pub(crate) fn color_glyph(
        &self,
        glyph_id: u16,
        ppem: f64,
        metrics: ColorGlyphMetrics,
    ) -> Option<ColorGlyphData> {
        let found = self.color_tables.glyph(glyph_id, ppem, metrics)?;
        if found.area().is_none()
            && let Ok(font) = self.font_ref()
            && let Some(painted) = painted_glyph(&font, glyph_id)
        {
            return Some(painted);
        }
        Some(found)
    }
}

/// `None` when the glyph uses something an SVG has no word for.
fn painted_glyph(font: &FontRef<'_>, glyph_id: u16) -> Option<ColorGlyphData> {
    let glyph = font.color_glyphs().get(GlyphId::from(glyph_id))?;
    let place = LocationRef::default();
    let em = f32::from(font.head().ok()?.units_per_em());
    let boxed = glyph.bounding_box(place, Size::unscaled());
    let area = boxed.unwrap_or(BoundingBox {
        x_min: -em,
        y_min: -em,
        x_max: 2.0 * em,
        y_max: 2.0 * em,
    });
    let mut painter = Painter {
        font,
        colors: palette(font),
        area,
        ink: None,
        moves: vec![Transform::default()],
        defs: String::new(),
        body: String::new(),
        made: 0,
        layers: Vec::new(),
        lost: false,
    };
    glyph.paint(place, &mut painter).ok()?;
    if painter.lost || painter.body.is_empty() {
        return None;
    }
    // Without a box of its own, a glyph is as large as what it fills.
    let area = boxed.or(painter.ink).unwrap_or(area);
    let (x, y) = (area.x_min, -area.y_max);
    let (width, height) = (area.x_max - area.x_min, area.y_max - area.y_min);
    if !(width > 0.0 && height > 0.0) {
        return None;
    }
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{x} {y} {width} {height}\" width=\"{width}\" height=\"{height}\"><defs>{}</defs><g transform=\"scale(1 -1)\">{}</g></svg>",
        painter.defs, painter.body
    );
    Some(ColorGlyphData::Svg {
        document_id: format!("colr:{glyph_id}"),
        svg,
        x: f64::from(x),
        y: f64::from(y),
        width: f64::from(width),
        height: f64::from(height),
    })
}

/// The font's first palette, `[r, g, b, a]`.
fn palette(font: &FontRef<'_>) -> Vec<[u8; 4]> {
    let palettes = font.color_palettes();
    let first = palettes.get(0);
    let colors = first.iter().flat_map(|palette| palette.colors());
    colors.map(|c| [c.red, c.green, c.blue, c.alpha]).collect()
}

/// Writes the SVG while the font's drawing is walked. The outlines go up, as in the font; the
/// whole is turned over once.
struct Painter<'a> {
    font: &'a FontRef<'a>,
    colors: Vec<[u8; 4]>,
    area: BoundingBox<f32>,
    /// The box around the outlines filled so far.
    ink: Option<BoundingBox<f32>>,
    /// The moves in force, each with those before it in it.
    moves: Vec<Transform>,
    defs: String,
    body: String,
    made: usize,
    /// Where in `body` each open layer begins.
    layers: Vec<usize>,
    /// Something could not be written.
    lost: bool,
}

fn matrix(t: Transform) -> String {
    format!(
        "matrix({} {} {} {} {} {})",
        t.xx, t.yx, t.xy, t.yy, t.dx, t.dy
    )
}

impl Painter<'_> {
    fn now(&self) -> Transform {
        self.moves.last().copied().unwrap_or_default()
    }

    fn write(&mut self, defs: bool, text: std::fmt::Arguments<'_>) {
        if self.defs.len() + self.body.len() > MAX_SVG {
            self.lost = true;
            return;
        }
        let place = if defs { &mut self.defs } else { &mut self.body };
        let _ = place.write_fmt(text);
    }

    fn outline(&mut self, glyph: GlyphId) -> String {
        let id = u16::try_from(glyph.to_u32()).unwrap_or_default();
        match extract_glyph_outline_unscaled(self.font, id, LocationRef::default()) {
            Ok(outline) => {
                if let Some(ink) = outline.ink_box {
                    self.reach(ink);
                }
                outline.svg_path
            }
            Err(_) => {
                self.lost = true;
                String::new()
            }
        }
    }

    /// Counts the box of an outline, moved as it is now.
    fn reach(&mut self, ink: TextBox) {
        let now = self.now();
        let (right, top) = (ink.x + ink.width, ink.y + ink.height);
        for (x, y) in [(ink.x, ink.y), (right, ink.y), (right, top), (ink.x, top)] {
            let (x, y) = (x as f32, y as f32);
            let x_now = now.xx * x + now.xy * y + now.dx;
            let y_now = now.yx * x + now.yy * y + now.dy;
            let ink = self.ink.get_or_insert(BoundingBox {
                x_min: x_now,
                y_min: y_now,
                x_max: x_now,
                y_max: y_now,
            });
            ink.x_min = ink.x_min.min(x_now);
            ink.y_min = ink.y_min.min(y_now);
            ink.x_max = ink.x_max.max(x_now);
            ink.y_max = ink.y_max.max(y_now);
        }
    }

    /// `#rrggbb` and how solid it is.
    fn color(&self, index: u16, alpha: f32) -> (String, f32) {
        let own = [0, 0, 0, 255];
        let [r, g, b, a] = match index {
            TEXT_COLOR => own,
            index => self.colors.get(usize::from(index)).copied().unwrap_or(own),
        };
        let solid = (f32::from(a) / 255.0 * alpha).clamp(0.0, 1.0);
        (format!("#{r:02x}{g:02x}{b:02x}"), solid)
    }

    fn gradient(
        &mut self,
        shape: &str,
        name: &str,
        stops: &[ColorStop],
        extend: Extend,
        moved: Option<Transform>,
    ) -> String {
        self.made += 1;
        let id = self.made;
        let spread = match extend {
            Extend::Repeat => "repeat",
            Extend::Reflect => "reflect",
            _ => "pad",
        };
        let moved = moved.map_or(String::new(), |t| {
            format!(" gradientTransform=\"{}\"", matrix(t))
        });
        let mut inside = String::new();
        for stop in stops {
            let (color, solid) = self.color(stop.palette_index, stop.alpha);
            let _ = write!(
                inside,
                "<stop offset=\"{}\" stop-color=\"{color}\" stop-opacity=\"{solid}\"/>",
                stop.offset
            );
        }
        self.write(
            true,
            format_args!(
                "<{name} id=\"p{id}\" gradientUnits=\"userSpaceOnUse\" spreadMethod=\"{spread}\"{moved} {shape}>{inside}</{name}>"
            ),
        );
        format!("fill=\"url(#p{id})\"")
    }

    /// The `fill` of a shape painted with `brush`, itself moved by `moved`.
    fn paint(&mut self, brush: Brush<'_>, moved: Option<Transform>) -> String {
        match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => {
                let (color, solid) = self.color(palette_index, alpha);
                format!("fill=\"{color}\" fill-opacity=\"{solid}\"")
            }
            Brush::LinearGradient {
                p0,
                p1,
                color_stops,
                extend,
            } => {
                let shape = format!(
                    "x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"",
                    p0.x, p0.y, p1.x, p1.y
                );
                self.gradient(&shape, "linearGradient", color_stops, extend, moved)
            }
            Brush::RadialGradient {
                c0,
                r0,
                c1,
                r1,
                color_stops,
                extend,
            } => {
                // From the outer circle's side the same colors run the other way.
                let turned: Vec<ColorStop> = (color_stops.iter().rev())
                    .map(|stop| ColorStop {
                        offset: 1.0 - stop.offset,
                        ..*stop
                    })
                    .collect();
                let ((f, fr), (c, r), stops) = if r1 >= r0 {
                    ((c0, r0), (c1, r1), color_stops)
                } else {
                    ((c1, r1), (c0, r0), turned.as_slice())
                };
                let shape = format!(
                    "cx=\"{}\" cy=\"{}\" r=\"{r}\" fx=\"{}\" fy=\"{}\" fr=\"{fr}\"",
                    c.x, c.y, f.x, f.y
                );
                self.gradient(&shape, "radialGradient", stops, extend, moved)
            }
            Brush::SweepGradient { .. } => {
                self.lost = true;
                String::new()
            }
        }
    }
}

impl ColorPainter for Painter<'_> {
    fn push_transform(&mut self, transform: Transform) {
        self.moves.push(self.now() * transform);
    }

    fn pop_transform(&mut self) {
        self.moves.pop();
    }

    fn push_clip_glyph(&mut self, glyph_id: GlyphId) {
        self.made += 1;
        let (id, path, moved) = (self.made, self.outline(glyph_id), matrix(self.now()));
        self.write(
            true,
            format_args!(
                "<clipPath id=\"p{id}\"><path d=\"{path}\" transform=\"{moved}\"/></clipPath>"
            ),
        );
        self.write(false, format_args!("<g clip-path=\"url(#p{id})\">"));
    }

    fn push_clip_box(&mut self, _: BoundingBox<f32>) {
        // The picture is no larger than the glyph's box.
        self.write(false, format_args!("<g>"));
    }

    fn pop_clip(&mut self) {
        self.write(false, format_args!("</g>"));
    }

    fn fill(&mut self, brush: Brush<'_>) {
        let fill = self.paint(brush, Some(self.now()));
        let area = self.area;
        self.write(
            false,
            format_args!(
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" {fill}/>",
                area.x_min,
                area.y_min,
                area.x_max - area.x_min,
                area.y_max - area.y_min
            ),
        );
    }

    fn fill_glyph(&mut self, glyph_id: GlyphId, moved: Option<Transform>, brush: Brush<'_>) {
        let (path, place) = (self.outline(glyph_id), matrix(self.now()));
        let fill = self.paint(brush, moved);
        self.write(
            false,
            format_args!("<path d=\"{path}\" transform=\"{place}\" {fill}/>"),
        );
    }

    fn push_layer(&mut self, mode: CompositeMode) {
        if mode == CompositeMode::SrcIn {
            // What comes is seen only where the layer has something so far (a flag in its wave).
            let from = self.layers.last().copied().unwrap_or_default();
            let shape = self.body.split_off(from);
            self.made += 1;
            let (id, area) = (self.made, self.area);
            self.write(
                true,
                format_args!(
                    "<mask id=\"p{id}\" style=\"mask-type:alpha\" maskUnits=\"userSpaceOnUse\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\">{shape}</mask>",
                    area.x_min,
                    area.y_min,
                    area.x_max - area.x_min,
                    area.y_max - area.y_min
                ),
            );
            self.write(false, format_args!("<g mask=\"url(#p{id})\">"));
            self.layers.push(self.body.len());
            return;
        }
        let mode = match mode {
            CompositeMode::SrcOver => "normal",
            CompositeMode::Screen => "screen",
            CompositeMode::Overlay => "overlay",
            CompositeMode::Darken => "darken",
            CompositeMode::Lighten => "lighten",
            CompositeMode::ColorDodge => "color-dodge",
            CompositeMode::ColorBurn => "color-burn",
            CompositeMode::HardLight => "hard-light",
            CompositeMode::SoftLight => "soft-light",
            CompositeMode::Difference => "difference",
            CompositeMode::Exclusion => "exclusion",
            CompositeMode::Multiply => "multiply",
            CompositeMode::HslHue => "hue",
            CompositeMode::HslSaturation => "saturation",
            CompositeMode::HslColor => "color",
            CompositeMode::HslLuminosity => "luminosity",
            _ => {
                self.lost = true;
                "normal"
            }
        };
        self.write(
            false,
            format_args!("<g style=\"isolation:isolate;mix-blend-mode:{mode}\">"),
        );
        self.layers.push(self.body.len());
    }

    fn pop_layer(&mut self) {
        self.layers.pop();
        self.write(false, format_args!("</g>"));
    }
}
