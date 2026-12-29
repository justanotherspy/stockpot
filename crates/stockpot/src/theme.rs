//! The colours of `stockpot ui` and `stockpot board`.
//!
//! A theme gives every tool a hue of its own. Which theme and which tool are
//! in force is kept here, so that drawing code only asks for "the accent".

use std::sync::atomic::{AtomicUsize, Ordering};

use ratatui::style::Color;

use crate::num;

#[derive(Debug)]
pub(crate) struct Theme {
    pub name: &'static str,
    /// What is painted behind everything.
    pub back: Color,
    pub text: Color,
    pub muted: Color,
    pub faint: Color,
    /// Behind the selected row.
    pub picked: Color,
    pub good: Color,
    pub wait: Color,
    pub bad: Color,
    /// One for each tab, home first.
    pub hues: [Color; 7],
}

const fn hex(rgb: u32) -> Color {
    let [_, r, g, b] = rgb.to_be_bytes();
    Color::Rgb(r, g, b)
}

// Seven colours in the order given: a longer name each would say no more.
#[allow(clippy::many_single_char_names)]
const fn hues(rgb: [u32; 7]) -> [Color; 7] {
    let [a, b, c, d, e, f, g] = rgb;
    [hex(a), hex(b), hex(c), hex(d), hex(e), hex(f), hex(g)]
}

pub(crate) const THEMES: [Theme; 8] = [
    Theme {
        name: "stockpot",
        back: hex(0x14_1718),
        text: hex(0xe6_eaec),
        muted: hex(0x9a_a3a6),
        faint: hex(0x46_4e52),
        picked: hex(0x26_2c30),
        good: hex(0x7f_c98f),
        wait: hex(0xe5_b567),
        bad: hex(0xf0_625d),
        hues: hues([0xf0_625d, 0x6c_b6ff, 0x8f_d18b, 0xf2_a65a, 0xc7_92ea, 0x5f_d7d0, 0xf2_8fb5]),
    },
    // Catppuccin Mocha's colours.
    Theme {
        name: "mocha",
        back: hex(0x1e_1e2e),
        text: hex(0xcd_d6f4),
        muted: hex(0x9d_a3c0),
        faint: hex(0x4b_4d63),
        picked: hex(0x31_3244),
        good: hex(0xa6_e3a1),
        wait: hex(0xf9_e2af),
        bad: hex(0xf3_8ba8),
        hues: hues([0xf3_8ba8, 0x89_b4fa, 0xa6_e3a1, 0xfa_b387, 0xcb_a6f7, 0x94_e2d5, 0xf5_c2e7]),
    },
    Theme {
        name: "midnight",
        back: hex(0x0f_1326),
        text: hex(0xdf_e6ff),
        muted: hex(0x8c_97c4),
        faint: hex(0x39_4270),
        picked: hex(0x1d_2445),
        good: hex(0x7d_e2b0),
        wait: hex(0xff_cb6b),
        bad: hex(0xff_6e8d),
        hues: hues([0x8a_a4ff, 0x5c_c8ff, 0x7d_e2b0, 0xff_b86b, 0xc9_9bff, 0x4f_e0e0, 0xff_8fd0]),
    },
    Theme {
        name: "candy",
        back: hex(0x23_1528),
        text: hex(0xff_ecf8),
        muted: hex(0xc3_9cc4),
        faint: hex(0x5f_4166),
        picked: hex(0x3a_2442),
        good: hex(0xa3_f0b5),
        wait: hex(0xff_d580),
        bad: hex(0xff_6b81),
        hues: hues([0xff_7ac6, 0x8f_c7ff, 0xa3_f0b5, 0xff_b27a, 0xc8_a2ff, 0x7c_f0e6, 0xff_e27a]),
    },
    Theme {
        name: "forest",
        back: hex(0x12_1b16),
        text: hex(0xe4_efe2),
        muted: hex(0x93_a996),
        faint: hex(0x3d_5143),
        picked: hex(0x20_2e25),
        good: hex(0x8f_d694),
        wait: hex(0xe6_c069),
        bad: hex(0xe8_7461),
        hues: hues([0x9c_d67a, 0x74_c0b8, 0xb9_d56a, 0xe6_a95c, 0xc2_a5dd, 0x6f_cfa6, 0xe0_919b]),
    },
    Theme {
        name: "sunset",
        back: hex(0x20_1518),
        text: hex(0xff_eee2),
        muted: hex(0xc4_a196),
        faint: hex(0x5e_4340),
        picked: hex(0x37_2426),
        good: hex(0xb5_d67c),
        wait: hex(0xff_c55c),
        bad: hex(0xff_5f56),
        hues: hues([0xff_8552, 0xff_b454, 0xd9_d36a, 0xff_6f7d, 0xe3_8cf0, 0x7f_cfd8, 0xff_9ec0]),
    },
    Theme {
        name: "paper",
        back: hex(0xfa_f7f0),
        text: hex(0x2b_2f33),
        muted: hex(0x6b_7075),
        faint: hex(0xc9_c4b8),
        picked: hex(0xec_e6d8),
        good: hex(0x2f_855a),
        wait: hex(0xa8_6a00),
        bad: hex(0xc5_3030),
        hues: hues([0xc5_3c37, 0x1f_6fb2, 0x2f_855a, 0xb8_5c00, 0x7a_43b6, 0x0f_7f86, 0xb8_3e78]),
    },
    Theme {
        name: "contrast",
        back: hex(0x00_0000),
        text: hex(0xff_ffff),
        muted: hex(0xc8_c8c8),
        faint: hex(0x80_8080),
        picked: hex(0x30_3030),
        good: hex(0x00_ff7f),
        wait: hex(0xff_d700),
        bad: hex(0xff_6060),
        hues: hues([0xff_d700, 0x5f_d7ff, 0x00_ff7f, 0xff_af00, 0xd7_afff, 0x00_ffff, 0xff_87d7]),
    },
];

static NOW: AtomicUsize = AtomicUsize::new(0);
static TAB: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn now() -> &'static Theme {
    let [first, ..] = &THEMES;
    THEMES.get(NOW.load(Ordering::Relaxed)).unwrap_or(first)
}

/// Uses the theme called `name`, if there is one.
pub(crate) fn pick(name: &str) {
    if let Some(at) = THEMES.iter().position(|theme| theme.name == name) {
        NOW.store(at, Ordering::Relaxed);
    }
}

/// On to the next theme.
pub(crate) fn next() -> &'static Theme {
    let next = NOW.load(Ordering::Relaxed).saturating_add(1).checked_rem(THEMES.len()).unwrap_or(0);
    NOW.store(next, Ordering::Relaxed);
    now()
}

/// From here on the accent is this tab's.
pub(crate) fn enter(tab: usize) {
    TAB.store(tab, Ordering::Relaxed);
}

/// A tab's own colour, around the end.
pub(crate) fn hue(tab: usize) -> Color {
    let hues = &now().hues;
    let at = tab.checked_rem(hues.len()).unwrap_or(0);
    hues.get(at).copied().unwrap_or_else(|| now().text)
}

pub(crate) fn accent() -> Color {
    hue(TAB.load(Ordering::Relaxed))
}

pub(crate) fn text() -> Color {
    now().text
}

pub(crate) fn muted() -> Color {
    now().muted
}

pub(crate) fn faint() -> Color {
    now().faint
}

pub(crate) fn good() -> Color {
    now().good
}

pub(crate) fn wait() -> Color {
    now().wait
}

pub(crate) fn bad() -> Color {
    now().bad
}

pub(crate) fn picked() -> Color {
    now().picked
}

pub(crate) fn back() -> Color {
    now().back
}

/// Whether the theme is dark on light.
pub(crate) fn is_light() -> bool {
    matches!(now().back, Color::Rgb(r, ..) if r > 0x80)
}

/// From `a` to `b`, `share` of the way. Only two true colours mix.
// The sum as written keeps every colour bit for bit; `r`, `g`, `b` name a colour's parts.
#[allow(clippy::suboptimal_flops, clippy::many_single_char_names)]
pub(crate) fn mix(a: Color, b: Color, share: f32) -> Color {
    let share = share.clamp(0.0, 1.0);
    let one = |a: u8, b: u8| {
        num::f32_to_u8((f32::from(a) + (f32::from(b) - f32::from(a)) * share).round())
    };
    match (a, b) {
        (Color::Rgb(r, g, b), Color::Rgb(x, y, z)) => Color::Rgb(one(r, x), one(g, y), one(b, z)),
        _ if share < 0.5 => a,
        _ => b,
    }
}

/// The hues as one band of colour: `at` counts tabs, and wraps.
pub(crate) fn band(at: f32) -> Color {
    let at = at.rem_euclid(num::usize_to_f32(now().hues.len()));
    let from = at.floor();
    let tab = num::f32_to_usize(from);
    mix(hue(tab), hue(tab.saturating_add(1)), at - from)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG's contrast between two colours.
    // The sum as WCAG writes it: the thresholds below were set against it.
    #[allow(clippy::suboptimal_flops)]
    fn contrast(a: Color, b: Color) -> f64 {
        let light = |colour| {
            let Color::Rgb(red, green, blue) = colour else { panic!("{colour:?}") };
            let [red, green, blue] = [red, green, blue].map(|part| {
                let part = f64::from(part) / 255.0;
                if part <= 0.03928 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) }
            });
            0.2126 * red + 0.7152 * green + 0.0722 * blue
        };
        let (a, b) = (light(a), light(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_theme_can_be_read() {
        for theme in &THEMES {
            let name = theme.name;
            for back in [theme.back, theme.picked] {
                assert!(contrast(theme.text, back) >= 7.0, "{name} text");
                assert!(contrast(theme.muted, back) >= 4.0, "{name} muted");
                for colour in theme.hues.iter().chain([&theme.good, &theme.wait, &theme.bad]) {
                    let seen = contrast(*colour, back);
                    assert!(seen >= 3.5, "{name} {colour:?} on {back:?}: {seen:.1}");
                }
            }
            // The other way round, as on a button.
            for hue in theme.hues {
                assert!(contrast(theme.back, hue) >= 4.0, "{name} button {hue:?}");
            }
        }
    }

    #[test]
    fn colours_mix_from_one_to_the_other() {
        let (a, b) = (Color::Rgb(0, 100, 200), Color::Rgb(100, 0, 200));
        assert_eq!([mix(a, b, 0.0), mix(a, b, 1.0)], [a, b]);
        assert_eq!(mix(a, b, 0.5), Color::Rgb(50, 50, 200));
        assert_eq!(band(-7.0), band(0.0));
    }
}
