//! The three characters at work: each with the tool for its job in its hand. The bodies come from
//! `mascot_art`; here are the poses and tools only work needs. Same rule: whole cells only.

use cecil_agent::call_work::Tool;
use cecil_store::usage::UsageApp;

use crate::mascot_art::{
    Bit, Cells, Claude, Codex, Melt, Screen, Shape, Way, agy, claude, codex, lay,
};

/// What a character does in one drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Does {
    Stand,
    /// Standing with its eyes shut.
    Shut,
    Crouch,
    /// One of the two steps of a walk to the right, and the moment between them.
    StepA,
    StepB,
    Pass,
    /// Its tool in hand, in one of three places of the stroke.
    Use(Tool, u8),
    Sit,
}

/// The characters there are drawings of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Who {
    Claude,
    Codex,
    Agy,
}

impl Who {
    pub(crate) fn of(app: UsageApp) -> Option<Self> {
        match app {
            UsageApp::ClaudeCode => Some(Self::Claude),
            UsageApp::Codex => Some(Self::Codex),
            UsageApp::Agy => Some(Self::Agy),
            UsageApp::Other => None,
        }
    }

    /// The color its part of the film is marked in.
    pub(crate) fn color(self) -> u32 {
        match self {
            Self::Claude => 0xd77757,
            Self::Codex => 0x6282e5,
            Self::Agy => 0x5cb87a,
        }
    }

    /// How wide a cell is, in points: Claude is drawn in cells twice as large.
    pub(crate) fn cell(self) -> f32 {
        match self {
            Self::Claude => 4.0,
            Self::Codex | Self::Agy => 2.0,
        }
    }
}

/// A tool's grid, and how far right of and over its rest place it is at `stroke`.
fn tool_grid(tool: Tool, stroke: u8) -> (&'static str, i32, i32) {
    let at = |places: [(i32, i32); 3]| places[usize::from(stroke) % 3];
    match tool {
        Tool::Hammer => {
            let (x, up) = at([(0, 0), (0, 2), (0, 1)]);
            (HAMMER, x, up)
        }
        Tool::Brush => {
            let (x, up) = at([(1, 1), (3, 0), (4, 1)]);
            (BRUSH, x, up)
        }
        Tool::Scissors => (
            if stroke.is_multiple_of(2) {
                CUT_OPEN
            } else {
                CUT_SHUT
            },
            1,
            1,
        ),
        Tool::Magnifier => {
            let (x, up) = at([(2, 0), (4, 0), (3, 0)]);
            (GLASS, x, up)
        }
        Tool::Paper => (SLIP, 3, 0),
        // They sit on the head, not in the hand.
        Tool::Headphones => (PHONES, 0, 0),
    }
}

/// The cells of one drawing; `left` for one that walks to the left.
pub(crate) fn at_work(who: Who, does: Does, left: bool) -> Cells {
    let mirrored = |cells: Cells| -> Cells {
        (cells.into_iter())
            .map(|((up, x), rgb)| ((up, -x - 1), rgb))
            .collect()
    };
    match who {
        // Its screen has letters on it, so it turns its head; the others are mirrored.
        Who::Codex if left => codex_works(does, Way::Left),
        Who::Claude if left => mirrored(claude_works(does)),
        Who::Agy if left => mirrored(agy_works(does)),
        Who::Claude => claude_works(does),
        Who::Codex => codex_works(does, Way::Right),
        Who::Agy => agy_works(does),
    }
}

fn claude_works(does: Does) -> Cells {
    let mut cells = Cells::new();
    match does {
        Does::Stand => return claude(Claude::Stand, None),
        Does::Shut => return claude(Claude::Shut, None),
        Does::Crouch => return claude(Claude::Crouch, None),
        Does::StepA => return claude(Claude::StepA, None),
        Does::StepB => return claude(Claude::StepB, None),
        Does::Pass => return claude(Claude::Turn, None),
        Does::Sit => lay(&mut cells, SIT, -12, 0),
        // Its arms are up at the headphones, so none stick out.
        Does::Use(Tool::Headphones, stroke) => {
            let low = i32::from(stroke % 2);
            lay(&mut cells, if low == 0 { BARE } else { BARE_LOW }, -12, 0);
            lay(&mut cells, PHONES, -9, 5 - low);
        }
        Does::Use(tool, stroke) => {
            let (grid, x, up) = tool_grid(tool, stroke);
            lay(&mut cells, ARM_OUT, -12, 0);
            lay(&mut cells, grid, 3 + x, 3 + up);
        }
    }
    cells
}

/// `grid` in cells twice as large, for the characters drawn in small ones.
fn lay_large(cells: &mut Cells, grid: &str, x: i32, up: i32) {
    let mut small = Cells::new();
    lay(&mut small, grid, 0, 0);
    for ((row, across), rgb) in small {
        for (dy, dx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            cells.insert((up + row * 2 + dy, x + across * 2 + dx), rgb);
        }
    }
}

fn codex_works(does: Does, way: Way) -> Cells {
    let prompt = Screen::Prompt { cursor: true };
    let stands = |stance, screen, way| codex(stance, screen, way);
    match does {
        Does::Stand => stands(Codex::Stand, prompt, Way::Ahead),
        Does::Shut => stands(Codex::Stand, Screen::Shut, Way::Ahead),
        Does::Crouch => stands(Codex::Crouch, prompt, Way::Ahead),
        Does::StepA => stands(Codex::StepA, prompt, way),
        Does::StepB => stands(Codex::StepB, prompt, way),
        Does::Pass => stands(Codex::Stand, prompt, way),
        Does::Sit => stands(Codex::Crouch, Screen::Shut, Way::Ahead),
        Does::Use(Tool::Headphones, stroke) => {
            let low = i32::from(stroke % 2) * 2;
            let stance = if low == 0 {
                Codex::Stand
            } else {
                Codex::Crouch
            };
            let mut cells = stands(stance, prompt, Way::Ahead);
            lay_large(&mut cells, PHONES, -18, 18 - low);
            cells
        }
        Does::Use(tool, stroke) => {
            let mut cells = stands(Codex::WaveIn, prompt, Way::Ahead);
            let (grid, x, up) = tool_grid(tool, stroke);
            lay_large(&mut cells, grid, 11 + x, 6 + up);
            cells
        }
    }
}

fn agy_works(does: Does) -> Cells {
    let own = |melt, bit| agy(Shape::Own, melt, bit);
    match does {
        Does::Stand | Does::Pass => own(Melt::None, Bit::None),
        Does::Shut => own(Melt::None, Bit::Blink),
        Does::Crouch => own(Melt::None, Bit::Low),
        // It has no legs: it leans into its way.
        Does::StepA => own(Melt::None, Bit::LeanLeft),
        Does::StepB => own(Melt::None, Bit::Tall),
        Does::Sit => own(Melt::Sag, Bit::Blink),
        Does::Use(Tool::Headphones, stroke) => {
            let bit = if stroke.is_multiple_of(2) {
                Bit::None
            } else {
                Bit::Low
            };
            let mut cells = own(Melt::None, bit);
            lay_large(&mut cells, PHONES, -18, 12);
            cells
        }
        Does::Use(tool, stroke) => {
            let mut cells = own(Melt::None, Bit::None);
            let (grid, x, up) = tool_grid(tool, stroke);
            lay_large(&mut cells, grid, 9 + x, 6 + up);
            cells
        }
    }
}

/// Claude with an arm out for its tool.
const ARM_OUT: &str = "\
......############......
......#ee######ee#......
......#ee######ee###....
...##################...
...#################....
...###############......
......############......
......############......
......#.#......#.#......
......#.#......#.#......
......#.#......#.#......";

const BARE: &str = "\
......############......
......#ee######ee#......
......#ee######ee#......
......############......
......############......
......############......
......############......
......############......
......#.#......#.#......
......#.#......#.#......
......#.#......#.#......";

const BARE_LOW: &str = "\
......############......
......#ee######ee#......
......#ee######ee#......
......############......
......############......
......############......
......############......
......############......
......#.#......#.#......
......#.#......#.#......";

const SIT: &str = "\
......############......
......#ee######ee#......
......#ee######ee#......
...##################...
...##################...
......############......
......############......
.....###..#..#..###.....";

const HAMMER: &str = "\
..bbbbbbbb.
wwbbbbbbbbb
wwbbbbbbbbb
wwbbbbbbbb.
.....NN....
.....NN....
.....NN....
.....NN....
.....nn....
.....nn....";

const BRUSH: &str = "\
.r.rr.r.
rrrrrrrr
rrrrrrrr
rrrrrrrr
WWWWWWWW
wwwwwwww
..NNNN..
...NN...
...NN...
...nn...
...nn...";

const GLASS: &str = "\
...bbbbb...
..bgggggb..
.bgWWggggb.
.bgWgggggb.
.bgggggggb.
.bgggggggb.
..bgggggb..
...bbbbb...
..nnn......
.nnn.......
nnn........";

const PHONES: &str = "\
....bbbbbbbbbb....
...bbbbbbbbbbbb...
..bb..........bb..
.WWw..........wWW.
WWWw..........wWWW
WWWw..........wWWW
WWWw..........wWWW
.WWw..........wWW.";

const SLIP: &str = "\
WWWWWWWWW
WbbbbbbbW
WWWWWWWWW
WbbbbbWWW
WWWWWWWWW
WbbbbbbbW
WWWWWWWWW
WbbbbWWWW
WWWWWWWWW";

const CUT_OPEN: &str = "\
W.........W
WW.......WW
.WW.....WW.
..WW...WW..
...WW.WW...
....WWW....
....rWr....
..rrr.rrr..
.rr.r.r.rr.
.rr.r.r.rr.
..rrr.rrr..";

const CUT_SHUT: &str = "\
.....W.....
....WWW....
....WWW....
....WWW....
....WWW....
....WWW....
....rWr....
..rrr.rrr..
.rr.r.r.rr.
.rr.r.r.rr.
..rrr.rrr..";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_character_holds_every_tool_in_its_own_drawing() {
        let tools = [
            Tool::Scissors,
            Tool::Brush,
            Tool::Hammer,
            Tool::Headphones,
            Tool::Magnifier,
            Tool::Paper,
        ];
        for who in [Who::Claude, Who::Codex, Who::Agy] {
            let bare = at_work(who, Does::Stand, false);
            let mut seen = vec![bare.clone()];
            for tool in tools {
                let holds = at_work(who, Does::Use(tool, 0), false);
                assert!(
                    !seen.contains(&holds),
                    "{who:?} {tool:?} looks like another"
                );
                // Its feet stay on the ground, whatever it holds.
                assert_eq!(holds.keys().next().map(|(up, _)| *up), Some(0));
                // As high as it is wide, at most: it fits between the pictures and the song.
                let top = holds.keys().map(|(up, _)| up + 1).max().unwrap_or(0);
                assert!(top as f32 * who.cell() <= 76.0, "{who:?} {tool:?}: {top}");
                seen.push(holds);
            }
        }
    }
}
