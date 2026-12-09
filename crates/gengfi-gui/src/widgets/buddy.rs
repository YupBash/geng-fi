//! A little pixel companion walking on the seek bar, at the playback position.

use egui::{Color32, Painter, Pos2, Rect, pos2, vec2};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Buddy {
    #[default]
    None,
    Cat,
    Duck,
    Slime,
    Ghost,
    Robot,
}

impl Buddy {
    pub const ALL: [Buddy; 6] = [Buddy::None, Buddy::Cat, Buddy::Duck, Buddy::Slime, Buddy::Ghost, Buddy::Robot];

    pub fn label(self) -> &'static str {
        use crate::i18n::tr;
        match self {
            Buddy::None => tr("None"),
            Buddy::Cat => tr("Cat"),
            Buddy::Duck => tr("Duck"),
            Buddy::Slime => tr("Slime"),
            Buddy::Ghost => tr("Ghost"),
            Buddy::Robot => tr("Robot"),
        }
    }

    /// Two frames, facing left ('.' is empty).
    fn frames(self) -> [&'static [&'static str]; 2] {
        match self {
            Buddy::None => [&[], &[]],
            Buddy::Cat => [CAT_0, CAT_1],
            Buddy::Duck => [DUCK_0, DUCK_1],
            Buddy::Slime => [SLIME_0, SLIME_1],
            Buddy::Ghost => [GHOST_0, GHOST_1],
            Buddy::Robot => [ROBOT_0, ROBOT_1],
        }
    }

    /// Body and detail colors.
    fn colors(self) -> (Color32, Color32) {
        match self {
            Buddy::Cat => (Color32::from_rgb(0xF4, 0xA2, 0x59), Color32::from_rgb(0xFF, 0x9E, 0xB5)),
            Buddy::Duck => (Color32::from_rgb(0xFF, 0xD2, 0x3F), Color32::from_rgb(0xFF, 0x8C, 0x42)),
            Buddy::Slime => (Color32::from_rgb(0x7B, 0xD3, 0x89), Color32::from_rgb(0xB8, 0xF2, 0xC0)),
            Buddy::Ghost => (Color32::from_rgb(0xF2, 0xF2, 0xF7), Color32::from_rgb(0xFF, 0x9E, 0xB5)),
            Buddy::Robot => (Color32::from_rgb(0xA9, 0xB4, 0xC2), Color32::from_rgb(0xFF, 0x5A, 0x5F)),
            Buddy::None => (Color32::TRANSPARENT, Color32::TRANSPARENT),
        }
    }
}

const CAT_0: &[&str] = &[
    "..o.....o...",
    ".obo...obo..",
    ".obbooobbo..",
    ".obwbbbwbo..",
    ".obobbbobo.o",
    ".obbbabbbo.o",
    "..obbbbbbooo",
    "..obbbbbbbo.",
    "..obo..obo..",
    "..oo....oo..",
];
const CAT_1: &[&str] = &[
    "..o.....o...",
    ".obo...obo..",
    ".obbooobbo..",
    ".obwbbbwbo..",
    ".obobbbobo.o",
    ".obbbabbbo.o",
    "..obbbbbbooo",
    "..obbbbbbbo.",
    "...obo.obo..",
    "...oo..oo...",
];
const DUCK_0: &[&str] = &[
    "...ooo......",
    "..obbbo.....",
    "..obwobo....",
    ".ooabbbo....",
    "oaaobbbo..oo",
    ".oo.obbboobo",
    "....obbbbbbo",
    ".....obbbbo.",
    "......oooo..",
    "......a..a..",
];
const DUCK_1: &[&str] = &[
    "...ooo......",
    "..obbbo.....",
    "..obwobo....",
    ".ooabbbo....",
    "oaaobbbo..oo",
    ".oo.obbboobo",
    "....obbbbbbo",
    ".....obbbbo.",
    "......oooo..",
    ".....a....a.",
];
const SLIME_0: &[&str] = &[
    "............",
    "............",
    "....oooo....",
    "..oobbbboo..",
    ".obabbbbbbo.",
    ".obbwbbwbbo.",
    ".obbobbobbo.",
    "obbbbbbbbbbo",
    "obbbbbbbbbbo",
    ".oooooooooo.",
];
const SLIME_1: &[&str] = &[
    "....oooo....",
    "...obbbbo...",
    "..obabbbbo..",
    "..obbbbbbo..",
    "..obwbbwbo..",
    "..obobbobo..",
    ".obbbbbbbbo.",
    ".obbbbbbbbo.",
    ".obbbbbbbbo.",
    "..oooooooo..",
];
const GHOST_0: &[&str] = &[
    "...oooooo...",
    "..obbbbbbo..",
    ".obbbbbbbbo.",
    ".obwobbwobo.",
    ".oboobboobo.",
    ".obbbbbbbbo.",
    ".obabbbbabo.",
    ".obbbbbbbbo.",
    ".obobbobbobo",
    ".oo.oo.oo.o.",
];
const GHOST_1: &[&str] = &[
    "...oooooo...",
    "..obbbbbbo..",
    ".obbbbbbbbo.",
    ".obwobbwobo.",
    ".oboobboobo.",
    ".obbbbbbbbo.",
    ".obabbbbabo.",
    ".obbbbbbbbo.",
    "obbobbobbobo",
    "o.oo.oo.oo..",
];
const ROBOT_0: &[&str] = &[
    ".....a......",
    ".....o......",
    "..oooooooo..",
    "..obbbbbbo..",
    "..obwbbwbo..",
    "..obbbbbbo..",
    "..oooooooo..",
    "..oobaabboo.",
    "...obbbbo...",
    "...oo..oo...",
];
const ROBOT_1: &[&str] = &[
    "......a.....",
    ".....o......",
    "..oooooooo..",
    "..obbbbbbo..",
    "..obwbbwbo..",
    "..obbbbbbo..",
    "..oooooooo..",
    "..oobaabboo.",
    "...obbbbo...",
    "....oo.oo...",
];

const OUTLINE: Color32 = Color32::from_rgb(0x1B, 0x1B, 0x22);

/// Paints `buddy` standing on `foot` (bottom center), walking right while
/// `walking`. `time` is in seconds.
pub fn paint(painter: &Painter, buddy: Buddy, foot: Pos2, walking: bool, time: f64) {
    if buddy == Buddy::None {
        return;
    }
    let px = 2.0;
    let frame = if walking { ((time * if buddy == Buddy::Slime { 3.0 } else { 5.0 }) as usize) % 2 } else { 0 };
    let rows = buddy.frames()[frame];
    let (body, detail) = buddy.colors();
    let w = rows.iter().map(|r| r.len()).max().unwrap_or(0) as f32;
    let h = rows.len() as f32;
    let bob = if buddy == Buddy::Ghost { ((time * 3.0).sin() as f32) * 1.5 - 3.0 } else { 0.0 };
    let origin = pos2((foot.x - w * px / 2.0).round(), (foot.y - h * px + 1.0 + bob).round());
    for (y, row) in rows.iter().enumerate() {
        for (x, c) in row.chars().enumerate() {
            let color = match c {
                'o' => OUTLINE,
                'b' => body,
                'a' => detail,
                'w' => Color32::WHITE,
                _ => continue,
            };
            // Mirrored: the sprites face left, the buddy walks right.
            let fx = w - 1.0 - x as f32;
            let r = Rect::from_min_size(origin + vec2(fx * px, y as f32 * px), vec2(px, px));
            painter.rect_filled(r, 0.0, color);
        }
    }
}
