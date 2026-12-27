//! A small pixel scene for each tool, the name in big letters, and confetti.
//!
//! A cell is two pixels, one above the other: `▀` in the upper one's colour
//! on the lower one's. That works in every font. A scene is a function of
//! the time alone, so it moves as smoothly as frames come.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "pixels are small numbers"
)]

use std::{f32::consts::TAU, time::Duration};

use ratatui::{buffer::Buffer, layout::Rect, style::Color};

use crate::theme::{self, mix};

/// Every scene is this many cells.
pub const WIDTH: u16 = 26;
pub const HEIGHT: u16 = 8;

/// The same in pixels.
const W: i32 = 26;
const H: i32 = 16;

/// How long the confetti falls.
pub const PARTY: Duration = Duration::from_millis(1600);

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
        let size = (W * H) as usize;
        Self { pixels: vec![None; size], solid: vec![false; size] }
    }

    fn at(x: i32, y: i32) -> Option<usize> {
        ((0..W).contains(&x) && (0..H).contains(&y)).then_some((y * W + x) as usize)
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
        let at = Self::at(x.round() as i32, y.round() as i32);
        if let Some(pixel) = at.and_then(|at| self.pixels.get_mut(at)) {
            *pixel = Some(mix(pixel.unwrap_or(theme::back()), colour, strength));
        }
    }

    /// A picture of letters, each a colour of `paint`; a dot is nothing.
    fn sprite(&mut self, x: i32, y: i32, rows: &[&str], paint: &Paint) {
        for (dy, row) in (0..).zip(rows) {
            for (dx, c) in (0..).zip(row.chars()) {
                if let Some(colour) = paint.colour(c) {
                    self.dot(x + dx, y + dy, colour);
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
                if !solid(x, y) && near.iter().any(|(dx, dy)| solid(x + dx, y + dy)) {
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
                let Some(cell) = buffer.cell_mut((area.x + x, area.y + y)) else { continue };
                match (pixel(x, 2 * y), pixel(x, 2 * y + 1)) {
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

/// A number from 0 to 1 that only depends on `n`.
fn chance(n: i32, salt: f32) -> f32 {
    ((n as f32 + 1.0) * salt).sin().abs() * 97.0 % 1.0
}

/// From 0 to 1 without a jolt at either end.
fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * 2.0f32.mul_add(-x, 3.0)
}

/// Things that rise from (`x`, `y`) and fade, `count` of them, over `high`.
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
        let sway = (way * 5.0 + n as f32).sin() * 1.3;
        let x = (chance(n, 78.2) - 0.5).mul_add(wide, from.0) + sway;
        canvas.glow(x, way.mul_add(-high, from.1), colour, (1.0 - way) * 0.8);
    }
}

/// Stars that come and go in the upper part.
fn stars(canvas: &mut Canvas, t: f32, colour: Color) {
    for n in 0..9 {
        let shine = (t * 1.3 + chance(n, 3.1) * TAU).sin();
        let (x, y) = (chance(n, 41.7) * W as f32, chance(n, 7.7) * 11.0);
        canvas.glow(x, y, colour, shine * 0.8);
    }
}

/// A pot that simmers: the lid hops, and carrots and peas jump.
fn pot(canvas: &mut Canvas, t: f32, body: Color) {
    let paint = Paint::new(body, GOLD, t);
    rise(canvas, t, (13.0, 5.0), 14.0, 6.0, 9, theme::text());
    let boil = t.rem_euclid(2.6);
    for (n, colour) in (0..).zip([CARROT, LEAF, GOLD]) {
        let way = boil / 0.9 - n as f32 * 0.12;
        if (0.0..1.0).contains(&way) {
            let x = (n as f32 - 1.0).mul_add(7.0 * way, 13.0);
            let y = 6.0 - (way * std::f32::consts::PI).sin() * 6.0;
            canvas.dot(x.round() as i32, y.round() as i32, colour);
            canvas.dot(x.round() as i32 + 1, y.round() as i32, mix(colour, INK, 0.2));
        }
    }
    let hop = i32::from(boil < 0.75) + i32::from((0.12..0.5).contains(&boil));
    let tilt = i32::from((0.1..0.3).contains(&boil));
    #[rustfmt::skip]
    canvas.sprite(4 + tilt, 4 - hop, &[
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
fn laptop(canvas: &mut Canvas, t: f32, body: Color) {
    let paint = Paint::new(mix(body, INK, 0.72), body, t);
    let turn = t.rem_euclid(5.0) / 5.0;
    let done = turn > 0.7;
    let bob = i32::from(done && (t * 5.0).sin() > 0.0);
    #[rustfmt::skip]
    canvas.sprite(3, 1 - bob + 1, &[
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
    let top = 4 - bob;
    let lit = mix(body, WHITE, 0.45);
    for x in [8, 17] {
        if done {
            // Pleased: eyes like little roofs.
            for (dx, dy) in [(-1, 1), (0, 0), (1, 1)] {
                canvas.dot(x + dx, top + dy, lit);
            }
        } else {
            canvas.dot(x, top + 1, lit);
            if !paint.blink {
                canvas.dot(x, top, lit);
            }
        }
    }
    for x in 11..=14 {
        let corner = x == 11 || x == 14;
        canvas.dot(x, top + if corner { 2 } else { 3 }, if done { PINK } else { lit });
    }
    let full = smooth(turn / 0.65) * 16.0;
    for x in 0..16 {
        let share = (full - x as f32).clamp(0.12, 1.0);
        let colour = mix(theme::hue(1), theme::hue(5), x as f32 / 16.0);
        canvas.dot(5 + x, top + 5, mix(paint.body, colour, share));
    }
    if done {
        for n in 0..10 {
            let way = (turn - 0.7) / 0.3;
            let angle = n as f32 / 10.0 * TAU;
            let far = 5.0 + way * 9.0;
            let (x, y) = (13.0 + angle.cos() * far, 6.0 + angle.sin() * far * 0.7);
            canvas.glow(x, y, theme::hue(n as usize), (1.0 - way) * 0.9);
        }
    }
}

/// An oyster that opens, and the pearl looks out.
fn oyster(canvas: &mut Canvas, t: f32, body: Color) {
    let paint = Paint::new(body, theme::hue(5), t);
    let turn = t.rem_euclid(6.0) / 6.0;
    let open = smooth(turn / 0.18) * smooth((0.92 - turn) / 0.14);
    let lift = (open * 6.0).round() as i32;
    rise(canvas, t, (13.0, 15.0), 26.0, 15.0, 10, theme::hue(1));
    // Inside it is dark, and rosy at the back.
    for y in 0..lift {
        let inset = i32::from(y == 0);
        for x in 3 + inset..23 - inset {
            let depth = y as f32 / lift.max(1) as f32;
            canvas.dot(x, 11 - lift + y, mix(mix(PINK, INK, 0.65), PINK, depth * 0.5));
        }
    }
    if lift > 2 {
        let pearl = Paint::new(WHITE, GREY, t + 1.0);
        let up = 11 - lift.min(5);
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
    canvas.sprite(2, 7 - lift, &[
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
        canvas.sprite(x.round() as i32 - 4, y.round() as i32 - 2, &rows, &paint);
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
    let look = (round.cos() * 1.4).round() as i32;
    let up = i32::from(behind);
    for eye in [9, 15] {
        for dy in 0..2 {
            canvas.dot(eye + look, 10 + dy - up, INK);
        }
    }
    let near = !behind && (x - 13.0).abs() < 7.0;
    for dx in 0..2 {
        canvas.dot(12 + dx, 12, if near { theme::bad() } else { INK });
        if near {
            canvas.dot(12 + dx, 13, INK);
        }
    }
    if !behind {
        bat(canvas);
    }
}

/// A plate with a sprig in the wind, on a line of colours.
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
        let lean = (wind * (9 - n) as f32 / 4.5).round() as i32;
        canvas.sprite(5 + lean, n, &[row], &paint);
    }
    // A flower in the tab's colour, and its petals on the wind.
    let lean = (wind * 1.4).round() as i32;
    for (dx, dy, c) in [(0, 0, 'y'), (1, 0, 'a'), (-1, 0, 'a'), (0, 1, 'a'), (0, -1, 'a')] {
        canvas.dot(13 + lean + dx, 2 + dy, paint.colour(c).unwrap_or(body));
    }
    for n in 0..6 {
        let way = (t * 0.22 + chance(n, 5.3)).fract();
        let x = way.mul_add(30.0, -2.0);
        let y = chance(n, 9.1).mul_add(7.0, way * 4.0) + (t * 2.0 + n as f32).sin();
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
        let colour = theme::band(x as f32 / 5.0 - t * 1.6);
        canvas.dot(x, 14, colour);
        canvas.glow(x as f32, 15.0, colour, 0.35);
    }
}

/// A letter comes down by parachute, between the clouds.
fn letter(canvas: &mut Canvas, t: f32, body: Color) {
    for n in 0..3 {
        let speed = chance(n, 4.4).mul_add(2.0, 2.0);
        let x = (chance(n, 8.8) * 40.0 - t * speed).rem_euclid(40.0) - 8.0;
        let y = [3.0, 9.0, 13.0].get(n as usize).copied().unwrap_or(3.0);
        for (dx, dy) in [(1, 0), (2, 0), (3, 0), (0, 1), (1, 1), (2, 1), (3, 1), (4, 1), (5, 1)] {
            canvas.glow(x + dx as f32, y + dy as f32, theme::text(), 0.22);
        }
    }
    let sway = (t * 1.4).sin();
    let x = 5 + (sway * 3.0).round() as i32;
    let y = ((t * 0.9).sin() * 1.4).round() as i32 + 1;
    let hang = x + 2 - (sway * 1.6).round() as i32;
    #[rustfmt::skip]
    canvas.sprite(x, y, &[
        ".....aawwoo.....",
        "...aaawwwwooo...",
        "..aaaawwwwoooo..",
        ".aaaaawwwwooooo.",
        ".a..aa.ww.oo..o.",
    ], &Paint::new(body, theme::hue(6), t));
    for n in 0..3 {
        let share = (n + 1) as f32 / 4.0;
        let line = |from: i32, to: i32| (to - from) as f32 * share + from as f32;
        let colour = mix(theme::back(), theme::text(), 0.6);
        canvas.dot(line(x + 1, hang + 1).round() as i32, y + 5 + n, colour);
        canvas.dot(line(x + 14, hang + 10).round() as i32, y + 5 + n, colour);
    }
    #[rustfmt::skip]
    canvas.sprite(hang, y + 8, &[
        "caaaaaaaaaac",
        "acaaeaaeaaca",
        "aacafaafacaa",
        "apaccmmccapa",
        "aaaaaccaaaaa",
        "cccccccccccc",
    ], &Paint::new(GOLD, GOLD, t));
}

/// A plug and its socket find each other, and there is light.
fn plug(canvas: &mut Canvas, t: f32, body: Color) {
    let turn = t.rem_euclid(4.4) / 4.4;
    let near = smooth(turn / 0.3) * smooth((1.0 - turn) / 0.16);
    let joined = near > 0.97;
    let apart = ((1.0 - near) * 5.0).round() as i32;
    let shake = i32::from(joined && turn < 0.4 && (t * 40.0).sin() > 0.0);
    let (left, right) = (4 - apart, 14 + apart);
    let other = theme::hue(3);
    // The leads, and what runs through them once they meet.
    for x in 0..W {
        if x < left + 1 || x > right + 7 {
            let y = 9.0 + (x as f32 * 0.7 + t * 2.0).sin() * 1.2;
            let pulse = joined && (x as f32 / 3.0 - t * 9.0).sin() > 0.3;
            let lead = mix(theme::back(), theme::text(), 0.5);
            canvas.dot(x, y.round() as i32, if pulse { GOLD } else { lead });
        }
    }
    let mut paint = Paint::new(body, GREY, t);
    paint.blink |= joined && turn < 0.36;
    #[rustfmt::skip]
    canvas.sprite(left, 5 - shake, &[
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
    canvas.sprite(right, 5 - shake, &[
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
            let angle = n as f32 / 14.0 * TAU + chance(n, 6.6);
            let far = smooth(way * 1.6) * (6.0 + chance(n, 2.2) * 7.0);
            let (x, y) = (13.0 + angle.cos() * far, 8.0 + angle.sin() * far * 0.8);
            let colour = if n % 2 == 0 { GOLD } else { theme::hue(n as usize) };
            canvas.glow(x, y, colour, 1.0 - way);
        }
        #[rustfmt::skip]
        let heart = [
            "aa.aa",
            "aaaaa",
            ".aaa.",
            "..a..",
        ];
        let up = (way * 3.0).round() as i32;
        canvas.sprite(11, 3 - up, &heart, &Paint::new(mix(PINK, theme::bad(), 0.4), GOLD, 1.0));
    }
}

/// How many scenes there are.
pub const SCENES: usize = 7;

/// Draws a scene at this moment, in the colour of the tab in sight: the
/// pot, a laptop, an oyster, a garlic bulb, a sprig, a letter, a plug.
pub fn draw(buffer: &mut Buffer, area: Rect, scene: usize, since: Duration) {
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
pub const TITLE: (u16, u16) = (39, 4);

/// The name in big letters, in every colour, a wave running through it.
pub fn title(buffer: &mut Buffer, area: Rect, since: Duration) {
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
    let mut pixels = [[None; TITLE.0 as usize]; TITLE.1 as usize * 2];
    for (n, letter) in NAME.iter().filter_map(|at| LETTERS.get(*at)).enumerate() {
        let wave = ((t * 2.4 - n as f32 * 0.7).sin() + 1.0).round() as usize;
        for (y, row) in letter.iter().enumerate() {
            for (x, _) in row.chars().enumerate().filter(|(_, c)| *c == '#') {
                let x = n * 5 + x;
                let colour = theme::band(x as f32 / 7.0 - t * 0.8);
                let colour = mix(colour, theme::text(), 0.3 - y as f32 * 0.1);
                if let Some(pixel) = pixels.get_mut(y + wave).and_then(|row| row.get_mut(x)) {
                    *pixel = Some(colour);
                }
            }
        }
    }
    for (y, pair) in (0..area.height).zip(pixels.chunks(2)) {
        let [upper, lower] = pair else { continue };
        for (x, (up, low)) in (0..area.width).zip(upper.iter().zip(lower)) {
            let Some(cell) = buffer.cell_mut((area.x + x, area.y + y)) else { continue };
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
pub fn confetti(buffer: &mut Buffer, area: Rect, since: Duration) {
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
        let place = (area.x + x as u16, area.y + y as u16);
        let Some(cell) = buffer.cell_mut(place).filter(|cell| cell.symbol() == " ") else {
            continue;
        };
        let piece = PIECES.get((n as usize + (t * 12.0) as usize) % PIECES.len());
        let colour = mix(theme::back(), theme::hue(n as usize), left * 2.0);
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
