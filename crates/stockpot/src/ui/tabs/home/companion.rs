//! The sous as the screen holds it: which one this machine has, what the
//! snapshot tells it about the day, and how it is drawn in a corner.
//!
//! Nothing here writes. The sous is read from its file when the page is
//! shown and now and then after that; changing it is a command's job.

use std::time::Duration;

use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use sous::{Ci, Colour, Facts, Mood, Place, Seed, Sous, Today};

use crate::{
    num,
    snapshot::{Day, Snapshot},
    theme,
    ui::{
        kit::{
            draw::{faint, muted, strong},
            text::{cells, clip, fold},
        },
        view::Cx,
    },
};

/// How many columns the sous takes when it is drawn whole and has all the
/// room it likes: its words, a gap, the sprite and a margin.
pub(super) const CORNER: u16 = 46;

/// The fewest columns it can stand in with its words beside it. With less,
/// they would be a column of single ones.
pub(super) const NARROW: u16 = 36;

/// How many columns it stands in without its words: a gap, the sprite and a
/// margin.
pub(super) const ALONE: u16 = 15;

/// How many rows the sous takes when it stands.
pub(super) const TALL: u16 = 4;

/// The fewest cells worth saying anything in.
const WORTH: usize = 12;

/// How often the file and the clock are read again while the page is up.
const AGAIN: Duration = Duration::from_secs(60);

/// The colour a sous's colour is on the screen: the theme's hue in that slot,
/// so that it changes with the theme like everything else.
pub(super) fn paint(colour: Colour) -> Color {
    match colour {
        Colour::Paprika => theme::hue(0),
        Colour::Blueberry => theme::hue(1),
        Colour::Basil => theme::hue(2),
        Colour::Saffron => theme::hue(3),
        Colour::Plum => theme::hue(4),
        Colour::Mint => theme::hue(5),
        Colour::Rhubarb => theme::hue(6),
        Colour::Cream => theme::text(),
    }
}

/// Whole minutes out of a count that may be anything.
fn whole(minutes: f64) -> u32 {
    if minutes.is_finite() && minutes > 0.0 { num::f64_to_u32(minutes.min(100_000.0)) } else { 0 }
}

/// How many days before today went by without work, when the week shows a
/// worked day to count from. A week with no work in it says nothing.
fn away(week: &[Day]) -> u32 {
    let before = week.len().saturating_sub(1);
    let idle = week.iter().take(before).rev().take_while(|day| day.minutes < 1.0).count();
    if idle == before { 0 } else { u32::try_from(idle).unwrap_or(0) }
}

/// `text` folded into at most `rows` rows of `width` cells. When there was
/// more to say than fits, the last row ends in an ellipsis.
fn folded(text: &str, width: usize, rows: usize) -> Vec<String> {
    let mut all = fold(text, width);
    if rows == 0 {
        return Vec::new();
    }
    if all.len() > rows {
        // Two rows or more on one: too long by the way they were folded, so
        // the cut is always marked.
        let rest = all.split_off(rows.saturating_sub(1)).join(" ");
        all.push(rest);
    }
    all.into_iter().map(|row| clip(&row, width)).collect()
}

/// What the snapshot tells a sous about the day. Before the first look
/// nothing is known but the hour.
pub(super) fn facts(snapshot: &Snapshot, looked: bool, hour: u8) -> Facts {
    if !looked {
        return Facts { hour, ..Facts::default() };
    }
    let waiting = snapshot.toolchain.due.len().saturating_add(snapshot.laptop.firmware.len());
    Facts {
        hour,
        ci: match snapshot.ci.verdict.as_str() {
            "passing" => Ci::Passing,
            "failing" => Ci::Failing,
            "running" => Ci::Running,
            _ => Ci::Unknown,
        },
        worked: Some(whole(snapshot.time.minutes)),
        target: snapshot.time.target_minutes.and_then(|target| u32::try_from(target).ok()),
        backup: Some(snapshot.laptop.backup.recent),
        updates: u32::try_from(waiting).unwrap_or(u32::MAX),
        away: away(&snapshot.time.week),
    }
}

/// This machine's sous, and the time of day as it was last read.
pub(super) struct Companion {
    place: Place,
    clock: fn() -> Today,
    /// The sous, as its file last said.
    pub sous: Sous,
    /// The day and the hour.
    pub today: Today,
    /// When the file and the clock were last read, on the screen's clock.
    read: Duration,
}

impl Default for Companion {
    fn default() -> Self {
        // A test never reads the real home: it gets a sous of its own.
        let place = if cfg!(test) {
            Place { seed: Seed::of("a test kitchen"), file: None }
        } else {
            Place::here()
        };
        Self::at(place, Today::now)
    }
}

impl Companion {
    /// The sous of `place`, with `clock` to tell the time by.
    pub(super) fn at(place: Place, clock: fn() -> Today) -> Self {
        Self { sous: Sous::load(&place), today: clock(), place, clock, read: Duration::ZERO }
    }

    /// Another hold on the same sous, for a page of its own.
    pub(super) fn again(&self) -> Self {
        Self::at(self.place.clone(), self.clock)
    }

    /// Reads the file and the clock again.
    pub(super) fn look(&mut self) {
        self.sous = Sous::load(&self.place);
        self.today = (self.clock)();
    }

    /// Reads them again if it has been a while. Whether anything changed.
    pub(super) fn keep_up(&mut self, cx: &Cx<'_>) -> bool {
        if cx.clock.saturating_sub(self.read) < AGAIN {
            return false;
        }
        self.read = cx.clock;
        let before = (self.sous.clone(), self.today);
        self.look();
        before != (self.sous.clone(), self.today)
    }

    /// How it feels about what the screen knows.
    pub(super) fn mood(&self, cx: &Cx<'_>) -> Mood {
        self.sous.mood(&facts(cx.snapshot, cx.looked, self.today.hour))
    }

    /// The frame to draw now: it moves a little, unless motion is off.
    pub(super) fn pose(&self, cx: &Cx<'_>) -> sous::Frame {
        let mood = self.mood(cx);
        if cx.motion { mood.pose(cx.clock) } else { mood.frame() }
    }

    /// What it has to say now. Empty for a quiet sous.
    pub(super) fn line(&self, cx: &Cx<'_>) -> &'static str {
        self.sous.line(self.mood(cx), &self.today)
    }

    /// The sprite's rows, in its colour.
    pub(super) fn sprite(&self, cx: &Cx<'_>) -> Vec<Line<'static>> {
        let drawn = self.sous.sprite(self.pose(cx));
        let style = Style::new().fg(paint(drawn.colour));
        drawn.lines.into_iter().map(|row| Line::from(Span::styled(row, style))).collect()
    }

    /// The face, in its colour.
    pub(super) fn face(&self, cx: &Cx<'_>) -> Span<'static> {
        let drawn = self.sous.face(self.pose(cx));
        Span::styled(drawn.lines.concat(), Style::new().fg(paint(drawn.colour)))
    }

    /// Draws it standing in `area`, [`TALL`] rows of it: the sprite at the
    /// right, and to its left its name, its mood and what it says, when
    /// `area` is [`NARROW`] or wider. In [`ALONE`] columns it is the sprite
    /// alone. Gives back where the sprite went, for the mouse.
    pub(super) fn whole(&self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) -> Rect {
        let wide = u16::try_from(sous::sprite::WIDTH).unwrap_or(11).min(area.width);
        let sprite = Rect {
            x: area.right().saturating_sub(wide.saturating_add(2)).max(area.x),
            width: wide,
            ..area
        };
        f.render_widget(Paragraph::new(self.sprite(cx)), sprite);

        let words = Rect { width: sprite.x.saturating_sub(area.x).saturating_sub(2), ..area };
        let room = usize::from(words.width);
        if room < WORTH {
            return sprite;
        }
        let name = clip(&self.sous.name, room);
        let mood = self.mood(cx).name();
        let fits = cells(&name).saturating_add(cells(mood)).saturating_add(2) <= room;
        let mut lines = vec![Line::from(vec![
            strong(name),
            faint(if fits { format!("  {mood}") } else { String::new() }),
        ])];
        let said = self.line(cx);
        if !said.is_empty() {
            let rows = usize::from(area.height.saturating_sub(1));
            let said = folded(&format!("\"{said}\""), room, rows);
            lines.extend(said.into_iter().map(|row| Line::from(muted(row))));
        }
        f.render_widget(Paragraph::new(lines).alignment(Alignment::Right), words);
        sprite
    }

    /// What it says, on one row of at most `room` cells. Nothing when it is
    /// quiet, or when there is too little room to say anything in.
    pub(super) fn said(&self, cx: &Cx<'_>, room: usize) -> Vec<Span<'static>> {
        let said = self.line(cx);
        if said.is_empty() || room < WORTH {
            return Vec::new();
        }
        vec![muted(clip(said, room))]
    }

    /// The sous on one row, at most `room` cells: what it says, then its
    /// face. With little room the words go first, and with none so does the
    /// face.
    pub(super) fn brief(&self, cx: &Cx<'_>, room: usize) -> Vec<Span<'static>> {
        let face = self.face(cx);
        let wide = cells(face.content.as_ref());
        if room < wide {
            return Vec::new();
        }
        let mut spans = self.said(cx, room.saturating_sub(wide.saturating_add(2)));
        if !spans.is_empty() {
            spans.push(Span::raw("  "));
        }
        spans.push(face);
        spans
    }
}

#[cfg(test)]
pub(super) mod tests {
    use jiff::civil::Date;

    use super::*;
    use crate::ui::tabs;

    /// A clock stopped at one in the afternoon.
    pub(crate) fn noon() -> Today {
        Today::at(Date::constant(2026, 12, 27), 13)
    }

    /// A clock stopped at three in the morning.
    pub(crate) fn night() -> Today {
        Today::at(Date::constant(2026, 12, 27), 3)
    }

    /// A sous with no file, at a time of the test's choosing.
    pub(crate) fn companion(clock: fn() -> Today) -> Companion {
        Companion::at(Place { seed: Seed::of("a test kitchen"), file: None }, clock)
    }

    fn day(minutes: f64) -> Day {
        Day { date: String::new(), minutes }
    }

    #[test]
    fn the_snapshot_becomes_facts_only_once_it_has_been_looked_at() {
        let mut s = Snapshot::default();
        s.ci.verdict = "failing".into();
        s.time.minutes = 61.7;
        s.time.target_minutes = Some(240);
        s.laptop.backup.recent = true;
        s.toolchain.due = vec!["go".into(), "uv".into()];
        s.laptop.firmware = vec![freezer::Update::default()];
        s.time.week = vec![day(50.0), day(0.0), day(0.0), day(0.4), day(61.7)];
        assert_eq!(facts(&s, false, 9), Facts { hour: 9, ..Facts::default() });
        assert_eq!(
            facts(&s, true, 9),
            Facts {
                hour: 9,
                ci: Ci::Failing,
                worked: Some(61),
                target: Some(240),
                backup: Some(true),
                updates: 3,
                away: 3,
            }
        );
        s.ci.verdict = "passing".into();
        assert_eq!(facts(&s, true, 9).ci, Ci::Passing);
        s.ci.verdict = "who knows".into();
        assert_eq!(facts(&s, true, 9).ci, Ci::Unknown);
        s.time.minutes = f64::NAN;
        s.time.target_minutes = Some(-5);
        assert_eq!((facts(&s, true, 9).worked, facts(&s, true, 9).target), (Some(0), None));
    }

    #[test]
    fn days_away_are_counted_back_from_yesterday_to_the_last_day_of_work() {
        assert_eq!(away(&[]), 0);
        assert_eq!(away(&[day(30.0)]), 0);
        assert_eq!(away(&[day(30.0), day(20.0)]), 0);
        assert_eq!(away(&[day(30.0), day(0.0), day(0.0), day(5.0)]), 2);
        // A week with no work in it is a week nobody measured.
        assert_eq!(away(&[day(0.0), day(0.0), day(0.0), day(0.0)]), 0);
    }

    #[test]
    fn it_feels_what_the_snapshot_says_and_stands_still_when_asked_to() {
        let mut s = Snapshot::default();
        s.laptop.backup.recent = true;
        let mut cx = tabs::test_cx(&s);
        let pal = companion(noon);
        assert_eq!(pal.mood(&cx), Mood::Steady);
        assert!(sous::lines::pool(sous::Manner::Warm, Mood::Steady).contains(&pal.line(&cx)));

        let mut red = s.clone();
        red.ci.verdict = "failing".into();
        cx.snapshot = &red;
        assert_eq!(pal.mood(&cx), Mood::Alarmed);
        assert_eq!(pal.pose(&cx), sous::Frame::Worried);
        // Before the first look nobody knows that CI is red.
        cx.looked = false;
        assert_eq!(pal.mood(&cx), Mood::Steady);
        cx.looked = true;
        assert_eq!(companion(night).mood(&cx), Mood::Asleep);

        // The clock moves it; with motion off it holds one frame.
        cx.snapshot = &s;
        cx.clock = Duration::from_millis(4200);
        assert_eq!(pal.pose(&cx), sous::Frame::Blink);
        cx.motion = false;
        assert_eq!(pal.pose(&cx), sous::Frame::Idle);
    }

    #[test]
    fn one_row_of_it_gives_up_the_words_first_and_then_the_face() {
        let s = Snapshot::default();
        let cx = tabs::test_cx(&s);
        let pal = companion(noon);
        let text = |room| {
            pal.brief(&cx, room).iter().map(|span| span.content.to_string()).collect::<String>()
        };
        let face = pal.sous.face(pal.pose(&cx)).lines.concat();
        assert!(text(80).ends_with(&face) && text(80).contains(pal.line(&cx)), "{}", text(80));
        for room in 0..80 {
            assert!(cells(&text(room)) <= room, "{room}: {}", text(room));
        }
        assert_eq!(text(cells(&face) + 6), face);
        assert_eq!(text(cells(&face) - 1), "");
    }

    #[test]
    fn every_colour_is_one_of_the_themes_own() {
        use sous::Choice as _;
        for colour in Colour::ALL {
            assert!(matches!(paint(*colour), Color::Rgb(..)), "{colour:?}");
        }
        assert_eq!(paint(Colour::Cream), theme::text());
    }

    #[test]
    fn it_reads_its_file_again_when_shown_and_now_and_then() {
        let dir = tempfile::tempdir().unwrap();
        let place = Place::at(Seed::of("a test kitchen"), dir.path().join("sous.json"));
        let mut pal = Companion::at(place.clone(), noon);
        assert_eq!(pal.sous.hat, sous::Hat::None);
        place.keep(sous::Key::Hat, Some("lid")).unwrap();
        let s = Snapshot::default();
        let mut cx = tabs::test_cx(&s);
        // Too soon to read again.
        cx.clock = Duration::from_secs(20);
        assert!(!pal.keep_up(&cx));
        assert_eq!(pal.sous.hat, sous::Hat::None);
        cx.clock = Duration::from_secs(61);
        assert!(pal.keep_up(&cx));
        assert_eq!(pal.sous.hat, sous::Hat::Lid);
        assert!(!pal.keep_up(&cx));
        place.keep(sous::Key::Hat, Some("toque")).unwrap();
        pal.look();
        assert_eq!(pal.again().sous.hat, sous::Hat::Toque);
    }
}
