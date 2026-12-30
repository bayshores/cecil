//! Filled marks drawn from SVG path data on a 24 x 24 grid.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{Div, Hsla, PathBuilder, canvas, div, point, prelude::*, px};

/// One step of a path on the 24 x 24 grid.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stroke {
    Move(f32, f32),
    Line(f32, f32),
    Curve([f32; 6]),
    Close,
}

/// Most marks kept parsed. The app draws far fewer; past it the memory starts over.
const MARKS_MAX: usize = 64;

thread_local! {
    static MARKS: RefCell<HashMap<&'static str, Rc<Vec<Stroke>>>> = RefCell::new(HashMap::new());
}

/// The steps of `d`, parsed the first time and kept.
fn mark_steps(d: &'static str) -> Rc<Vec<Stroke>> {
    MARKS.with(|marks| {
        let mut marks = marks.borrow_mut();
        if marks.len() >= MARKS_MAX && !marks.contains_key(d) {
            marks.clear();
        }
        marks
            .entry(d)
            .or_insert_with(|| Rc::new(parse_mark(d)))
            .clone()
    })
}

fn parse_mark(d: &str) -> Vec<Stroke> {
    use usvg::tiny_skia_path::PathSegment;
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\"><path d=\"{d}\"/></svg>"
    );
    let Ok(tree) = usvg::Tree::from_str(&svg, &usvg::Options::default()) else {
        return Vec::new();
    };
    let mut steps = Vec::new();
    for node in tree.root().children() {
        let usvg::Node::Path(path) = node else {
            continue;
        };
        let mut last = (0.0, 0.0);
        for segment in path.data().segments() {
            match segment {
                PathSegment::MoveTo(p) => {
                    steps.push(Stroke::Move(p.x, p.y));
                    last = (p.x, p.y);
                }
                PathSegment::LineTo(p) => {
                    steps.push(Stroke::Line(p.x, p.y));
                    last = (p.x, p.y);
                }
                PathSegment::QuadTo(c, p) => {
                    // The same curve with two handles.
                    let near = |from: f32, handle: f32| from + (handle - from) * 2.0 / 3.0;
                    steps.push(Stroke::Curve([
                        near(last.0, c.x),
                        near(last.1, c.y),
                        near(p.x, c.x),
                        near(p.y, c.y),
                        p.x,
                        p.y,
                    ]));
                    last = (p.x, p.y);
                }
                PathSegment::CubicTo(a, b, p) => {
                    steps.push(Stroke::Curve([a.x, a.y, b.x, b.y, p.x, p.y]));
                    last = (p.x, p.y);
                }
                PathSegment::Close => steps.push(Stroke::Close),
            }
        }
    }
    steps
}

/// A filled mark from SVG path data on a 24 x 24 grid, drawn `side` px big in `color`.
pub fn path_mark(d: &'static str, side: f32, color: Hsla) -> Div {
    let steps = mark_steps(d);
    div().size(px(side)).flex_shrink_0().child(
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let scale = side / 24.0;
                let at = |x: f32, y: f32| {
                    point(
                        bounds.origin.x + px(x * scale),
                        bounds.origin.y + px(y * scale),
                    )
                };
                let mut path = PathBuilder::fill();
                for step in steps.iter() {
                    match *step {
                        Stroke::Move(x, y) => path.move_to(at(x, y)),
                        Stroke::Line(x, y) => path.line_to(at(x, y)),
                        Stroke::Curve([ax, ay, bx, by, x, y]) => {
                            path.cubic_bezier_to(at(x, y), at(ax, ay), at(bx, by));
                        }
                        Stroke::Close => path.close(),
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            },
        )
        .size_full(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_is_read_once_from_path_data() {
        let play = "M7 4 L20 12 L7 20 Z";
        let steps = mark_steps(play);
        assert_eq!(steps[0], Stroke::Move(7.0, 4.0));
        assert_eq!(steps.last(), Some(&Stroke::Close));
        assert!(Rc::ptr_eq(&steps, &mark_steps(play)));
    }
}
