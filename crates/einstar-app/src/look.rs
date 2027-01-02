//! What the interface kit draws with: our own icons and colours for them, the small marks it
//! draws in code, its typefaces and its English words. SolidCraft's artwork is not used here.

use std::f32::consts::PI;
use std::sync::Arc;

use egui::{pos2, vec2, Color32, FontDefinitions, FontFamily, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Ui};
use solidcraft_ui_kit::icons::{self, glyphs, IconData, IconSet};
use solidcraft_ui_kit::type_face::{sans_families, semibold, BOLD_FAMILY, MEDIUM_FAMILY, SEMIBOLD_FAMILY, SYMBOL_FALLBACK};
use solidcraft_ui_kit::window_chrome::Caption;
use solidcraft_ui_text::Catalog;

use crate::compass;

// Icons are drawn on a square of 64. Their colours stand for these roles: `L` for lines, `A`,
// `B` and `C` for faces from light to dark, `X`, `Y` and `Z` for what the icon is about, `O`
// for a hole.
const ROLES: &[&str] = &["line", "ink", "guide", "gap", "passive-1", "passive-2", "passive-3", "active-1", "active-2", "active-3"];
const ROLE_HEX: &[&str] = &["#010101", "#020202", "#030303", "#ffffff", "#0a0a0a", "#0b0b0b", "#0c0c0c", "#1a1a1a", "#1b1b1b", "#1c1c1c"];
const LIGHT: &[[u8; 3]] =
    &[[58, 66, 80], [58, 66, 80], [120, 132, 148], [255, 255, 255], [226, 231, 238], [190, 200, 212], [146, 160, 178], [170, 212, 248], [66, 146, 222], [30, 106, 180]];
const DARK: &[[u8; 3]] =
    &[[216, 222, 233], [34, 38, 46], [128, 140, 158], [30, 34, 42], [150, 164, 186], [112, 126, 150], [82, 95, 118], [110, 180, 235], [80, 152, 220], [58, 122, 192]];

const ACCENTS: &[&str] = &["warm", "go", "danger"];
type Ramp = &'static [(usize, [u8; 3], [u8; 3])];
const RAMPS: &[Ramp] = &[
    &[(7, [255, 214, 140], [255, 205, 120]), (8, [240, 160, 40], [245, 170, 70]), (9, [190, 110, 10], [205, 130, 40])],
    &[(7, [168, 224, 180], [140, 214, 160]), (8, [66, 168, 100], [82, 180, 112]), (9, [36, 124, 68], [52, 140, 84])],
    &[(7, [250, 180, 170], [250, 160, 150]), (8, [220, 80, 70], [228, 96, 86]), (9, [170, 44, 40], [184, 62, 56])],
];

/// Drawn for this program. `$` is a line, `%` a heavy one.
const MASTERS: &[(&str, &str)] = &[
    ("placeholder", "<path d='M12 12L52 12L52 52L12 52Z' $/>"),
    // A frame with a line passing over it.
    ("scan", "<path d='M8 20L8 8L20 8M44 8L56 8L56 20M56 44L56 56L44 56M20 56L8 56L8 44' %/><path d='M32 14L48 23L48 41L32 50L16 41L16 23Z' fill='A'/><path d='M32 32L48 23L48 41L32 50Z' fill='B'/><path d='M4 32L60 32' stroke='Y' stroke-width='5'/>"),
    ("pause", "<path d='M14 10L27 10L27 54L14 54Z' fill='Y'/><path d='M37 10L50 10L50 54L37 54Z' fill='Y'/>"),
    ("lamp", "<circle cx='32' cy='32' r='12' fill='Y'/><path d='M32 4L32 12M32 52L32 60M4 32L12 32M52 32L60 32M12 12L18 18M46 46L52 52M52 12L46 18M18 46L12 52' stroke='Y' stroke-width='5'/>"),
    ("target", "<circle cx='32' cy='32' r='21' $/><circle cx='32' cy='32' r='8' fill='Y'/><path d='M32 3L32 17M32 47L32 61M3 32L17 32M47 32L61 32' %/>"),
    ("stop", "<path d='M14 14L50 14L50 50L14 50Z' fill='Y'/>"),
    ("add", "<path d='M8 26L34 26L34 56L8 56Z' fill='B'/><path d='M20 8L46 8L46 38L20 38Z' fill='A'/><path d='M50 40L50 60M40 50L60 50' stroke='Z' stroke-width='6'/>"),
    ("fresh", "<path d='M12 6L38 6L52 20L52 58L12 58Z' fill='A'/><path d='M38 6L52 20L38 20Z' fill='C'/><path d='M32 27L32 49M21 38L43 38' stroke='Z' stroke-width='6'/>"),
    ("back", "<path d='M14 20A22 22 0 1 1 10 36' %/><path d='M8 6L14 24L30 18Z' fill='L'/><path d='M32 20L32 34L42 40' stroke='Y' stroke-width='5'/>"),
    ("refine", "<path d='M6 48C16 28 24 60 34 40C42 24 50 44 58 30' stroke='C' stroke-width='5'/><path d='M6 34C20 22 44 22 58 14' stroke='Y' stroke-width='6'/><path d='M48 44L51 51L58 54L51 57L48 64L45 57L38 54L45 51Z' fill='X'/>"),
    ("cut", "<circle cx='17' cy='48' r='8' $/><circle cx='47' cy='48' r='8' $/><path d='M22 41L44 6M42 41L20 6' stroke='Y' stroke-width='6'/>"),
    // The flag at the end of the way.
    ("finish", "<path d='M14 5L14 60' %/><path d='M14 8L56 8L46 23L56 38L14 38Z' fill='A'/><path d='M23 22L30 29L41 16' stroke='Y' stroke-width='5'/>"),
    // A sheet with lines that are ticked.
    ("report", "<path d='M10 6L54 6L54 58L10 58Z' fill='A'/><path d='M17 20L21 24L28 15M17 39L21 43L28 34' stroke='Y' stroke-width='5'/><path d='M34 20L47 20M34 39L47 39' stroke='I' stroke-width='5'/>"),
    // A body of triangles.
    ("box", "<path d='M32 6L56 20L56 46L32 59L8 46L8 20ZM32 32L32 59M8 20L32 32L56 20' stroke='Y' stroke-width='3.5'/>"),
    ("mesh", "<path d='M32 6L56 20L56 46L32 59L8 46L8 20Z' fill='B'/><path d='M32 6L56 20L32 32L8 20Z' fill='A'/><path d='M32 6L56 20L56 46L32 59L8 46L8 20ZM32 6L32 59M8 20L32 32L56 20M8 46L32 32L56 46' stroke='Y' stroke-width='3.5'/>"),
    // A brush over a surface.
    // No lid and small holes, no lid, and closed all round.
    ("type_open", "<path d='M8 20L32 32L32 59L8 46Z' fill='A'/><path d='M56 20L32 32L32 59L56 46Z' fill='B'/><path d='M32 6L56 20L32 32L8 20Z' fill='O' stroke='Y' stroke-width='3.5'/><circle cx='17' cy='33' r='4' fill='O'/><circle cx='25' cy='47' r='4' fill='O'/><circle cx='45' cy='40' r='4' fill='O'/>"),
    ("type_cleaned", "<path d='M8 20L32 32L32 59L8 46Z' fill='A'/><path d='M56 20L32 32L32 59L56 46Z' fill='B'/><path d='M32 6L56 20L32 32L8 20Z' fill='O' stroke='Y' stroke-width='3.5'/>"),
    ("type_watertight", "<path d='M8 20L32 32L32 59L8 46Z' fill='A'/><path d='M56 20L32 32L32 59L56 46Z' fill='B'/><path d='M32 6L56 20L32 32L8 20Z' fill='Y'/>"),
    // A nozzle over what it makes, and that with a tick.
    ("dfm", "<path d='M16 2L48 2L48 12L36 25L28 25L16 12Z' fill='Y'/><path d='M12 30L52 30L52 54L12 54Z' fill='B'/><path d='M12 38L52 38M12 46L52 46' stroke='A' stroke-width='3.5'/><path d='M4 58L60 58' stroke='A' stroke-width='5'/>"),
    ("dfm_check", "<path d='M8 26L48 26L48 50L8 50Z' fill='B'/><path d='M8 34L48 34M8 42L48 42' stroke='A' stroke-width='3.5'/><path d='M4 56L60 56' stroke='A' stroke-width='5'/><path d='M26 20L38 32L60 6' stroke='Y' stroke-width='7'/>"),
    ("edit", "<path d='M4 50L20 38L60 46L44 60Z' fill='B'/><path d='M12 48C18 40 30 40 34 48C28 54 18 54 12 48Z' fill='Y'/><path d='M24 34L48 4L58 12L32 40Z' fill='A'/><path d='M24 34L32 40L22 46Z' fill='Z'/>"),
    ("undo", "<path d='M12 24L38 24C60 24 60 52 38 52L22 52' %/><path d='M24 8L6 24L24 40Z' fill='L'/>"),
    ("redo", "<path d='M52 24L26 24C4 24 4 52 26 52L42 52' %/><path d='M40 8L58 24L40 40Z' fill='L'/>"),
    ("measure", "<path d='M6 24L58 24L58 46L6 46Z' fill='A'/><path d='M14 24L14 34M23 24L23 31M32 24L32 34M41 24L41 31M50 24L50 34' stroke='I' stroke-width='4'/><path d='M10 12L54 12' stroke='Y' stroke-width='4'/><path d='M14 5L4 12L14 19ZM50 5L60 12L50 19Z' fill='Y'/>"),
    ("folder", "<path d='M6 14L26 14L32 21L58 21L58 52L6 52Z' fill='B'/><path d='M6 28L58 28L58 54L6 54Z' fill='A'/>"),
    ("project", "<path d='M14 6L38 6L52 20L52 58L14 58Z' fill='A'/><path d='M38 6L38 20L52 20Z' fill='B'/><path d='M33 26L44 32L44 45L33 51L22 45L22 32Z' fill='C'/>"),
    ("open", "<path d='M6 12L26 12L32 19L52 19L52 30L6 30Z' fill='C'/><path d='M14 28L62 28L52 54L4 54Z' fill='X'/>"),
    ("save", "<path d='M8 8L48 8L56 16L56 56L8 56Z' fill='B'/><path d='M18 8L44 8L44 24L18 24Z' fill='A'/><path d='M16 34L48 34L48 56L16 56Z' fill='A'/><path d='M22 42L42 42M22 49L42 49' stroke='Y' stroke-width='4'/>"),
    ("export", "<path d='M8 30L8 56L56 56L56 30' %/><path d='M32 44L32 16' stroke='Y' stroke-width='7'/><path d='M18 22L32 4L46 22Z' fill='Y'/>"),
    // A body with its sizes, and an arrow into it.
    ("cad", "<path d='M8 24L28 14L48 24L48 46L28 56L8 46Z' fill='A'/><path d='M28 34L48 24L48 46L28 56Z' fill='B'/><path d='M8 24L28 34L28 56' $/><path d='M58 6L40 24' stroke='Y' stroke-width='6'/><path d='M34 14L34 30L50 30Z' fill='Y'/>"),
    // A parcel, open at the top.
    ("pack", "<path d='M6 24L32 36L32 60L6 48Z' fill='A'/><path d='M32 36L58 24L58 48L32 60Z' fill='B'/><path d='M6 24L32 12L58 24L32 36Z' fill='Y'/><path d='M19 30L19 42' $/>"),
    ("home", "<path d='M6 32L32 8L58 32' %/><path d='M14 32L32 16L50 32L50 56L38 56L38 40L26 40L26 56L14 56Z' fill='L'/>"),
    ("fit", "<path d='M8 22L8 8L22 8M42 8L56 8L56 22M56 42L56 56L42 56M22 56L8 56L8 42' %/><path d='M20 20L44 20L44 44L20 44Z' fill='L'/>"),
    ("eye", "<path d='M4 32C16 10 48 10 60 32C48 54 16 54 4 32Z' %/><circle cx='32' cy='32' r='9' fill='L'/>"),
    ("handheld", "<path d='M8 14L56 14L56 34L8 34Z' %/><circle cx='19' cy='24' r='5' fill='L'/><circle cx='45' cy='24' r='5' fill='L'/><path d='M32 34L32 58' stroke='L' stroke-width='10'/>"),
    ("colours", "<path d='M8 10L24 10L24 54L8 54Z' fill='P'/><path d='M24 10L40 10L40 54L24 54Z' fill='Q'/><path d='M40 10L56 10L56 54L40 54Z' fill='R'/>"),
    ("camera", "<path d='M6 18L20 18L25 10L39 10L44 18L58 18L58 52L6 52Z' fill='B'/><circle cx='32' cy='34' r='12' fill='I'/><circle cx='32' cy='34' r='7' fill='Y'/>"),
    ("sliders", "<path d='M6 18L58 18M6 46L58 46' $/><circle cx='22' cy='18' r='8' fill='Y'/><circle cx='42' cy='46' r='8' fill='Y'/>"),
    ("web", "<circle cx='32' cy='32' r='25' $/><path d='M7 32L57 32M32 7C16 20 16 44 32 57M32 7C48 20 48 44 32 57' $/>"),
    ("keys", "<path d='M6 16L58 16L58 48L6 48Z' %/><path d='M15 26L18 26M26 26L29 26M37 26L40 26M47 26L50 26M20 38L44 38' %/>"),
    ("settings", "<path d='M6 18L58 18M6 46L58 46' %/><circle cx='22' cy='18' r='8' fill='L'/><circle cx='42' cy='46' r='8' fill='L'/>"),
    ("help", "<circle cx='32' cy='32' r='26' $/><path d='M23 25C23 13 41 13 41 25C41 33 32 32 32 40' %/><circle cx='32' cy='48' r='3.5' fill='L'/>"),
    // Three axes, and the cap of a 3D mouse on its foot.
    ("axes", "<path d='M28 38L28 12M28 38L50 50M28 38L10 50' %/><path d='M19 16L28 3L37 16ZM44 56L60 56L52 42ZM8 42L0 56L16 56Z' fill='L'/>"),
    ("phone", "<path d='M16 5L48 5L48 59L16 59Z' $/><path d='M27 50L37 50' %/>"),
    ("puck", "<path d='M14 24C14 14 50 14 50 24L46 40L18 40Z' fill='B'/><path d='M14 22C14 12 50 12 50 22C50 32 14 32 14 22Z' fill='A'/><path d='M8 46L56 46L60 56L4 56Z' fill='L'/>"),
    ("close", "<path d='M14 14L50 50M50 14L14 50' %/>"),
    ("panel_dock_left", "<path d='M8 12L24 12L24 52L8 52Z' fill='Y'/><path d='M8 12L56 12L56 52L8 52Z' $/>"),
    ("panel_dock_right", "<path d='M40 12L56 12L56 52L40 52Z' fill='Y'/><path d='M8 12L56 12L56 52L8 52Z' $/>"),
    ("panel_dock_bottom", "<path d='M8 38L56 38L56 52L8 52Z' fill='Y'/><path d='M8 12L56 12L56 52L8 52Z' $/>"),
    ("panel_float", "<path d='M8 12L56 12L56 52L8 52Z' $/><path d='M22 22L44 22L44 42L22 42Z' fill='Y'/>"),
    ("panel_popout", "<path d='M34 12L10 12L10 54L52 54L52 30' $/><path d='M30 34L54 10M38 10L54 10L54 26' stroke='Y' stroke-width='5'/>"),
    ("panel_reset_height", "<path d='M10 8L54 8M10 56L54 56' %/><path d='M32 16L32 48M24 24L32 16L40 24M24 40L32 48L40 40' stroke='Y' stroke-width='5'/>"),
    ("list", "<path d='M10 16L54 16M10 32L54 32M10 48L54 48' %/>"),
    ("plus", "<path d='M32 10L32 54M10 32L54 32' %/>"),
    // Someone speaks, and a small star for what it can do.
    ("assistant", "<path d='M8 12L56 12L56 46L30 46L18 58L18 46L8 46Z' fill='A'/><path d='M32 17L35 26L44 29L35 32L32 41L29 32L20 29L29 26Z' fill='Y'/>"),
    ("send", "<path d='M32 54L32 12M14 30L32 12L50 30' %/>"),
    ("shield", "<path d='M32 6L54 14L54 32C54 46 44 54 32 59C20 54 10 46 10 32L10 14Z' $/><path d='M32 20L32 36' stroke='Y' stroke-width='6'/><circle cx='32' cy='45' r='3.5' fill='Y'/>"),
    ("dots", "<circle cx='12' cy='32' r='5' fill='L'/><circle cx='32' cy='32' r='5' fill='L'/><circle cx='52' cy='32' r='5' fill='L'/>"),
    ("chevron", "<path d='M14 24L32 42L50 24' %/>"),
    ("chevron_right", "<path d='M24 14L42 32L24 50' %/>"),
    ("points", "<circle cx='14' cy='18' r='5' fill='Y'/><circle cx='32' cy='10' r='5' fill='Y'/><circle cx='50' cy='20' r='5' fill='Y'/><circle cx='24' cy='32' r='5' fill='Y'/><circle cx='42' cy='36' r='5' fill='Y'/><circle cx='12' cy='46' r='5' fill='Y'/><circle cx='32' cy='54' r='5' fill='Y'/><circle cx='52' cy='50' r='5' fill='Y'/>"),
    ("gaps", "<path d='M6 20L32 6L58 20L58 46L32 58L6 46Z' fill='A'/><circle cx='32' cy='32' r='14' fill='O'/><circle cx='32' cy='32' r='14' stroke='Y' stroke-width='5' stroke-dasharray='8 6'/>"),
    // A sticker and a tag.
    ("markers", "<circle cx='22' cy='22' r='16' fill='L'/><circle cx='22' cy='22' r='8' fill='I'/><path d='M34 34L60 34L60 60L34 60Z' fill='Y'/><path d='M41 41L53 41L53 53L41 53Z' fill='I'/>"),
    // Something that stands on a flat place.
    ("table", "<path d='M2 42L32 28L62 42L32 56Z' fill='Y'/><path d='M22 16L32 11L42 16L42 36L32 42L22 36Z' fill='A'/><path d='M32 21L42 16L42 36L32 42Z' fill='B'/>"),
    // A body with a plane through it.
    ("section", "<path d='M14 18L32 8L50 18L50 46L32 56L14 46Z' fill='A'/><path d='M32 28L50 18L50 46L32 56Z' fill='B'/><path d='M4 34L32 22L60 34L32 46Z' fill='Y'/>"),
    // The shapes that are laid through a scan.
    ("plane", "<path d='M4 38L36 18L60 30L28 50Z' fill='A'/><path d='M32 34L32 12' stroke='Y' stroke-width='5'/><path d='M24 18L32 4L40 18Z' fill='Y'/>"),
    ("cylinder", "<path d='M14 16L50 16L50 48C50 60 14 60 14 48Z' fill='A'/><path d='M14 16C14 4 50 4 50 16C50 28 14 28 14 16Z' fill='Y'/>"),
    ("sphere", "<circle cx='32' cy='32' r='25' fill='A'/><path d='M7 32C7 44 57 44 57 32' stroke='Y' stroke-width='5'/>"),
    ("cone", "<path d='M32 4L54 46C54 60 10 60 10 46Z' fill='A'/><path d='M10 46C10 36 54 36 54 46C54 58 10 58 10 46Z' fill='Y'/>"),
    // The other shapes one cuts with, as light as the lasso.
    // A box without perspective.
    ("parallel", "<path d='M8 24L40 24L40 56L8 56Z' fill='A'/><path d='M8 24L24 8L56 8L40 24Z' fill='B'/><path d='M40 24L56 8L56 40L40 56Z' fill='Y'/>"),
    ("rectangle", "<path d='M8 14L56 14L56 50L8 50Z' $/><path d='M2 8L14 8L14 20L2 20ZM50 44L62 44L62 56L50 56Z' fill='Y'/>"),
    ("circle", "<circle cx='32' cy='32' r='24' $/><circle cx='32' cy='32' r='6' fill='Y'/>"),
    ("polygon", "<path d='M12 48L18 14L52 22L46 52Z' $/><path d='M6 42L18 42L18 54L6 54ZM12 8L24 8L24 20L12 20ZM46 16L58 16L58 28L46 28ZM40 46L52 46L52 58L40 58Z' fill='Y'/>"),
    ("inside", "<path d='M6 18L6 6L18 6M46 6L58 6L58 18M58 46L58 58L46 58M18 58L6 58L6 46' $/><circle cx='32' cy='32' r='14' fill='Y'/>"),
    ("lasso", "<path d='M10 26C10 6 54 6 54 26C54 44 30 48 20 40' $/><path d='M14 36L26 42L18 58Z' fill='Y'/>"),
    ("area", "<path d='M6 40L32 24L58 40L32 56Z' fill='Y'/><path d='M6 26L32 10L58 26L32 42Z' fill='A'/>"),
    // A cross on the floor, and a body over it.
    ("centre", "<path d='M4 50L60 50M32 38L32 62' stroke='Y' stroke-width='5'/><path d='M18 10L32 4L46 10L46 28L32 35L18 28Z' fill='A'/><path d='M32 17L46 10L46 28L32 35Z' fill='B'/>"),
    // Arrows four ways.
    ("move", "<path d='M32 12L32 52M12 32L52 32' stroke='Y' stroke-width='6'/><path d='M32 2L41 15L23 15ZM32 62L41 49L23 49ZM2 32L15 23L15 41ZM62 32L49 23L49 41Z' fill='L'/>"),
    ("square", "<path d='M8 56L8 8M8 56L58 56' stroke='Y' stroke-width='5'/><path d='M16 24L50 24L50 48L16 48Z' fill='A'/><path d='M34 24L50 24L50 48L34 48Z' fill='B'/>"),
    ("reset", "<path d='M14 20A22 22 0 1 1 10 36' %/><path d='M8 6L14 24L30 18Z' fill='L'/><circle cx='32' cy='32' r='6' fill='Y'/>"),
    ("piece", "<path d='M6 20L26 10L40 18L40 42L22 52L6 42Z' fill='A'/><path d='M46 42L56 37L62 42L62 54L52 59L46 54Z' fill='Y'/>"),
    // A surface that closes over a place.
    ("fill", "<path d='M6 36C18 22 46 22 58 36L58 54L6 54Z' fill='A'/><path d='M20 29C27 25 37 25 44 29L44 54L20 54Z' fill='Y'/>"),
    ("bridge", "<path d='M6 12L22 12L22 52L6 52Z' fill='B'/><path d='M42 12L58 12L58 52L42 52Z' fill='B'/><path d='M22 25L42 25L42 39L22 39Z' fill='Y'/>"),
    // One side of a body each, and what stands behind it.
    ("top", "<path d='M8 20L32 32L32 59L8 46Z' fill='A'/><path d='M56 20L32 32L32 59L56 46Z' fill='B'/><path d='M32 6L56 20L32 32L8 20Z' fill='Y'/>"),
    ("front", "<path d='M8 20L32 32L32 59L8 46Z' fill='Y'/><path d='M56 20L32 32L32 59L56 46Z' fill='B'/><path d='M32 6L56 20L32 32L8 20Z' fill='A'/>"),
    ("side", "<path d='M8 20L32 32L32 59L8 46Z' fill='B'/><path d='M56 20L32 32L32 59L56 46Z' fill='Y'/><path d='M32 6L56 20L32 32L8 20Z' fill='A'/>"),
    ("plain", "<path d='M8 20L32 32L32 59L8 46Z' fill='B'/><path d='M56 20L32 32L32 59L56 46Z' fill='C'/><path d='M32 6L56 20L32 32L8 20Z' fill='A'/>"),
    // One side of a thing is there, of the other only the outline.
    ("missing", "<path d='M6 20L32 8L32 58L6 46Z' fill='A'/><path d='M38 10L46 14M52 17L58 20L58 27M58 35L58 42M58 47L50 51M43 54L36 57' stroke='Y' stroke-width='5'/>"),
    ("grid", "<path d='M8 8L56 8L56 56L8 56ZM24 8L24 56M40 8L40 56M8 24L56 24M8 40L56 40' stroke='L' stroke-width='4'/>"),
    ("backdrop", "<circle cx='32' cy='32' r='24' %/><path d='M32 8A24 24 0 0 1 32 56Z' fill='L'/>"),
    // From the scanner to what it sees.
    ("reach", "<path d='M4 16L16 16L16 48L4 48Z' fill='A'/><path d='M52 6L60 6L60 58L52 58Z' fill='B'/><path d='M24 32L44 32' stroke='Y' stroke-width='5'/><path d='M28 22L18 32L28 42ZM40 22L50 32L40 42Z' fill='Y'/>"),
    ("print", "<path d='M16 6L48 6L48 22L16 22Z' fill='A'/><path d='M6 22L58 22L58 46L6 46Z' fill='B'/><path d='M16 38L48 38L48 58L16 58Z' fill='Y'/>"),
    // The sheet with the dots to calibrate with.
    ("board", "<path d='M8 8L56 8L56 56L8 56Z' fill='A'/><circle cx='20' cy='20' r='4' fill='I'/><circle cx='32' cy='20' r='4' fill='I'/><circle cx='44' cy='20' r='4' fill='I'/><circle cx='20' cy='32' r='4' fill='I'/><circle cx='32' cy='32' r='6' fill='Y'/><circle cx='44' cy='32' r='4' fill='I'/><circle cx='20' cy='44' r='4' fill='I'/><circle cx='32' cy='44' r='4' fill='I'/><circle cx='44' cy='44' r='4' fill='I'/>"),
    // A rough line over a smooth one; a large triangle; the same one divided.
    ("smooth", "<path d='M6 24L14 12L22 26L30 10L38 26L46 12L58 24' stroke='C' stroke-width='5'/><path d='M6 46C22 34 42 34 58 46' stroke='Y' stroke-width='7'/>"),
    ("fewer", "<path d='M32 6L60 56L4 56Z' fill='A'/><path d='M32 6L60 56L4 56Z' stroke='Y' stroke-width='4'/>"),
    ("more", "<path d='M32 6L60 56L4 56Z' fill='A'/><path d='M32 6L60 56L4 56ZM18 31L46 31L32 56Z' stroke='Y' stroke-width='4'/>"),
    // A dent pressed flat; a needle on a surface; triangles of one size.
    ("flatten", "<path d='M6 40L58 40L58 54L6 54Z' fill='A'/><path d='M6 38L58 38' stroke='Y' stroke-width='7'/><path d='M32 6L32 20' stroke='L' stroke-width='6'/><path d='M22 18L32 30L42 18Z' fill='L'/>"),
    ("spikes", "<path d='M6 46L58 46L58 56L6 56Z' fill='A'/><path d='M25 46L32 6L39 46Z' fill='Y'/>"),
    ("even", "<path d='M8 32L20 12L44 12L56 32L44 52L20 52Z' fill='A'/><path d='M8 32L20 12L44 12L56 32L44 52L20 52ZM8 32L56 32M20 12L44 52M44 12L20 52' stroke='Y' stroke-width='4'/>"),
    // A surface with a second side; a body with a room in it; an arrow round an edge.
    ("repair_all", "<path d='M6 20L32 6L58 20L58 46L32 58L6 46Z' fill='A'/><path d='M18 33L28 43L47 22' stroke='Y' stroke-width='7'/>"),
    ("sharpen", "<path d='M8 56L8 30C8 16 16 8 30 8L56 8' %/><path d='M8 30L8 8L30 8' stroke='Y' stroke-width='6'/>"),
    ("thicken", "<path d='M6 26C20 12 44 12 58 26L58 44C44 30 20 30 6 44Z' fill='A'/><path d='M6 26C20 12 44 12 58 26' stroke='Y' stroke-width='6'/>"),
    ("hollow", "<path d='M8 8L56 8L56 56L8 56Z' fill='A'/><path d='M20 20L44 20L44 44L20 44Z' fill='O'/><path d='M20 20L44 20L44 44L20 44Z' stroke='Y' stroke-width='4'/>"),
    ("turn_over", "<path d='M6 36L58 36L50 56L14 56Z' fill='A'/><path d='M14 28C18 8 46 8 50 24' %/><path d='M42 20L60 20L51 34Z' fill='L'/>"),
    // A surface that an arrow moves; a small body and a large one; bits that go; a body and its parts.
    ("push", "<path d='M6 46C20 34 44 34 58 46L58 58L6 58Z' fill='A'/><path d='M32 38L32 18' stroke='Y' stroke-width='7'/><path d='M20 20L32 4L44 20Z' fill='Y'/>"),
    ("scale", "<path d='M6 6L58 6L58 58L6 58Z' $/><path d='M6 34L30 34L30 58L6 58Z' fill='Y'/>"),
    ("loose", "<path d='M4 30L22 20L40 30L40 50L22 60L4 50Z' fill='A'/><path d='M44 6L60 22M60 6L44 22' stroke='Y' stroke-width='6'/><circle cx='28' cy='8' r='4' fill='L'/><circle cx='54' cy='38' r='4' fill='L'/>"),
    ("pieces", "<path d='M6 8L28 8L28 30L6 30Z' fill='A'/><path d='M36 14L58 14L58 30L36 30Z' fill='B'/><path d='M6 38L36 38L36 58L6 58Z' fill='Y'/><path d='M44 42L56 42L56 54L44 54Z' fill='A'/>"),
    // Parts that are pushed onto each other.
    ("settle", "<path d='M20 20L44 20L44 44L20 44Z' fill='A'/><path d='M32 20L44 20L44 44L32 44Z' fill='B'/><path d='M0 22L0 42L14 32ZM64 22L64 42L50 32ZM22 0L42 0L32 14ZM22 64L42 64L32 50Z' fill='Y'/>"),
    ("zoom", "<circle cx='27' cy='27' r='17' %/><path d='M40 40L57 57' stroke='L' stroke-width='7'/>"),
    ("turn_around", "<path d='M14 20A22 22 0 1 1 10 36' %/><path d='M8 6L14 24L30 18Z' fill='L'/>"),
    ("delete", "<path d='M10 16L54 16M24 16L24 8L40 8L40 16' $/><path d='M14 20L50 20L46 58L18 58Z' fill='B'/>"),
    ("warning", "<path d='M32 6L60 56L4 56Z' fill='Y'/><path d='M32 24L32 40' stroke='I' stroke-width='6'/><circle cx='32' cy='48' r='3.5' fill='I'/>"),
    ("error", "<circle cx='32' cy='32' r='26' fill='Y'/><path d='M32 16L32 36' stroke='I' stroke-width='6'/><circle cx='32' cy='46' r='3.5' fill='I'/>"),
];
const ICON_ACCENTS: &[(&str, &str)] = &[("lamp", "warm"), ("scan", "go"), ("pause", "warm"), ("stop", "danger"), ("warning", "warm"), ("error", "danger")];

/// The masters with their roles written as the colours the kit knows them by.
fn masters() -> &'static [(&'static str, &'static str, &'static str)] {
    let role = |name: &str| ROLES.iter().position(|r| *r == name).map_or("", |at| ROLE_HEX[at]);
    let letters = [
        ("'L'", role("line")),
        ("'I'", role("ink")),
        ("'O'", role("gap")),
        ("'A'", role("passive-1")),
        ("'B'", role("passive-2")),
        ("'C'", role("passive-3")),
        ("'X'", role("active-1")),
        ("'Y'", role("active-2")),
        ("'Z'", role("active-3")),
        // The three colours of the quality scale stay as they are.
        ("'P'", "#e85249"),
        ("'Q'", "#f2c24f"),
        ("'R'", "#4fb06e"),
    ];
    let made: Vec<_> = MASTERS
        .iter()
        .map(|(name, drawing)| {
            let mut svg = format!("<svg>{drawing}</svg>").replace('$', "stroke='L' stroke-width='4'").replace('%', "stroke='L' stroke-width='6'");
            for (letter, hex) in letters {
                svg = svg.replace(letter, &format!("'{hex}'"));
            }
            (*name, "flat", &*svg.leak())
        })
        .collect();
    made.leak()
}

#[cfg(test)]
pub fn has_icon(name: &str) -> bool {
    MASTERS.iter().any(|m| m.0 == name)
}

/// A mark for the steps of a history, which this program has none of.
fn no_transport(_: &Painter, _: Pos2, _: &str, _: Color32) {}

fn caption(ui: &Ui, which: Caption, maximized: bool, at: Pos2, s: Stroke) {
    let (p, r) = (ui.painter(), Rect::from_center_size(at, vec2(10.0, 10.0)));
    match which {
        Caption::Minimize => {
            p.line_segment([r.left_center(), r.right_center()], s);
        }
        Caption::Maximize if maximized => {
            p.rect_stroke(Rect::from_min_max(pos2(r.left(), r.top() + 2.0), pos2(r.right() - 2.0, r.bottom())), 0.0, s, StrokeKind::Middle);
            p.line(vec![pos2(r.left() + 2.0, r.top()), r.right_top(), pos2(r.right(), r.bottom() - 2.0)], s);
        }
        Caption::Maximize => {
            p.rect_stroke(r, 0.0, s, StrokeKind::Middle);
        }
        Caption::Close => cross(p, r, s),
    }
}

fn badge(p: &Painter, r: Rect, _: &str, color: Color32) {
    p.circle_filled(r.center(), r.width() / 3.0, color);
}

fn pin(p: &Painter, r: Rect, on: bool, color: Color32) {
    let (c, s) = (r.center(), Stroke::new(1.5, color));
    if on { p.circle_filled(c - vec2(0.0, 3.0), 3.5, color) } else { p.circle_stroke(c - vec2(0.0, 3.0), 3.5, s) };
    p.line_segment([c, c + vec2(0.0, 7.0)], s);
}

fn cross(p: &Painter, r: Rect, s: Stroke) {
    p.line_segment([r.left_top(), r.right_bottom()], s);
    p.line_segment([r.right_top(), r.left_bottom()], s);
}

fn breadcrumb(p: &Painter, c: Pos2, color: Color32) {
    p.line(vec![c + vec2(-1.5, -3.0), c + vec2(1.5, 0.0), c + vec2(-1.5, 3.0)], Stroke::new(1.0, color));
}

fn no_pointer(_: &Painter, _: Pos2) {}

/// The program's sign in the title bar: what the scan button shows, in one colour.
pub fn mark(p: &Painter, c: Pos2, size: f32, color: Color32) {
    let (h, corner, s) = (size / 2.0, size * 0.28, Stroke::new(size * 0.09, color));
    for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        let at = c + vec2(x, y) * h;
        p.line(vec![at - vec2(x * corner, 0.0), at, at - vec2(0.0, y * corner)], s);
    }
    let round: Vec<_> = (0..6).map(|k| k as f32 * PI / 3.0 + PI / 6.0).map(|a| c + vec2(a.cos(), a.sin()) * size * 0.26).collect();
    p.add(Shape::closed_line(round, s));
}

/// The same sign for the taskbar.
pub fn icon() -> egui::IconData {
    const SIDE: usize = 64;
    egui::IconData { rgba: crate::sign::rgba(SIDE), width: SIDE as u32, height: SIDE as u32 }
}

static GLYPHS: glyphs::Glyphs = glyphs::Glyphs {
    transport: no_transport,
    caption,
    badge,
    pin,
    cross,
    breadcrumb,
    axis_tip: compass::axis_tip_scaled,
    axis_radius: compass::AXIS_RADIUS,
    pointer: no_pointer,
    brand_mark: mark,
};

static WORDS: Catalog = Catalog::new("en", "English", include_str!("messages.json"));

/// Hands the kit all of the above. Later calls change nothing.
pub fn install() {
    static ICONS: std::sync::OnceLock<IconSet> = std::sync::OnceLock::new();
    icons::install(ICONS.get_or_init(|| {
        IconSet::new(IconData {
            role_names: names(),
            role_source_hex: hexes(),
            palette: [colours(LIGHT), colours(DARK)],
            accent_names: ACCENTS,
            accents: RAMPS,
            accent_variants: &[],
            masters: masters(),
            aliases: &[("extrude", "scan", ""), ("status_warning", "warning", "warm")],
            icon_accents: ICON_ACCENTS,
            danger_accent: "danger",
        })
    }));
    glyphs::install(&GLYPHS);
    static ALL: &[&Catalog] = &[&WORDS];
    solidcraft_ui_text::install(ALL);
    crate::themes::install();
}

// The roles, with three more for the quality scale.
fn names() -> &'static [&'static str] {
    [ROLES, &["poor", "fair", "good"]].concat().leak()
}

fn hexes() -> &'static [&'static str] {
    [ROLE_HEX, &["#e85249", "#f2c24f", "#4fb06e"]].concat().leak()
}

fn colours(of: &[[u8; 3]]) -> &'static [[u8; 3]] {
    [of, &[[232, 82, 73], [242, 194, 79], [79, 176, 110]]].concat().leak()
}

const SANS: &[u8] = include_bytes!("../fonts/ibm-plex-sans/IBMPlexSans-Variable.ttf");
const MONO: &[u8] = include_bytes!("../fonts/ibm-plex-mono/IBMPlexMono-Regular.ttf");

/// IBM Plex, as in SolidCraft (adapted from its `crates/look/src/fonts.rs`), before egui's own faces.
pub fn fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let others = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let weights = [("plex-sans", 400.0), (MEDIUM_FAMILY, 500.0), (SEMIBOLD_FAMILY, 600.0), (BOLD_FAMILY, 700.0)];
    for ((name, weight), family) in weights.into_iter().zip(sans_families()) {
        let mut data = egui::FontData::from_static(SANS);
        data.tweak.coords = egui::epaint::text::VariationCoords::new([(b"wght", weight)]);
        fonts.font_data.insert(name.to_owned(), Arc::new(data));
        // The last one has signs such as arrows that the others lack.
        let list = [name.to_owned()].into_iter().chain(others.iter().filter(|n| *n != SYMBOL_FALLBACK).cloned()).chain([SYMBOL_FALLBACK.to_owned()]);
        fonts.families.insert(family, list.collect());
    }
    fonts.font_data.insert("plex-mono".to_owned(), Arc::new(egui::FontData::from_static(MONO)));
    fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "plex-mono".to_owned());
    ctx.set_fonts(fonts);
    ctx.global_style_mut(|style| {
        if let Some(heading) = style.text_styles.get_mut(&egui::TextStyle::Heading) {
            heading.family = semibold(heading.size).family;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_can_be_drawn() {
        install();
        for (name, _, svg) in masters() {
            solidcraft_ui_kit::icons::installed().parse(svg).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        for (name, accent) in ICON_ACCENTS {
            assert!(MASTERS.iter().any(|m| m.0 == *name) && ACCENTS.contains(accent), "{name}");
        }
    }
}
