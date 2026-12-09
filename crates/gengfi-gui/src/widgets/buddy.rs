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
    Penguin,
    Frog,
    Bunny,
    Fox,
    Panda,
    Octopus,
    Snail,
    Dino,
    Bee,
    /// Imported by the user (see `custom_buddy`, desktop only).
    Custom,
}

impl Buddy {
    pub const ALL: [Buddy; 15] = [
        Buddy::None,
        Buddy::Cat,
        Buddy::Duck,
        Buddy::Slime,
        Buddy::Ghost,
        Buddy::Robot,
        Buddy::Penguin,
        Buddy::Frog,
        Buddy::Bunny,
        Buddy::Fox,
        Buddy::Panda,
        Buddy::Octopus,
        Buddy::Snail,
        Buddy::Dino,
        Buddy::Bee,
    ];

    pub fn label(self) -> &'static str {
        use crate::i18n::tr;
        match self {
            Buddy::None => tr("None"),
            Buddy::Cat => tr("Cat"),
            Buddy::Duck => tr("Duck"),
            Buddy::Slime => tr("Slime"),
            Buddy::Ghost => tr("Ghost"),
            Buddy::Robot => tr("Robot"),
            Buddy::Penguin => tr("Penguin"),
            Buddy::Frog => tr("Frog"),
            Buddy::Bunny => tr("Bunny"),
            Buddy::Fox => tr("Fox"),
            Buddy::Panda => tr("Panda"),
            Buddy::Octopus => tr("Octopus"),
            Buddy::Snail => tr("Snail"),
            Buddy::Dino => tr("Dino"),
            Buddy::Bee => tr("Bee"),
            Buddy::Custom => tr("Imported"),
        }
    }

    /// Two frames, facing left ('.' is empty).
    fn frames(self) -> [&'static [&'static str]; 2] {
        match self {
            Buddy::None | Buddy::Custom => [&[], &[]],
            Buddy::Cat => [CAT_0, CAT_1],
            Buddy::Duck => [DUCK_0, DUCK_1],
            Buddy::Slime => [SLIME_0, SLIME_1],
            Buddy::Ghost => [GHOST_0, GHOST_1],
            Buddy::Robot => [ROBOT_0, ROBOT_1],
            Buddy::Penguin => [PENGUIN_0, PENGUIN_1],
            Buddy::Frog => [FROG_0, FROG_1],
            Buddy::Bunny => [BUNNY_0, BUNNY_1],
            Buddy::Fox => [FOX_0, FOX_1],
            Buddy::Panda => [PANDA_0, PANDA_1],
            Buddy::Octopus => [OCTOPUS_0, OCTOPUS_1],
            Buddy::Snail => [SNAIL_0, SNAIL_1],
            Buddy::Dino => [DINO_0, DINO_1],
            Buddy::Bee => [BEE_0, BEE_1],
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
            Buddy::Penguin => (Color32::from_rgb(0x3A, 0x4A, 0x6B), Color32::from_rgb(0xFF, 0x9F, 0x1C)),
            Buddy::Frog => (Color32::from_rgb(0x6C, 0xC2, 0x4A), Color32::from_rgb(0xFF, 0x7A, 0x90)),
            Buddy::Bunny => (Color32::from_rgb(0xF5, 0xF0, 0xFF), Color32::from_rgb(0xFF, 0x9E, 0xB5)),
            Buddy::Fox => (Color32::from_rgb(0xF2, 0x8C, 0x38), Color32::from_rgb(0xFF, 0xFF, 0xFF)),
            Buddy::Panda => (Color32::from_rgb(0xFF, 0xFF, 0xFF), Color32::from_rgb(0xFF, 0x9E, 0xB5)),
            Buddy::Octopus => (Color32::from_rgb(0xB5, 0x7E, 0xDC), Color32::from_rgb(0xFF, 0xB3, 0xE6)),
            Buddy::Snail => (Color32::from_rgb(0xE8, 0xC6, 0x9A), Color32::from_rgb(0xC9, 0x71, 0x4B)),
            Buddy::Dino => (Color32::from_rgb(0x5D, 0xBB, 0x63), Color32::from_rgb(0xFF, 0x7A, 0x90)),
            Buddy::Bee => (Color32::from_rgb(0xFF, 0xD2, 0x3F), Color32::from_rgb(0xFF, 0xFF, 0xFF)),
            Buddy::None | Buddy::Custom => (Color32::TRANSPARENT, Color32::TRANSPARENT),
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

const PENGUIN_0: &[&str] = &[
    "....oooo....",
    "...obbbbo...",
    "..obwbbbbo..",
    "..oabbbbbo..",
    ".oaawwwbbo..",
    "..owwwwbbbo.",
    "..owwwwbbbo.",
    "..owwwwbbo..",
    "...oooooo...",
    "...aa..aa...",
];
const PENGUIN_1: &[&str] = &[
    "....oooo....",
    "...obbbbo...",
    "..obwbbbbo..",
    "..oabbbbbo..",
    ".oaawwwbbo..",
    "..owwwwbbbo.",
    "..owwwwbbbo.",
    "..owwwwbbo..",
    "...oooooo...",
    "....aa.aa...",
];
const FROG_0: &[&str] = &[
    "..ooo..ooo..",
    ".owwbo.owwbo",
    ".owobo.owobo",
    ".obbbbbbbbbo",
    "obbbbbbbbbbo",
    "oaaaaaabbbbo",
    "obbbbbbbbbbo",
    ".obbbbbbbbo.",
    ".oboo..oobo.",
    ".oo......oo.",
];
const FROG_1: &[&str] = &[
    "..ooo..ooo..",
    ".owwbo.owwbo",
    ".owobo.owobo",
    ".obbbbbbbbbo",
    "obbbbbbbbbbo",
    "oaaaaaabbbbo",
    "obbbbbbbbbbo",
    ".obbbbbbbbo.",
    "..obbooobbo.",
    "...oo..oo...",
];
const BUNNY_0: &[&str] = &[
    "..oo.oo.....",
    ".oao.oao....",
    ".oao.oao....",
    ".obbobbo....",
    "obbbbbbbo...",
    "obobbobbo...",
    "obbbabbbbooo",
    ".obbbbbbbbbo",
    "..obbbbbbbo.",
    "..oo..oo....",
];
const BUNNY_1: &[&str] = &[
    "..oo.oo.....",
    ".oao.oao....",
    ".oao.oao....",
    ".obbobbo....",
    "obbbbbbbo...",
    "obobbobbo...",
    "obbbabbbbooo",
    ".obbbbbbbbbo",
    "..obbbbbbbo.",
    "...oo.oo....",
];
const FOX_0: &[&str] = &[
    ".o...o......",
    "obo.obo.....",
    "obbbbbo.....",
    "oboobbo....o",
    "wwbbbbbo..ob",
    "owwbbbbboobo",
    ".obbbbbbbbwo",
    ".obbbbbbbbo.",
    ".obo..obo...",
    ".oo...oo....",
];
const FOX_1: &[&str] = &[
    ".o...o......",
    "obo.obo.....",
    "obbbbbo.....",
    "oboobbo....o",
    "wwbbbbbo..ob",
    "owwbbbbboobo",
    ".obbbbbbbbwo",
    ".obbbbbbbbo.",
    "..obo.obo...",
    "..oo..oo....",
];
const PANDA_0: &[&str] = &[
    ".oo......oo.",
    ".ooobbbbooo.",
    ".obbbbbbbbo.",
    ".oboobboobo.",
    ".obowbbowbo.",
    ".obbboobbbo.",
    "..obbabbbo..",
    ".oooobboooo.",
    ".oobbbbbboo.",
    "..oo....oo..",
];
const PANDA_1: &[&str] = &[
    ".oo......oo.",
    ".ooobbbbooo.",
    ".obbbbbbbbo.",
    ".oboobboobo.",
    ".obowbbowbo.",
    ".obbboobbbo.",
    "..obbabbbo..",
    ".oooobboooo.",
    ".oobbbbbboo.",
    "...oo..oo...",
];
const OCTOPUS_0: &[&str] = &[
    "....oooo....",
    "...obbbbo...",
    "..obbbbbbo..",
    "..obwbbwbo..",
    "..obobbobo..",
    "..oabbbbao..",
    "..obbbbbbo..",
    ".obobobobo..",
    ".ob.ob.ob.o.",
    ".o..o..o....",
];
const OCTOPUS_1: &[&str] = &[
    "....oooo....",
    "...obbbbo...",
    "..obbbbbbo..",
    "..obwbbwbo..",
    "..obobbobo..",
    "..oabbbbao..",
    "..obbbbbbo..",
    "..obobobobo.",
    "..ob.ob.ob.o",
    "...o..o..o..",
];
const SNAIL_0: &[&str] = &[
    ".o..o.......",
    ".o..o.......",
    ".obbo.oooo..",
    ".obbooaaaao.",
    ".obbboaooao.",
    "..obboaoaao.",
    "..obbboaaao.",
    "..obbbbooooo",
    "..obbbbbbbbo",
    "...oooooooo.",
];
const SNAIL_1: &[&str] = &[
    "o..o........",
    "o..o........",
    ".obbo.oooo..",
    ".obbooaaaao.",
    ".obbboaooao.",
    "..obboaoaao.",
    "..obbboaaao.",
    "..obbbbooooo",
    "..obbbbbbbbo",
    "...oooooooo.",
];
const DINO_0: &[&str] = &[
    ".oooooo.....",
    "obwobbbo....",
    "obbbbbbo....",
    "oaaobbbo....",
    ".ooobbbo...o",
    "...obbbbo.ob",
    "..obbbbbbobo",
    "..obbbbbbbo.",
    "...obo.obo..",
    "...oo..oo...",
];
const DINO_1: &[&str] = &[
    ".oooooo.....",
    "obwobbbo....",
    "obbbbbbo....",
    "oaaobbbo....",
    ".ooobbbo...o",
    "...obbbbo.ob",
    "..obbbbbbobo",
    "..obbbbbbbo.",
    "....obobo...",
    "....oo.oo...",
];
const BEE_0: &[&str] = &[
    "....ww.ww...",
    "...owwowwo..",
    "..oboboboo..",
    ".obwbobobbo.",
    ".obobobobboo",
    ".obbobobbbo.",
    "..oboboboo..",
    "...oooooo...",
    "............",
    "............",
];
const BEE_1: &[&str] = &[
    "............",
    "..owwoowwo..",
    "..oboboboo..",
    ".obwbobobbo.",
    ".obobobobboo",
    ".obbobobbbo.",
    "..oboboboo..",
    "...oooooo...",
    "............",
    "............",
];

const OUTLINE: Color32 = Color32::from_rgb(0x1B, 0x1B, 0x22);

/// Paints `buddy` standing on `foot` (bottom center), walking right while
/// `walking`. `time` is in seconds.
pub fn paint(painter: &Painter, buddy: Buddy, foot: Pos2, walking: bool, time: f64) {
    paint_scaled(painter, buddy, foot, walking, time, 2.0);
}

/// [`paint`] with `px` points per sprite pixel (bigger on phones).
pub fn paint_scaled(painter: &Painter, buddy: Buddy, foot: Pos2, walking: bool, time: f64, px: f32) {
    if matches!(buddy, Buddy::None | Buddy::Custom) {
        return;
    }
    let speed = match buddy {
        Buddy::Slime => 3.0,
        Buddy::Snail => 1.5,
        Buddy::Bee => 12.0,
        _ => 5.0,
    };
    let frame = if walking { ((time * speed) as usize) % 2 } else { 0 };
    let rows = buddy.frames()[frame];
    let (body, detail) = buddy.colors();
    let w = rows.iter().map(|r| r.len()).max().unwrap_or(0) as f32;
    let h = rows.len() as f32;
    let bob = if matches!(buddy, Buddy::Ghost | Buddy::Bee) {
        ((time * 3.0).sin() as f32) * px * 0.75 - px * 1.5
    } else {
        0.0
    };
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
