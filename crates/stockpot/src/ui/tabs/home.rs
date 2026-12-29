//! The Home tab: what needs you, and the day at a glance.
//!
//! At the top, the things worth doing something about, worst first, each
//! leading to the tab that deals with it. Under that, the board: time, the
//! pull request, and everything else in a line each. In the corner, the
//! sous this machine got, with something to say about the day; `s` opens its
//! own page. It takes the room that is left over and never a row the list
//! of what needs you would have had.

mod companion;
mod room;

use std::time::Duration;

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::{Alignment, Rect},
    text::Line,
    widgets::Paragraph,
};

use self::{companion::Companion, room::Room};
use super::{
    menu::Menu,
    station::{self, Step},
};
use crate::{
    board,
    snapshot::Snapshot,
    ui::{
        art,
        kit::{
            draw::{Row, centred, faint, heading, mark, muted, spinner, toned, top},
            rows::Rows,
            sections::Sections,
            task::Task,
            text::cells,
        },
        view::{Act, Cx, Hint, Reply, Tone, View, hint},
    },
};

/// A few words about the tab, over its list of commands.
pub(crate) const ABOUT: &str = "What needs you, worst first, and the day at a glance. The sous in the \
                         corner is this machine's own: press s on the first page to visit it, or \
                         run its commands from here.";

/// The picture that goes with the tab.
pub(crate) const SCENE: usize = 0;

/// How long a look at the set-up stays good enough.
const FRESH: Duration = Duration::from_secs(30);

/// How many rows the board needs under the list before it is drawn.
const BOARD: u16 = 14;

/// How many columns the list of what needs you keeps, at the least, when the
/// sous stands beside it with its words.
const LIST: u16 = 58;

/// The same when the sous stands there without its words.
const LEAN: u16 = 50;

/// What is drawn under the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Under {
    /// The board: time, the pull request, the rest.
    Board,
    /// The picture.
    Picture,
    /// Nothing fits.
    Nothing,
}

/// What `height` rows of a page `width` wide have room for under the list.
const fn under(height: u16, width: u16, looked: bool) -> Under {
    if height >= BOARD && looked {
        Under::Board
    } else if height >= art::HEIGHT && width >= art::WIDTH {
        Under::Picture
    } else {
        Under::Nothing
    }
}

/// A page as the sous sees it: how big it is, and what the list on it needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Page {
    /// How wide the page is.
    width: u16,
    /// How tall, under the banner.
    height: u16,
    /// How many rows the list wants.
    wanted: u16,
    /// How many columns its longest row takes when nothing of it is cut.
    longest: u16,
    /// Whether the machine has been looked at, which the board waits for.
    looked: bool,
}

/// How many columns the sous gets when it stands in the corner of a page, if
/// it stands there at all: [`companion::NARROW`] or more with its words,
/// [`companion::ALONE`] without. It gives way to everything else on the
/// page. It takes no column a row of the list would have filled, and it is
/// not drawn when the rows it adds would cost the board or the picture their
/// place: then it makes do with the heading's row.
fn corner(page: Page) -> Option<u16> {
    let spare = |least: u16| page.width.saturating_sub(page.longest.max(least));
    let wide = if spare(LIST) >= companion::NARROW {
        spare(LIST).min(companion::CORNER)
    } else if spare(LEAN) >= companion::ALONE {
        companion::ALONE
    } else {
        return None;
    };
    let rows = page.wanted.max(companion::TALL.saturating_sub(1));
    let left = |rows: u16| {
        under(page.height.saturating_sub(rows.saturating_add(2)), page.width, page.looked)
    };
    (page.height > companion::TALL && left(rows) == left(page.wanted)).then_some(wide)
}

/// One thing worth doing something about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Need {
    /// How badly.
    pub tone: Tone,
    /// What it is.
    pub text: String,
    /// The tab that deals with it.
    pub tab: &'static str,
}

impl Need {
    /// How many columns its row takes when nothing of it is cut: the mark,
    /// the words, a gap, the tab's name and the margins.
    fn cells(&self) -> usize {
        cells(&self.text).saturating_add(cells(self.tab)).saturating_add(7)
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

/// What the machine asks for, worst first.
pub(crate) fn needs(s: &Snapshot, looked: bool, steps: &[Step]) -> Vec<Need> {
    let mut found = Vec::new();
    let mut add = |tone, tab, text: String| found.push(Need { tone, text, tab });
    if looked {
        if s.ci.verdict == "failing" {
            let jobs = count(s.ci.failed.len().max(1), "CI job is failing", "CI jobs are failing");
            add(Tone::Bad, super::REPOS, jobs);
        }
        if s.drops.dead > 0 {
            let drops = count(s.drops.dead, "drop was not delivered", "drops were not delivered");
            add(Tone::Bad, super::DROPS, drops);
        }
    }
    for step in steps.iter().filter(|step| !step.ready) {
        match step.name {
            station::CLAUDE_CODE => {
                add(Tone::Warn, super::CLAUDE, "Claude Code is not connected yet".to_owned());
            }
            "GitHub" => add(Tone::Bad, super::STATION, "No GitHub token".to_owned()),
            "Short names" => {
                add(Tone::Plain, super::STATION, format!("Short names: {}", step.detail));
            }
            // The snapshot says these better, or nothing here can change them.
            _ => {}
        }
    }
    if looked {
        if !s.laptop.firmware.is_empty() {
            let waiting = s.laptop.firmware.len();
            let text = count(waiting, "firmware update waits", "firmware updates wait");
            add(Tone::Warn, super::HARDWARE, text);
        }
        if !s.laptop.backup.recent {
            let text = format!("No recent backup: {}", s.laptop.backup.brief);
            add(Tone::Warn, super::BACKUPS, text);
        }
        if !s.toolchain.due.is_empty() {
            let due = s.toolchain.due.len();
            let text =
                count(due, "tool is due a check for updates", "tools are due a check for updates");
            add(Tone::Warn, super::SOFTWARE, text);
        }
        if s.pins.unpinned > 0 {
            let text = count(s.pins.unpinned, "action is not pinned", "actions are not pinned");
            add(Tone::Warn, super::REPOS, text);
        }
    }
    let rank = |tone: Tone| match tone {
        Tone::Bad => 0,
        Tone::Warn => 1,
        Tone::Plain | Tone::Good => 2,
    };
    found.sort_by_key(|need| rank(need.tone));
    found
}

/// The tab's first page: what needs you, and then its commands.
pub(crate) fn page() -> Box<dyn View> {
    let commands = Menu::new(super::HOME, ABOUT, SCENE);
    Box::new(Sections::new("Home", vec![Box::new(Home::default()), Box::new(commands)]))
}

/// The page itself.
#[derive(Default)]
struct Home {
    steps: Task<Vec<Step>>,
    rows: Rows,
    list: Rect,
    /// This machine's sous.
    pal: Companion,
    /// Where the sous was drawn, for the mouse.
    corner: Rect,
}

impl Home {
    /// The sous's own page, on top of this one.
    fn visit(&self) -> Act {
        Act::Push(Box::new(Room::new(self.pal.again())))
    }

    fn needs(&self, cx: &Cx<'_>) -> Vec<Need> {
        needs(cx.snapshot, cx.looked, self.steps.get().map_or(&[], Vec::as_slice))
    }

    fn go(&self, cx: &Cx<'_>) -> Act {
        self.needs(cx).get(self.rows.at).map_or(Act::None, |need| Act::Go(need.tab))
    }

    /// Whether everything that is looked at has been.
    const fn known(&self, cx: &Cx<'_>) -> bool {
        cx.looked && self.steps.get().is_some()
    }
}

impl View for Home {
    fn title(&self) -> String {
        "Today".to_owned()
    }

    fn hints(&self, cx: &Cx<'_>) -> Vec<Hint> {
        let mut hints = Vec::new();
        if !self.needs(cx).is_empty() {
            hints.push(hint("↑↓", "move"));
            hints.push(hint("enter", "go there"));
        }
        hints.push(hint("s", "your sous"));
        hints.push(hint("r", "look again"));
        hints
    }

    // One page drawn from its top to its bottom: each part places the next.
    #[allow(clippy::too_many_lines)]
    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let needs = self.needs(cx);
        self.rows.fit(needs.len());
        let since = if cx.motion { cx.clock } else { Duration::ZERO };

        // The name in big letters, when there is room to be generous.
        let tall = area.height >= 30 && area.width >= art::TITLE.0.saturating_add(4);
        let (banner, rest) = top(area, if tall { art::TITLE.1.saturating_add(3) } else { 1 });
        if tall {
            let place = centred(
                Rect::new(banner.x, banner.y.saturating_add(1), banner.width, art::TITLE.1),
                art::TITLE.0,
                art::TITLE.1,
            );
            art::title(f.buffer_mut(), place, since);
            let under_title = banner.y.saturating_add(art::TITLE.1).saturating_add(1);
            let under = Rect::new(banner.x, under_title, banner.width, 1);
            let line = Line::from(muted("the machine you work on, on one screen"));
            f.render_widget(Paragraph::new(line).alignment(Alignment::Center), under);
        }

        // What needs you: as many rows as there are, within reason. The sous
        // stands beside them when that costs them nothing; its rows are the
        // heading's and the three under it.
        let wanted = u16::try_from(needs.len().clamp(1, 7)).unwrap_or(7);
        let longest = needs.iter().map(Need::cells).max().unwrap_or(0);
        let stood = corner(Page {
            width: rest.width,
            height: rest.height,
            wanted,
            longest: u16::try_from(longest).unwrap_or(u16::MAX),
            looked: cx.looked,
        });
        let rows = if stood.is_some() { wanted.max(companion::TALL - 1) } else { wanted };
        let (block, below) = top(rest, rows.saturating_add(2));
        let (name, list) = top(block, 1);
        let mut title = heading("  what needs you");
        if !self.known(cx) || cx.looking || self.steps.running() {
            title.spans.push(faint(format!("  {} looking", spinner(cx.clock))));
        } else if !needs.is_empty() {
            title.spans.push(faint(format!("  {}", needs.len())));
        }
        let headed = title.spans.iter().map(|span| cells(span.content.as_ref())).sum::<usize>();
        f.render_widget(Paragraph::new(title), name);

        let wide = stood.unwrap_or(0);
        self.corner = Rect::ZERO;
        if stood.is_some() {
            let place = Rect {
                x: block.right().saturating_sub(wide),
                width: wide,
                height: block.height.min(companion::TALL),
                ..block
            };
            self.corner = self.pal.whole(f, place, cx);
        }
        // Without its words beside it, what it says goes on the heading's
        // row, in what the heading leaves. Not standing there at all, its
        // face goes with them.
        if wide < companion::NARROW {
            let taken = headed.saturating_add(4).saturating_add(usize::from(wide));
            let room = usize::from(name.width).saturating_sub(taken);
            let (spans, margin) = if stood.is_some() {
                (self.pal.said(cx, room), 0)
            } else {
                (self.pal.brief(cx, room), 2)
            };
            let across: usize = spans.iter().map(|span| cells(span.content.as_ref())).sum();
            let across = u16::try_from(across).unwrap_or(0);
            let place = Rect {
                x: name.right().saturating_sub(wide.saturating_add(across).saturating_add(margin)),
                width: across,
                height: name.height.min(1),
                ..name
            };
            f.render_widget(Paragraph::new(Line::from(spans)), place);
            if stood.is_none() {
                self.corner = place;
            }
        }
        let list = Rect { width: list.width.saturating_sub(wide), ..list };
        self.list = Rect { height: list.height.min(wanted), ..list };
        let width = usize::from(list.width);
        if needs.is_empty() {
            let line = if self.known(cx) {
                Line::from(vec![
                    faint("  "),
                    toned("✓ ", Tone::Good),
                    muted("Nothing. Go and cook."),
                ])
            } else {
                Line::from(vec![faint("  "), muted("Looking at the machine")])
            };
            f.render_widget(Paragraph::new(line), self.list);
        } else {
            let window = self.rows.window(usize::from(self.list.height));
            let lines: Vec<Line<'static>> = window
                .filter_map(|at| needs.get(at).map(|need| (at, need)))
                .map(|(at, need)| {
                    Row {
                        mark: toned(mark(need.tone), need.tone),
                        name: &need.text,
                        detail: "",
                        right: faint(need.tab),
                        picked: at == self.rows.at,
                        name_width: 0,
                    }
                    .line(width)
                })
                .collect();
            f.render_widget(Paragraph::new(lines), self.list);
        }

        // The day at a glance.
        match under(below.height, below.width, cx.looked) {
            Under::Board => board::panels(f, below, cx.snapshot),
            Under::Picture => {
                let place = centred(below, art::WIDTH, art::HEIGHT);
                art::draw(f.buffer_mut(), place, SCENE, since);
            }
            Under::Nothing => {}
        }
    }

    fn key(&mut self, key: KeyEvent, cx: &Cx<'_>) -> Act {
        if self.rows.len() > 0 && self.rows.key(key) {
            return Act::Redraw;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ') => self.go(cx),
            KeyCode::Char('s') => self.visit(),
            KeyCode::Char('r') => {
                self.steps.start(station::look);
                self.pal.look();
                Act::Refresh
            }
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, cx: &Cx<'_>) -> Act {
        let looked = self.steps.poll();
        let read = self.pal.keep_up(cx);
        if looked || read { Act::Redraw } else { Act::None }
    }

    fn reply(&mut self, reply: &Reply, _cx: &Cx<'_>) -> Act {
        // The dressing room ran something: the sous may look different now.
        if matches!(reply, Reply::Ran(room::RAN, _)) {
            self.pal.look();
            return Act::Redraw;
        }
        Act::None
    }

    fn shown(&mut self, _cx: &Cx<'_>) -> Act {
        self.steps.refresh(FRESH, station::look);
        self.pal.look();
        Act::None
    }

    fn wheel(&mut self, down: bool) {
        self.rows.wheel(down);
    }

    fn click(&mut self, x: u16, y: u16, cx: &Cx<'_>) -> Act {
        if self.corner.contains((x, y).into()) {
            return self.visit();
        }
        if !self.list.contains((x, y).into()) {
            return Act::None;
        }
        let before = self.rows.at;
        if !self.rows.click(usize::from(y.saturating_sub(self.list.y))) {
            return Act::None;
        }
        if self.rows.at == before { self.go(cx) } else { Act::Redraw }
    }

    fn busy(&self) -> bool {
        self.steps.running()
    }

    fn badge(&self, cx: &Cx<'_>) -> Option<(String, Tone)> {
        let needs = self.needs(cx);
        let worst = needs.first()?.tone;
        (worst != Tone::Plain).then(|| (needs.len().to_string(), worst))
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![(
            "Visit your sous".to_owned(),
            "Its card and the dressing room: a name, a hat, a colour, eyes, a manner.".to_owned(),
        )]
    }

    fn command(&mut self, index: usize, _cx: &Cx<'_>) -> Act {
        if index == 0 { self.visit() } else { Act::None }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, crossterm::event::KeyModifiers};

    use super::{companion::tests as pals, *};
    use crate::ui::tabs;

    fn step(name: &'static str, ready: bool) -> Step {
        Step {
            ready,
            broken: false,
            name,
            detail: "shuck do not run this yet".to_owned(),
            fix: None,
        }
    }

    fn busy() -> Snapshot {
        let mut s = Snapshot::default();
        s.ci.verdict = "failing".into();
        s.ci.failed = vec![crate::snapshot::FailedJob::default()];
        s.laptop.backup.recent = true;
        s.toolchain.due = vec!["go".into(), "uv".into()];
        s
    }

    /// A day with nothing wrong in it.
    fn calm() -> Snapshot {
        let mut s = Snapshot::default();
        s.laptop.backup.recent = true;
        s
    }

    /// The page with a sous that has no file, at one in the afternoon.
    fn home() -> Home {
        Home { pal: pals::companion(pals::noon), ..Home::default() }
    }

    /// The page as rows of text.
    fn drawn(home: &mut Home, width: u16, height: u16, cx: &Cx<'_>) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| home.draw(f, f.area(), cx)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect()
    }

    /// `len` cells of a row, from the cell `from`.
    fn cut(row: &str, from: usize, len: usize) -> String {
        row.chars().skip(from).take(len).collect()
    }

    #[test]
    fn the_sous_stands_in_the_corner_of_a_wide_page_and_the_list_keeps_every_word() {
        let snapshot = busy();
        let cx = tabs::test_cx(&snapshot);
        let mut home = home();
        let rows = drawn(&mut home, 110, 28, &cx);
        assert!(rows[1].starts_with("  WHAT NEEDS YOU"), "{rows:#?}");

        // The sprite, a margin in from the right, on the heading's row and
        // the three under it.
        let sous = home.pal.sous.clone();
        let sprite = sous.sprite(home.pal.pose(&cx)).lines;
        assert_eq!(sprite.len(), 4);
        for (at, row) in sprite.iter().enumerate() {
            assert_eq!(cut(&rows[1 + at], 97, 11), *row, "{rows:#?}");
        }
        // Left of it: who it is and how it feels, then what it says.
        let words = cut(&rows[1], 64, 31);
        assert!(words.contains(&sous.name) && words.trim_end().ends_with("alarmed"), "{words}");
        let said: Vec<String> =
            rows[2..5].iter().map(|row| cut(row, 64, 31).trim().to_owned()).collect();
        assert_eq!(said.join(" ").trim(), format!("\"{}\"", home.pal.line(&cx)));

        // The list beside it has every word and its tab.
        let first = cut(&rows[2], 0, 64);
        assert!(first.contains("1 CI job is failing") && first.trim_end().ends_with("repos"));
        let second = cut(&rows[3], 0, 64);
        assert!(second.contains("2 tools are due a check for updates"), "{second}");
        assert!(second.trim_end().ends_with("software"), "{second}");
        // And the board is still under it.
        assert!(rows.join("\n").contains("time today"), "{rows:#?}");
    }

    #[test]
    fn with_fewer_columns_it_stands_without_its_words_which_go_on_the_headings_row() {
        let snapshot = calm();
        let cx = tabs::test_cx(&snapshot);
        let mut home = home();
        let rows = drawn(&mut home, 80, 24, &cx);
        let sprite = home.pal.sous.sprite(home.pal.pose(&cx)).lines;
        for (at, row) in sprite.iter().enumerate() {
            assert_eq!(cut(&rows[1 + at], 67, 11), *row, "{rows:#?}");
        }
        // What it says is on the heading's row, and ends where it stands.
        let heading = cut(&rows[1], 0, 65);
        let begins: String = home.pal.line(&cx).chars().take(20).collect();
        assert!(heading.starts_with("  WHAT NEEDS YOU"), "{heading}");
        assert!(heading.contains(&begins) && !heading.ends_with(' '), "{heading}");
        assert_eq!(home.list.width, 65);
    }

    #[test]
    fn on_a_small_page_the_sous_makes_do_with_the_headings_row() {
        // What a terminal of 70 by 18 leaves the page.
        let snapshot = busy();
        let cx = tabs::test_cx(&snapshot);
        let mut home = home();
        let rows = drawn(&mut home, 70, 13, &cx);
        let face = home.pal.sous.face(home.pal.pose(&cx)).lines.concat();
        assert!(rows[1].starts_with("  WHAT NEEDS YOU  "), "{rows:#?}");
        assert!(rows[1].trim_end().ends_with(&format!("  {face}")), "{rows:#?}");
        assert_eq!(home.corner.height, 1);
        // Every row of the list is whole, from edge to edge.
        assert!(rows[2].contains("1 CI job is failing"), "{rows:#?}");
        assert!(rows[2].trim_end().ends_with("repos"), "{rows:#?}");
        assert!(rows[3].contains("2 tools are due a check for updates"), "{rows:#?}");
        assert!(rows[3].trim_end().ends_with("software"), "{rows:#?}");
        assert_eq!(home.list.width, 70);

        // With no room for a face there is none, and nothing to click.
        let rows = drawn(&mut home, 24, 6, &cx);
        assert!(rows[1].starts_with("  WHAT NEEDS YOU") && !rows[1].contains(&face), "{rows:#?}");
        assert_eq!(home.corner.width, 0);
        assert!(matches!(home.click(home.corner.x, home.corner.y, &cx), Act::None));
    }

    #[test]
    fn the_sous_takes_no_column_and_no_row_that_something_else_wants() {
        let page =
            |width, height, wanted, longest| Page { width, height, wanted, longest, looked: true };
        // Wide and tall: its words beside it, in what is spare, up to its fill.
        assert_eq!(corner(page(120, 30, 1, 0)), Some(companion::CORNER));
        assert_eq!(corner(page(100, 30, 1, 0)), Some(42));
        assert_eq!(corner(page(94, 30, 1, 0)), Some(companion::NARROW));
        // Narrower, it stands alone. Narrower still, it does not stand.
        assert_eq!(corner(page(93, 30, 1, 0)), Some(companion::ALONE));
        assert_eq!(corner(page(65, 30, 1, 0)), Some(companion::ALONE));
        assert_eq!(corner(page(64, 30, 1, 0)), None);
        // A long row of the list is not cut for it.
        assert_eq!(corner(page(120, 30, 1, 80)), Some(40));
        assert_eq!(corner(page(120, 30, 1, 90)), Some(companion::ALONE));
        assert_eq!(corner(page(120, 30, 1, 106)), None);
        // One need is a list one row tall, which the sous makes two rows
        // taller: not when those are rows the picture or the board needs.
        for (height, stands) in [
            (4, false),
            (5, true),
            (10, true),
            (11, false),
            (12, false),
            (13, true),
            (16, true),
            (17, false),
            (18, false),
            (19, true),
        ] {
            assert_eq!(corner(page(120, height, 1, 0)).is_some(), stands, "{height} rows");
        }
        // A list of three rows or more is as tall as it is: it costs nothing.
        for height in 5..40 {
            assert!(corner(page(120, height, 3, 0)).is_some(), "{height} rows");
        }
        // Before the first look there is no board to keep room for.
        assert!(corner(Page { looked: false, ..page(120, 17, 1, 0) }).is_some());
    }

    #[test]
    fn a_long_need_is_never_cut_to_make_room_for_the_sous() {
        let mut snapshot = busy();
        snapshot.laptop.backup.recent = false;
        snapshot.laptop.backup.brief = "the last one was a long, long time ago, in March".into();
        let cx = tabs::test_cx(&snapshot);
        let mut home = home();
        let rows = drawn(&mut home, 110, 28, &cx);
        let long = "No recent backup: the last one was a long, long time ago, in March";
        let row = rows.iter().find(|row| row.contains("No recent backup")).unwrap();
        assert!(row.contains(long) && row.contains("backups"), "{row}");
        // It stands all the same, in what that row leaves.
        let sprite = home.pal.sous.sprite(home.pal.pose(&cx)).lines;
        assert_eq!(cut(&rows[2], 97, 11), sprite[1], "{rows:#?}");
    }

    #[test]
    fn s_a_click_and_the_palette_all_open_the_sous_page() {
        let snapshot = busy();
        let cx = tabs::test_cx(&snapshot);
        let mut home = home();
        drawn(&mut home, 110, 28, &cx);
        let s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE);
        let Act::Push(page) = home.key(s, &cx) else { panic!("s opens the sous's page") };
        assert_eq!(page.title(), "Your sous");
        assert!(home.hints(&cx).iter().any(|hint| hint.keys == "s"));
        // A click on the sprite, and on a small page on the face.
        let (x, y) = (home.corner.x + 3, home.corner.y + 2);
        assert!(matches!(home.click(x, y, &cx), Act::Push(_)));
        drawn(&mut home, 70, 13, &cx);
        assert!(matches!(home.click(home.corner.x, home.corner.y, &cx), Act::Push(_)));
        // And by name, from the command list.
        assert_eq!(home.commands().len(), 1);
        assert!(matches!(home.command(0, &cx), Act::Push(_)));
        assert!(matches!(home.command(1, &cx), Act::None));
    }

    #[test]
    fn the_sous_is_read_again_when_the_dressing_room_has_run_something() {
        let dir = tempfile::tempdir().unwrap();
        let place = sous::Place::at(sous::Seed::of("a test kitchen"), dir.path().join("sous.json"));
        let snapshot = calm();
        let cx = tabs::test_cx(&snapshot);
        let mut home = Home { pal: Companion::at(place.clone(), pals::noon), ..Home::default() };
        assert!(!drawn(&mut home, 110, 28, &cx)[1].contains("(~~~)"));

        place.keep(sous::Key::Hat, Some("toque")).unwrap();
        // Somebody else's command is no reason to read anything.
        assert!(matches!(home.reply(&Reply::Ran("software.ran", Some(0)), &cx), Act::None));
        assert!(matches!(home.reply(&Reply::Picked(room::RAN, 0), &cx), Act::None));
        assert_eq!(home.pal.sous.hat, sous::Hat::None);
        assert!(matches!(home.reply(&Reply::Ran(room::RAN, Some(0)), &cx), Act::Redraw));
        assert_eq!(home.pal.sous.hat, sous::Hat::Toque);
        assert!(drawn(&mut home, 110, 28, &cx)[1].contains("(~~~)"));
    }

    #[test]
    fn it_blinks_when_things_may_move_and_holds_still_when_they_may_not() {
        let snapshot = calm();
        let mut cx = tabs::test_cx(&snapshot);
        let mut home = home();
        let mut eyes = |cx: &Cx<'_>| cut(&drawn(&mut home, 110, 28, cx)[3], 97, 11);
        let open = eyes(&cx);
        cx.clock = Duration::from_millis(4200);
        let shut = eyes(&cx);
        assert_ne!(open, shut);
        assert!(shut.contains("-_-"), "{shut}");
        cx.motion = false;
        assert_eq!(eyes(&cx), open);
    }

    #[test]
    fn the_tab_is_today_and_then_its_commands() {
        let snapshot = calm();
        let cx = tabs::test_cx(&snapshot);
        let mut page = page();
        assert_eq!(page.title(), "Home › Today");
        let offered: Vec<String> = page.commands().into_iter().map(|(name, _)| name).collect();
        assert_eq!(offered, ["Visit your sous"]);
        let right = KeyEvent::new(KeyCode::Right, KeyModifiers::NONE);
        assert!(matches!(page.key(right, &cx), Act::Redraw));
        assert_eq!(page.title(), "Home › Commands");
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
        terminal.draw(|f| page.draw(f, f.area(), &cx)).unwrap();
        let text: String =
            terminal.backend().buffer().content.iter().map(ratatui::buffer::Cell::symbol).collect();
        for name in ["COMMANDS", "Your sous", "Give it a hat", "Change its manner"] {
            assert!(text.contains(name), "{name}");
        }
    }

    #[test]
    fn what_needs_you_is_listed_worst_first_and_leads_to_its_tab() {
        let steps = [
            step(station::CLAUDE_CODE, false),
            step("Short names", false),
            step("Mail count", false),
        ];
        let all: Vec<_> =
            needs(&busy(), true, &steps).into_iter().map(|n| (n.tone, n.text, n.tab)).collect();
        assert_eq!(
            all,
            [
                (Tone::Bad, "1 CI job is failing".to_owned(), "repos"),
                (Tone::Warn, "Claude Code is not connected yet".to_owned(), "claude"),
                (Tone::Warn, "2 tools are due a check for updates".to_owned(), "software"),
                (Tone::Plain, "Short names: shuck do not run this yet".to_owned(), "station"),
            ]
        );
        let ids: Vec<_> = tabs::all().iter().map(|tab| tab.id).collect();
        let mut everything = busy();
        everything.drops.dead = 2;
        everything.laptop.backup.recent = false;
        everything.pins.unpinned = 1;
        everything.laptop.firmware = vec![freezer::Update::default()];
        let steps =
            [step(station::CLAUDE_CODE, false), step("GitHub", false), step("Short names", false)];
        let all = needs(&everything, true, &steps);
        assert_eq!(all.len(), 9);
        assert!(all.iter().all(|need| ids.contains(&need.tab)));
    }

    #[test]
    fn nothing_is_claimed_before_the_first_look() {
        // An empty snapshot says "no recent backup", which nobody knows yet.
        assert_eq!(needs(&Snapshot::default(), false, &[]), []);
        assert_eq!(needs(&Snapshot::default(), true, &[]).len(), 1);
        let ready = [step(station::CLAUDE_CODE, true), step("GitHub", true)];
        assert_eq!(needs(&busy(), false, &ready), []);
    }

    #[test]
    fn enter_goes_to_the_tab_of_the_need_under_the_cursor() {
        let snapshot = busy();
        let cx = tabs::test_cx(&snapshot);
        let mut home = Home::default();
        let press = |home: &mut Home, code| home.key(KeyEvent::new(code, KeyModifiers::NONE), &cx);
        let mut terminal = Terminal::new(TestBackend::new(100, 40)).unwrap();
        terminal.draw(|f| home.draw(f, f.area(), &cx)).unwrap();
        assert_eq!(home.badge(&cx), Some(("2".to_owned(), Tone::Bad)));
        assert!(matches!(press(&mut home, KeyCode::Enter), Act::Go("repos")));
        assert!(matches!(press(&mut home, KeyCode::Down), Act::Redraw));
        assert!(matches!(press(&mut home, KeyCode::Enter), Act::Go("software")));
        assert!(matches!(press(&mut home, KeyCode::Char('x')), Act::Pass));
        // A click picks, a second one goes.
        let (x, y) = (home.list.x + 4, home.list.y);
        assert!(matches!(home.click(x, y, &cx), Act::Redraw));
        assert!(matches!(home.click(x, y, &cx), Act::Go("repos")));
    }

    #[test]
    fn the_page_draws_at_any_size() {
        let empty = Snapshot::default();
        let full = busy();
        for snapshot in [&empty, &full] {
            let mut cx = tabs::test_cx(snapshot);
            for looked in [false, true] {
                cx.looked = looked;
                for (width, height) in [(34, 6), (60, 14), (80, 24), (120, 40), (200, 60)] {
                    let mut home = Home::default();
                    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                    terminal.draw(|f| home.draw(f, f.area(), &cx)).unwrap();
                    let text: String = terminal
                        .backend()
                        .buffer()
                        .content
                        .iter()
                        .map(ratatui::buffer::Cell::symbol)
                        .collect();
                    assert!(text.contains("WHAT NEEDS YOU"), "{width}x{height}");
                }
            }
        }
    }
}
