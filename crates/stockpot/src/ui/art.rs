//! A small pixel scene for each tool, the name in big letters, and confetti.
//!
//! A cell is two pixels, one above the other: `▀` in the upper one's colour
//! on the lower one's. That works in every font. A scene is a function of
//! the time alone, so it moves as smoothly as frames come.

use std::{f32::consts::TAU, time::Duration};

use ratatui::{buffer::Buffer, layout::Rect, style::Color};

use crate::{
    num,
    theme::{self, mix},
};

/// Every scene is this many cells.
pub(super) const WIDTH: u16 = 26;
pub(super) const HEIGHT: u16 = 8;

/// The same in pixels.
const W: i32 = 26;
const H: i32 = 16;

/// How long the confetti falls.
pub(super) const PARTY: Duration = Duration::from_millis(1600);

const WHITE: Color = Color::Rgb(0xf6, 0xf2, 0xe9);
const GREY: Color = Color::Rgb(0xc9, 0xc3, 0xd6);
const INK: Color = Color::Rgb(0x23, 0x1f, 0x2b);
const PINK: Color = Color::Rgb(0xff, 0x9b, 0xaf);
const LEAF: Color = Color::Rgb(0x74, 0xc6, 0x69);
const CARROT: Color = Color::Rgb(0xff, 0x9f, 0x45);
const GOLD: Color = Color::Rgb(0xff, 0xd8, 0x6b);

/// Pixels being painted.
struct Canvas {
    pixels: Vec<Option<Color>>,
    /// What stands on its own and gets an outline on a light theme.
    solid: Vec<bool>,
}

impl Canvas {
    fn new() -> Self {
        let size = usize::try_from(W * H).unwrap_or_default();
        Self { pixels: vec![None; size], solid: vec![false; size] }
    }

    fn at(x: i32, y: i32) -> Option<usize> {
        if !(0..W).contains(&x) || !(0..H).contains(&y) {
            return None;
        }
        usize::try_from(y.checked_mul(W)?.checked_add(x)?).ok()
    }

    fn dot(&mut self, x: i32, y: i32, colour: Color) {
        let Some(at) = Self::at(x, y) else { return };
        if let (Some(pixel), Some(solid)) = (self.pixels.get_mut(at), self.solid.get_mut(at)) {
            (*pixel, *solid) = (Some(colour), true);
        }
    }

    /// Lets a colour shine over what is there.
    fn glow(&mut self, x: f32, y: f32, colour: Color, strength: f32) {
        // Fainter than this it only looks like dirt.
        if strength < 0.08 {
            return;
        }
        let at = Self::at(num::f32_to_i32(x.round()), num::f32_to_i32(y.round()));
        if let Some(pixel) = at.and_then(|at| self.pixels.get_mut(at)) {
            *pixel = Some(mix(pixel.unwrap_or(theme::back()), colour, strength));
        }
    }

    /// A picture of letters, each a colour of `paint`; a dot is nothing.
    fn sprite(&mut self, x: i32, y: i32, rows: &[&str], paint: &Paint) {
        for (dy, row) in (0..).zip(rows) {
            for (dx, c) in (0..).zip(row.chars()) {
                if let Some(colour) = paint.colour(c) {
                    self.dot(x.saturating_add(dx), y.saturating_add(dy), colour);
                }
            }
        }
    }

    /// On a light theme, pale things need an edge.
    fn outline(&mut self) {
        let edge = mix(theme::back(), theme::text(), 0.45);
        let solid = |x, y| Self::at(x, y).and_then(|at| self.solid.get(at)) == Some(&true);
        let mut edges = Vec::new();
        for y in 0..H {
            for x in 0..W {
                let near = [(1, 0), (-1, 0), (0, 1), (0, -1)];
                let beside =
                    |&(dx, dy): &(i32, i32)| solid(x.saturating_add(dx), y.saturating_add(dy));
                if !solid(x, y) && near.iter().any(beside) {
                    edges.push((x, y));
                }
            }
        }
        for (x, y) in edges {
            self.dot(x, y, edge);
        }
    }

    fn show(&self, buffer: &mut Buffer, area: Rect) {
        let pixel = |x: u16, y: u16| {
            Self::at(i32::from(x), i32::from(y)).and_then(|at| *self.pixels.get(at)?)
        };
        for y in 0..HEIGHT.min(area.height) {
            for x in 0..WIDTH.min(area.width) {
                let place = (area.x.saturating_add(x), area.y.saturating_add(y));
                let Some(cell) = buffer.cell_mut(place) else { continue };
                let upper = y.saturating_mul(2);
                match (pixel(x, upper), pixel(x, upper.saturating_add(1))) {
                    (None, None) => {}
                    (Some(up), None) => {
                        cell.set_symbol("▀").set_fg(up);
                    }
                    (None, Some(low)) => {
                        cell.set_symbol("▄").set_fg(low);
                    }
                    (Some(up), Some(low)) => {
                        cell.set_symbol("▀").set_fg(up).set_bg(low);
                    }
                }
            }
        }
    }
}

/// What the letters of a sprite mean.
struct Paint {
    body: Color,
    /// A second colour.
    other: Color,
    blink: bool,
}

impl Paint {
    fn new(body: Color, other: Color, t: f32) -> Self {
        Self { body, other, blink: t.rem_euclid(3.7) < 0.13 }
    }

    fn colour(&self, c: char) -> Option<Color> {
        Some(match c {
            'a' => self.body,
            'b' => mix(self.body, WHITE, 0.35),
            'c' => mix(self.body, INK, 0.3),
            'd' => mix(self.body, INK, 0.55),
            'o' => self.other,
            'q' => mix(self.other, INK, 0.3),
            // An eye is e over f, and closes from above.
            'e' if self.blink => self.body,
            'e' | 'f' => INK,
            'm' => mix(self.body, INK, 0.75),
            'p' => mix(self.body, PINK, 0.8),
            'w' => WHITE,
            'v' => GREY,
            'l' => LEAF,
            'g' => mix(LEAF, INK, 0.3),
            'y' => GOLD,
            _ => return None,
        })
    }
}

/// The theme's colour for the `n`th of a row of things, counted from 0.
fn hue(n: i32) -> Color {
    theme::hue(usize::try_from(n).unwrap_or_default())
}

/// A number from 0 to 1 that only depends on `n`.
fn chance(n: i32, salt: f32) -> f32 {
    ((num::i32_to_f32(n) + 1.0) * salt).sin().abs() * 97.0 % 1.0
}

/// From 0 to 1 without a jolt at either end.
fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * 2.0f32.mul_add(-x, 3.0)
}

/// Things that rise from (`x`, `y`) and fade, `count` of them, over `high`.
// Keeps the picture bit for bit: a fused multiply-add rounds once where this rounds twice.
#[allow(clippy::suboptimal_flops)]
fn rise(
    canvas: &mut Canvas,
    t: f32,
    from: (f32, f32),
    wide: f32,
    high: f32,
    count: i32,
    colour: Color,
) {
    for n in 0..count {
        let way = (t * 0.45 + chance(n, 12.9)).fract();
        let sway = (way * 5.0 + num::i32_to_f32(n)).sin() * 1.3;
        let x = (chance(n, 78.2) - 0.5).mul_add(wide, from.0) + sway;
        canvas.glow(x, way.mul_add(-high, from.1), colour, (1.0 - way) * 0.8);
    }
}

/// Stars that come and go in the upper part.
// Keeps the picture bit for bit: a fused multiply-add rounds once where this rounds twice.
#[allow(clippy::suboptimal_flops)]
fn stars(canvas: &mut Canvas, t: f32, colour: Color) {
    for n in 0..9 {
        let shine = (t * 1.3 + chance(n, 3.1) * TAU).sin();
        let (x, y) = (chance(n, 41.7) * num::i32_to_f32(W), chance(n, 7.7) * 11.0);
        canvas.glow(x, y, colour, shine * 0.8);
    }
}

/// A pot that simmers: the lid hops, and carrots and peas jump.
// Keeps the picture bit for bit: a fused multiply-add rounds once where this rounds twice.
#[allow(clippy::suboptimal_flops)]
fn pot(canvas: &mut Canvas, t: f32, body: Color) {
    let paint = Paint::new(body, GOLD, t);
    rise(canvas, t, (13.0, 5.0), 14.0, 6.0, 9, theme::text());
    let boil = t.rem_euclid(2.6);
    for (n, colour) in (0..).zip([CARROT, LEAF, GOLD]) {
        let way = boil / 0.9 - num::i32_to_f32(n) * 0.12;
        if (0.0..1.0).contains(&way) {
            let x = (num::i32_to_f32(n) - 1.0).mul_add(7.0 * way, 13.0);
            let y = 6.0 - (way * std::f32::consts::PI).sin() * 6.0;
            let (x, y) = (num::f32_to_i32(x.round()), num::f32_to_i32(y.round()));
            canvas.dot(x, y, colour);
            canvas.dot(x.saturating_add(1), y, mix(colour, INK, 0.2));
        }
    }
    let hop = i32::from(boil < 0.75).saturating_add(i32::from((0.12..0.5).contains(&boil)));
    let tilt = i32::from((0.1..0.3).contains(&boil));
    #[rustfmt::skip]
    canvas.sprite(4_i32.saturating_add(tilt), 4_i32.saturating_sub(hop), &[
        "........yy........",
        "....bbaaaaaaac....",
        "..bbaaaaaaaaaacc..",
    ], &paint);
    #[rustfmt::skip]
    canvas.sprite(2, 7, &[
        "..dddddddddddddddddd..",
        "ccbbaaaaaaaaaaaaaacccc",
        "c.bbaaeaaaaaaeaaaacc.c",
        "ccbaaafaaaaaafaaaacccc",
        "..bappaaammaaappaacc..",
        "..baaaaaaaaaaaaaaacc..",
        "...baaaaaaaaaaaaacc...",
        "....cccccccccccccc....",
    ], &paint);
}

/// A laptop that fills its bar, is pleased, and begins again.
// Keeps the picture bit for bit: a fused multiply-add rounds once where this rounds twice.
#[allow(clippy::suboptimal_flops)]
fn laptop(canvas: &mut Canvas, t: f32, body: Color) {
    let paint = Paint::new(mix(body, INK, 0.72), body, t);
    let turn = t.rem_euclid(5.0) / 5.0;
    let done = turn > 0.7;
    let bob = i32::from(done && (t * 5.0).sin() > 0.0);
    #[rustfmt::skip]
    canvas.sprite(3, 1_i32.saturating_sub(bob).saturating_add(1), &[
        "vvvvvvvvvvvvvvvvvvvv",
        "vaaaaaaaaaaaaaaaaaav",
        "vaaaaaaaaaaaaaaaaaav",
        "vaaaaaaaaaaaaaaaaaav",
        "vaaaaaaaaaaaaaaaaaav",
        "vaaaaaaaaaaaaaaaaaav",
        "vaaaaaaaaaaaaaaaaaav",
        "vaaaaaaaaaaaaaaaaaav",
        "vaaaaaaaaaaaaaaaaaav",
        "vvvvvvvvvvvvvvvvvvvv",
    ], &paint);
    #[rustfmt::skip]
    canvas.sprite(1, 12, &[
        "vvvvvvvvvvvvvvvvvvvvvvvv",
        "vwowowowowowowowowowowwv",
        "vvvvvvvvvwwwwwwvvvvvvvvv",
    ], &paint);
    let top = 4_i32.saturating_sub(bob);
    let lit = mix(body, WHITE, 0.45);
    for x in [8_i32, 17] {
        if done {
            // Pleased: eyes like little roofs.
            for (dx, dy) in [(-1, 1), (0, 0), (1, 1)] {
                canvas.dot(x.saturating_add(dx), top.saturating_add(dy), lit);
            }
        } else {
            canvas.dot(x, top.saturating_add(1), lit);
            if !paint.blink {
                canvas.dot(x, top, lit);
            }
        }
    }
    for x in 11..=14 {
        let corner = x == 11 || x == 14;
        let low = top.saturating_add(if corner { 2 } else { 3 });
        canvas.dot(x, low, if done { PINK } else { lit });
    }
    let full = smooth(turn / 0.65) * 16.0;
    for x in 0..16 {
        let share = (full - num::i32_to_f32(x)).clamp(0.12, 1.0);
        let colour = mix(theme::hue(1), theme::hue(5), num::i32_to_f32(x) / 16.0);
        canvas.dot(x.saturating_add(5), top.saturating_add(5), mix(paint.body, colour, share));
    }
    if done {
        for n in 0..10 {
            let way = (turn - 0.7) / 0.3;
            let angle = num::i32_to_f32(n) / 10.0 * TAU;
            let far = 5.0 + way * 9.0;
            let (x, y) = (13.0 + angle.cos() * far, 6.0 + angle.sin() * far * 0.7);
            canvas.glow(x, y, hue(n), (1.0 - way) * 0.9);
        }
    }
}

/// An oyster that opens, and the pearl looks out.
fn oyster(canvas: &mut Canvas, t: f32, body: Color) {
    let paint = Paint::new(body, theme::hue(5), t);
    let turn = t.rem_euclid(6.0) / 6.0;
    let open = smooth(turn / 0.18) * smooth((0.92 - turn) / 0.14);
    let lift = num::f32_to_i32((open * 6.0).round());
    rise(canvas, t, (13.0, 15.0), 26.0, 15.0, 10, theme::hue(1));
    // Inside it is dark, and rosy at the back.
    for y in 0..lift {
        let inset = i32::from(y == 0);
        for x in 3_i32.saturating_add(inset)..23_i32.saturating_sub(inset) {
            let depth = num::i32_to_f32(y) / num::i32_to_f32(lift.max(1));
            let row = 11_i32.saturating_sub(lift).saturating_add(y);
            canvas.dot(x, row, mix(mix(PINK, INK, 0.65), PINK, depth * 0.5));
        }
    }
    if lift > 2 {
        let pearl = Paint::new(WHITE, GREY, t + 1.0);
        let up = 11_i32.saturating_sub(lift.min(5));
        #[rustfmt::skip]
        let rows = [
            "..aaaa..",
            ".aaaaaa.",
            "aaeaaeav",
            "aafaafav",
            ".apaapv.",
        ];
        canvas.sprite(9, up, &rows, &pearl);
        let shine = (t * 3.0).sin().max(0.0);
        for (x, y) in [(20.0, 6.0), (19.0, 6.0), (21.0, 6.0), (20.0, 5.0), (20.0, 7.0)] {
            canvas.glow(x, y, WHITE, shine);
        }
    }
    #[rustfmt::skip]
    canvas.sprite(2, 7_i32.saturating_sub(lift), &[
        "......baacaacaac......",
        "...baacaaacaacaaacc...",
        "..baacaaaacaacaaaacc..",
        ".baaacaaaacaacaaaacac.",
    ], &paint);
    #[rustfmt::skip]
    canvas.sprite(2, 11, &[
        ".baaacaaaacaacaaaacac.",
        "..baacaaacaacaaacacc..",
        "....baacaacaacaacc....",
        "........cccccc........",
    ], &paint);
}

/// The bat circles the garlic, and the garlic keeps an eye on it.
// Keeps the picture bit for bit: a fused multiply-add rounds once where this rounds twice.
#[allow(clippy::suboptimal_flops)]
fn garlic(canvas: &mut Canvas, t: f32, body: Color) {
    stars(canvas, t, GOLD);
    #[rustfmt::skip]
    canvas.sprite(1, 0, &[
        ".yy.",
        "yy..",
        "yy..",
        ".yy.",
    ], &Paint::new(GOLD, GOLD, t));
    let round = t * 1.5;
    let (x, y) = (13.0 + round.cos() * 11.0, 5.5 + round.sin() * 3.5 + (t * 6.0).sin() * 0.6);
    let bat = |canvas: &mut Canvas| {
        let paint = Paint::new(mix(theme::hue(4), INK, 0.35), body, t);
        #[rustfmt::skip]
        let rows: [&str; 4] = if (t * 14.0).sin() > 0.0 {
            [
                "a.......a",
                "aa.a.a.aa",
                ".aayayaa.",
                "...aaa...",
            ]
        } else {
            [
                "...a.a...",
                ".aayayaa.",
                "aaaaaaaaa",
                "a...a...a",
            ]
        };
        let (left, top) = (num::f32_to_i32(x.round()), num::f32_to_i32(y.round()));
        canvas.sprite(left.saturating_sub(4), top.saturating_sub(2), &rows, &paint);
    };
    let behind = round.sin() < 0.0;
    if behind {
        bat(canvas);
    }
    let paint = Paint { body: WHITE, other: mix(WHITE, theme::hue(4), 0.4), blink: false };
    #[rustfmt::skip]
    canvas.sprite(6, 3, &[
        "......lg......",
        "......lg......",
        ".....aaao.....",
        "....aaoaaa....",
        "..aaoaaaaoav..",
        ".aaoaaaaaaoav.",
        "aaoaaaaaaaaoav",
        "aaaaaaaaaaaavv",
        "aaaaaaaaaaaavv",
        "appaaaaaaappvv",
        ".aaaaaaaaaavv.",
        "...vvvvvvvv...",
        "....v.vv.v....",
    ], &paint);
    let look = num::f32_to_i32((round.cos() * 1.4).round());
    let up = i32::from(behind);
    for eye in [9_i32, 15] {
        for dy in 0..2 {
            let y = 10_i32.saturating_add(dy).saturating_sub(up);
            canvas.dot(eye.saturating_add(look), y, INK);
        }
    }
    let near = !behind && (x - 13.0).abs() < 7.0;
    for dx in 0..2 {
        let x = 12_i32.saturating_add(dx);
        canvas.dot(x, 12, if near { theme::bad() } else { INK });
        if near {
            canvas.dot(x, 13, INK);
        }
    }
    if !behind {
        bat(canvas);
    }
}

/// A plate with a sprig in the wind, on a line of colours.
// Keeps the picture bit for bit: a fused multiply-add rounds once where this rounds twice.
#[allow(clippy::suboptimal_flops)]
fn sprig(canvas: &mut Canvas, t: f32, body: Color) {
    let wind = (t * 1.7).sin() + (t * 0.6).sin() * 0.5;
    #[rustfmt::skip]
    let leaves = [
        "....ll....ll....",
        "...llgl..lgll...",
        "...lglllllglg...",
        ".ll.lglllgll.ll.",
        "llgl.llggll.lgll",
        ".lglll.gg.lllgl.",
        "...lgglgglggl...",
        ".....llggll.....",
        ".......gg.......",
    ];
    let paint = Paint::new(body, body, t);
    for (n, row) in (0..).zip(leaves) {
        let above = num::i32_to_f32(9_i32.saturating_sub(n));
        let lean = num::f32_to_i32((wind * above / 4.5).round());
        canvas.sprite(lean.saturating_add(5), n, &[row], &paint);
    }
    // A flower in the tab's colour, and its petals on the wind.
    let lean = num::f32_to_i32((wind * 1.4).round());
    for (dx, dy, c) in [(0, 0, 'y'), (1, 0, 'a'), (-1, 0, 'a'), (0, 1, 'a'), (0, -1, 'a')] {
        let (x, y) = (13_i32.saturating_add(lean).saturating_add(dx), 2_i32.saturating_add(dy));
        canvas.dot(x, y, paint.colour(c).unwrap_or(body));
    }
    for n in 0..6 {
        let way = (t * 0.22 + chance(n, 5.3)).fract();
        let x = way.mul_add(30.0, -2.0);
        let y = chance(n, 9.1).mul_add(7.0, way * 4.0) + (t * 2.0 + num::i32_to_f32(n)).sin();
        canvas.glow(x, y, body, (way * std::f32::consts::PI).sin() * 0.9);
    }
    #[rustfmt::skip]
    canvas.sprite(2, 9, &[
        "..aaaaaaaaaaaaaaaaaa..",
        "aaaaaeaaaaaaaaeaaaaaav",
        ".aaaafaaammaaafaaaavv.",
        "...avvvvvvvvvvvvvvv...",
    ], &Paint::new(WHITE, GREY, t));
    for x in 0..W {
        let colour = theme::band(num::i32_to_f32(x) / 5.0 - t * 1.6);
        canvas.dot(x, 14, colour);
        canvas.glow(num::i32_to_f32(x), 15.0, colour, 0.35);
    }
}

/// A letter comes down by parachute, between the clouds.
// Keeps the picture bit for bit: a fused multiply-add rounds once where this rounds twice.
#[allow(clippy::suboptimal_flops)]
fn letter(canvas: &mut Canvas, t: f32, body: Color) {
    for (n, y) in (0..).zip([3.0, 9.0, 13.0]) {
        let speed = chance(n, 4.4).mul_add(2.0, 2.0);
        let x = (chance(n, 8.8) * 40.0 - t * speed).rem_euclid(40.0) - 8.0;
        for (dx, dy) in [(1, 0), (2, 0), (3, 0), (0, 1), (1, 1), (2, 1), (3, 1), (4, 1), (5, 1)] {
            let (x, y) = (x + num::i32_to_f32(dx), y + num::i32_to_f32(dy));
            canvas.glow(x, y, theme::text(), 0.22);
        }
    }
    let sway = (t * 1.4).sin();
    let x = 5_i32.saturating_add(num::f32_to_i32((sway * 3.0).round()));
    let y = num::f32_to_i32(((t * 0.9).sin() * 1.4).round()).saturating_add(1);
    let hang = x.saturating_add(2).saturating_sub(num::f32_to_i32((sway * 1.6).round()));
    #[rustfmt::skip]
    canvas.sprite(x, y, &[
        ".....aawwoo.....",
        "...aaawwwwooo...",
        "..aaaawwwwoooo..",
        ".aaaaawwwwooooo.",
        ".a..aa.ww.oo..o.",
    ], &Paint::new(body, theme::hue(6), t));
    for n in 0..3_i32 {
        let share = num::i32_to_f32(n.saturating_add(1)) / 4.0;
        let line = |from: i32, to: i32| {
            let at = num::i32_to_f32(to.saturating_sub(from)) * share + num::i32_to_f32(from);
            num::f32_to_i32(at.round())
        };
        let colour = mix(theme::back(), theme::text(), 0.6);
        let row = y.saturating_add(5).saturating_add(n);
        canvas.dot(line(x.saturating_add(1), hang.saturating_add(1)), row, colour);
        canvas.dot(line(x.saturating_add(14), hang.saturating_add(10)), row, colour);
    }
    #[rustfmt::skip]
    canvas.sprite(hang, y.saturating_add(8), &[
        "caaaaaaaaaac",
        "acaaeaaeaaca",
        "aacafaafacaa",
        "apaccmmccapa",
        "aaaaaccaaaaa",
        "cccccccccccc",
    ], &Paint::new(GOLD, GOLD, t));
}

/// A plug and its socket find each other, and there is light.
// Keeps the picture bit for bit: a fused multiply-add rounds once where this rounds twice.
#[allow(clippy::suboptimal_flops)]
fn plug(canvas: &mut Canvas, t: f32, body: Color) {
    let turn = t.rem_euclid(4.4) / 4.4;
    let near = smooth(turn / 0.3) * smooth((1.0 - turn) / 0.16);
    let joined = near > 0.97;
    let apart = num::f32_to_i32(((1.0 - near) * 5.0).round());
    let shake = i32::from(joined && turn < 0.4 && (t * 40.0).sin() > 0.0);
    let (left, right) = (4_i32.saturating_sub(apart), 14_i32.saturating_add(apart));
    let other = theme::hue(3);
    // The leads, and what runs through them once they meet.
    for x in 0..W {
        if x < left.saturating_add(1) || x > right.saturating_add(7) {
            let across = num::i32_to_f32(x);
            let y = 9.0 + (across * 0.7 + t * 2.0).sin() * 1.2;
            let pulse = joined && (across / 3.0 - t * 9.0).sin() > 0.3;
            let lead = mix(theme::back(), theme::text(), 0.5);
            canvas.dot(x, num::f32_to_i32(y.round()), if pulse { GOLD } else { lead });
        }
    }
    let mut paint = Paint::new(body, GREY, t);
    paint.blink |= joined && turn < 0.36;
    #[rustfmt::skip]
    canvas.sprite(left, 5_i32.saturating_sub(shake), &[
        ".bbbbbb..",
        "baaaaaac.",
        "baeaaeacoo",
        "bafaafac.",
        "bpaaaapc.",
        "baammaacoo",
        "baaaaaac.",
        ".cccccc..",
    ], &paint);
    paint.body = other;
    #[rustfmt::skip]
    canvas.sprite(right, 5_i32.saturating_sub(shake), &[
        ".bbbbbb.",
        "baaaaaac",
        "daeaaeac",
        "bafaafac",
        "bpaaaapc",
        "daammaac",
        "baaaaaac",
        ".cccccc.",
    ], &paint);
    if joined {
        let way = ((turn - 0.28) / 0.55).clamp(0.0, 1.0);
        for n in 0..14 {
            let angle = num::i32_to_f32(n) / 14.0 * TAU + chance(n, 6.6);
            let far = smooth(way * 1.6) * (6.0 + chance(n, 2.2) * 7.0);
            let (x, y) = (13.0 + angle.cos() * far, 8.0 + angle.sin() * far * 0.8);
            let colour = if n % 2 == 0 { GOLD } else { hue(n) };
            canvas.glow(x, y, colour, 1.0 - way);
        }
        #[rustfmt::skip]
        let heart = [
            "aa.aa",
            "aaaaa",
            ".aaa.",
            "..a..",
        ];
        let up = num::f32_to_i32((way * 3.0).round());
        let paint = Paint::new(mix(PINK, theme::bad(), 0.4), GOLD, 1.0);
        canvas.sprite(11, 3_i32.saturating_sub(up), &heart, &paint);
    }
}

/// How many scenes there are.
pub(super) const SCENES: usize = 7;

/// Draws a scene at this moment, in the colour of the tab in sight: the
/// pot, a laptop, an oyster, a garlic bulb, a sprig, a letter, a plug.
pub(super) fn draw(buffer: &mut Buffer, area: Rect, scene: usize, since: Duration) {
    let mut canvas = Canvas::new();
    // Somewhat in, so that a still picture has something going on.
    let t = since.as_secs_f32() + 1.1;
    let scenes: [fn(&mut Canvas, f32, Color); SCENES] =
        [pot, laptop, oyster, garlic, sprig, letter, plug];
    if let Some(draw) = scenes.get(scene % SCENES) {
        draw(&mut canvas, t, theme::accent());
    }
    if theme::is_light() {
        canvas.outline();
    }
    canvas.show(buffer, area);
}

/// How big `title` draws.
pub(super) const TITLE: (u16, u16) = (39, 4);

/// The same in pixels: as wide, and two to a cell's height.
// `From` is not const, and a `u16` always fits a `usize`.
#[allow(clippy::as_conversions)]
const TITLE_PIXELS: (usize, usize) = (TITLE.0 as usize, TITLE.1 as usize * 2);

/// The name in big letters, in every colour, a wave running through it.
// Keeps the picture bit for bit: a fused multiply-add rounds once where this rounds twice.
#[allow(clippy::suboptimal_flops)]
pub(super) fn title(buffer: &mut Buffer, area: Rect, since: Duration) {
    #[rustfmt::skip]
    const LETTERS: [[&str; 5]; 6] = [
        ["####", "#...", "####", "...#", "####"],
        ["####", ".##.", ".##.", ".##.", ".##."],
        ["####", "#..#", "#..#", "#..#", "####"],
        ["####", "#...", "#...", "#...", "####"],
        ["#..#", "#.#.", "##..", "#.#.", "#..#"],
        ["####", "#..#", "####", "#...", "#..."],
    ];
    const NAME: [usize; 8] = [0, 1, 2, 3, 4, 5, 2, 1];
    let t = since.as_secs_f32();
    // Two pixels a cell again; the wave needs some above and below.
    let mut pixels = [[None; TITLE_PIXELS.0]; TITLE_PIXELS.1];
    for (n, letter) in NAME.iter().filter_map(|at| LETTERS.get(*at)).enumerate() {
        let wave = num::f32_to_usize(((t * 2.4 - num::usize_to_f32(n) * 0.7).sin() + 1.0).round());
        for (y, row) in letter.iter().enumerate() {
            for (x, _) in row.chars().enumerate().filter(|(_, c)| *c == '#') {
                let x = n.saturating_mul(5).saturating_add(x);
                let colour = theme::band(num::usize_to_f32(x) / 7.0 - t * 0.8);
                let colour = mix(colour, theme::text(), 0.3 - num::usize_to_f32(y) * 0.1);
                let row = pixels.get_mut(y.saturating_add(wave));
                if let Some(pixel) = row.and_then(|row| row.get_mut(x)) {
                    *pixel = Some(colour);
                }
            }
        }
    }
    for (y, pair) in (0..area.height).zip(pixels.chunks(2)) {
        let [upper, lower] = pair else { continue };
        for (x, (up, low)) in (0..area.width).zip(upper.iter().zip(lower)) {
            let place = (area.x.saturating_add(x), area.y.saturating_add(y));
            let Some(cell) = buffer.cell_mut(place) else { continue };
            match (*up, *low) {
                (None, None) => {}
                (Some(up), None) => {
                    cell.set_symbol("▀").set_fg(up);
                }
                (None, Some(low)) => {
                    cell.set_symbol("▄").set_fg(low);
                }
                (Some(up), Some(low)) => {
                    cell.set_symbol("▀").set_fg(up).set_bg(low);
                }
            }
        }
    }
}

/// Confetti over `area`, `since` it was thrown. The same every time: each
/// piece's way follows from its number.
// Keeps the picture bit for bit: a fused multiply-add rounds once where this rounds twice.
#[allow(clippy::suboptimal_flops)]
pub(super) fn confetti(buffer: &mut Buffer, area: Rect, since: Duration) {
    const PIECES: [&str; 8] = ["▪", "▴", "●", "◆", "▾", "■", "✦", "▬"];
    if since > PARTY {
        return;
    }
    let t = since.as_secs_f32();
    let left = 1.0 - t / PARTY.as_secs_f32();
    let (width, height) = (f32::from(area.width), f32::from(area.height));
    for n in 0..i32::from(area.width).min(160) {
        let across = (chance(n, 12.9) - 0.5) * width * 1.1;
        let up = height * chance(n, 78.2).mul_add(1.1, 0.9);
        let x = across.mul_add(1.0 - (1.0 - t).max(0.0).powi(2), width / 2.0);
        let y = height - up * t + height * 0.9 * t * t;
        if x < 0.0 || y < 0.0 || x >= width || y >= height {
            continue;
        }
        // Behind what there is to read, never over it.
        let place =
            (area.x.saturating_add(num::f32_to_u16(x)), area.y.saturating_add(num::f32_to_u16(y)));
        let Some(cell) = buffer.cell_mut(place).filter(|cell| cell.symbol() == " ") else {
            continue;
        };
        let turn =
            usize::try_from(n).unwrap_or_default().saturating_add(num::f32_to_usize(t * 12.0));
        let piece = turn.checked_rem(PIECES.len()).and_then(|at| PIECES.get(at));
        let colour = mix(theme::back(), hue(n), left * 2.0);
        cell.set_symbol(piece.copied().unwrap_or("▪")).set_fg(colour);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_scene_moves_and_stays_on_its_canvas() {
        let area = Rect::new(0, 0, WIDTH, HEIGHT);
        for tab in 0..SCENES {
            let mut seen = Vec::new();
            for step in 0..200 {
                let mut buffer = Buffer::empty(area);
                draw(&mut buffer, area, tab, Duration::from_millis(step * 50));
                let full = buffer.content.iter().filter(|cell| cell.symbol() != " ").count();
                assert!(full > 50, "{tab} at {step} is nearly empty");
                if !seen.contains(&buffer) {
                    seen.push(buffer);
                }
            }
            assert!(seen.len() > 60, "{tab} has only {} pictures", seen.len());
        }
    }

    #[test]
    fn nothing_is_drawn_outside_its_area() {
        for (w, h) in [(0, 0), (1, 1), (5, 3), (45, 10)] {
            let whole = Rect::new(0, 0, 60, 20);
            let area = Rect::new(7, 5, w, h);
            for step in 0..40 {
                let mut buffer = Buffer::empty(whole);
                let since = Duration::from_millis(step * 50);
                confetti(&mut buffer, area, since);
                for tab in 0..SCENES {
                    draw(&mut buffer, area, tab, since);
                }
                title(&mut buffer, area, since);
                for y in 0..whole.height {
                    for x in 0..whole.width {
                        let inside = area.contains((x, y).into());
                        assert!(inside || buffer[(x, y)].symbol() == " ", "{x},{y}");
                    }
                }
            }
        }
    }

    #[test]
    fn confetti_never_covers_text() {
        let area = Rect::new(0, 0, 60, 20);
        let mut buffer = Buffer::filled(area, ratatui::buffer::Cell::new("x"));
        let before = buffer.clone();
        confetti(&mut buffer, area, Duration::from_millis(500));
        assert_eq!(buffer, before);
    }
}
