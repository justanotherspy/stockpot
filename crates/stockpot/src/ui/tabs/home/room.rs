//! The sous's own page: its card, and the dressing room.
//!
//! The page changes nothing itself. A choice becomes a quiet run of
//! `stockpot sous ...`, the same command a person could type, and the page
//! reads the sous's file again when that has ended.

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    text::{Line, Span},
    widgets::Paragraph,
};
use sous::{Choice, Colour, Eyes, Hat, Manner, text::tidy_name};

use super::companion::{Companion, paint};
use crate::ui::{
    kit::{
        draw::{Row, accent, bar, faint, heading, muted, plain, strong, top},
        rows::Rows,
        text::{cells, clip},
    },
    view::{Act, Cx, Hint, Pick, Prompt, Reply, Run, Tone, View, hint},
};

/// The tag of every command the dressing room runs. Whoever shows the sous
/// reads its file again when one of these has ended.
pub(super) const RAN: &str = "home.sous.ran";
const NAME: &str = "home.sous.name";
const HAT: &str = "home.sous.hat";
const COLOUR: &str = "home.sous.colour";
const EYES: &str = "home.sous.eyes";
const MANNER: &str = "home.sous.manner";

/// How wide the sprite's column is, with its margins.
const BESIDE: u16 = 16;

/// How many rows the stats take: a heading, one each, and a row of air.
const STATS: u16 = 7;

/// How wide the list of the dressing room is, at the most.
const LIST: u16 = 56;

/// One thing to do in the dressing room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    Name,
    Hat,
    Colour,
    Eyes,
    Manner,
    Taste,
    Hello,
}

impl Item {
    const fn name(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Hat => "Hat",
            Self::Colour => "Colour",
            Self::Eyes => "Eyes",
            Self::Manner => "Manner",
            Self::Taste => "Taste the pot",
            Self::Hello => "Say hello",
        }
    }

    const fn about(self) -> &'static str {
        match self {
            Self::Name => "Call it something else, or give back the name it was born with.",
            Self::Hat => "Put a hat on it, or take the hat off.",
            Self::Colour => "The colour it is drawn in.",
            Self::Eyes => "What its eyes look like.",
            Self::Manner => "How it talks to you, or whether it talks at all.",
            Self::Taste => "Hand it a spoon of today's pot and hear what it thinks.",
            Self::Hello => "Meet it properly: today becomes its birthday.",
        }
    }
}

/// A quiet run of `stockpot sous` and these words.
fn run(title: String, words: &[&str]) -> Act {
    let args = std::iter::once("sous").chain(words.iter().copied()).map(str::to_owned).collect();
    Act::Run(Run { title, args, tag: RAN, quiet: true, ..Run::default() })
}

/// The choices of one kind, the one in use under the cursor.
fn choose<C: Choice>(title: &str, now: C, tag: &'static str) -> Act {
    let wide = C::ALL.iter().map(|one| cells(one.sample())).max().unwrap_or(0);
    let choices = C::ALL
        .iter()
        .map(|one| {
            if wide == 0 {
                format!("{:<9} {}", one.name(), one.about())
            } else {
                format!("{:<9} {:<wide$}  {}", one.name(), one.sample(), one.about())
            }
        })
        .collect();
    let at = C::ALL.iter().position(|one| *one == now).unwrap_or(0);
    Act::Pick(Pick { title: title.to_owned(), choices, at, tag })
}

/// The choice at `at`, unless it is the one in use already.
fn picked<C: Choice>(at: usize, now: C) -> Option<C> {
    C::ALL.get(at).copied().filter(|one| *one != now)
}

/// The sous's page.
pub(super) struct Room {
    pal: Companion,
    rows: Rows,
    list: Rect,
}

impl Room {
    /// The page of this sous.
    pub(super) fn new(pal: Companion) -> Self {
        Self { pal, rows: Rows::default(), list: Rect::ZERO }
    }

    fn items(&self) -> Vec<Item> {
        let mut items =
            vec![Item::Name, Item::Hat, Item::Colour, Item::Eyes, Item::Manner, Item::Taste];
        if self.pal.sous.born.is_none() {
            items.push(Item::Hello);
        }
        items
    }

    /// What a row says its thing is now.
    fn value(&self, item: Item) -> String {
        let sous = &self.pal.sous;
        match item {
            Item::Name => sous.name.clone(),
            Item::Hat => sous.hat.name().to_owned(),
            Item::Colour => sous.colour.name().to_owned(),
            Item::Eyes => sous.eyes.name().to_owned(),
            Item::Manner => sous.manner.name().to_owned(),
            Item::Taste | Item::Hello => String::new(),
        }
    }

    /// A little of it at the right edge: the hat as drawn, one eye.
    fn sample(&self, item: Item) -> Span<'static> {
        let sous = &self.pal.sous;
        match item {
            Item::Hat => faint(sous.hat.sample()),
            Item::Colour => Span::styled("■", ratatui::style::Style::new().fg(paint(sous.colour))),
            Item::Eyes => faint(sous.eyes.sample()),
            Item::Name | Item::Manner | Item::Taste | Item::Hello => faint(""),
        }
    }

    fn open(&self, item: Item) -> Act {
        let sous = &self.pal.sous;
        match item {
            Item::Name => Act::Prompt(Prompt {
                title: "A name for your sous".to_owned(),
                help: "One line, sixteen columns at most. Leave it empty to give back the name \
                       it was born with."
                    .to_owned(),
                value: sous.name.clone(),
                secret: false,
                tag: NAME,
            }),
            Item::Hat => choose("A hat", sous.hat, HAT),
            Item::Colour => choose("A colour", sous.colour, COLOUR),
            Item::Eyes => choose("A kind of eyes", sous.eyes, EYES),
            Item::Manner => choose("A manner", sous.manner, MANNER),
            Item::Taste => {
                let said = sous.verdict(&self.pal.today);
                Act::Say(format!("{} tastes the pot: \"{said}\"", sous.name), Tone::Plain)
            }
            Item::Hello => run("Say hello".to_owned(), &["show"]),
        }
    }

    fn enter(&self) -> Act {
        self.items().get(self.rows.at).map_or(Act::None, |item| self.open(*item))
    }

    /// The name typed into the prompt, as a command.
    fn rename(&self, typed: &str) -> Act {
        let sous = &self.pal.sous;
        if typed.trim().is_empty() {
            return if sous.name == sous.traits.name {
                Act::Say(format!("{} is the name it was born with.", sous.name), Tone::Plain)
            } else {
                run("Give back its first name".to_owned(), &["name", "--reset"])
            };
        }
        match tidy_name(typed) {
            None => Act::Say("A name needs a letter that can be printed.".to_owned(), Tone::Warn),
            Some(name) if name == sous.name => Act::None,
            // After `--`, so that a name with a dash in front is still a name.
            Some(name) => run(format!("Call it {name}"), &["name", "--", &name]),
        }
    }

    /// The top of the page: the sprite, and who it is beside it.
    fn card(&self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let sous = &self.pal.sous;
        let wide = u16::try_from(sous::sprite::WIDTH).unwrap_or(11);
        let sprite = Rect {
            x: area.x.saturating_add(2),
            width: wide.min(area.width.saturating_sub(2)),
            ..area
        };
        f.render_widget(Paragraph::new(self.pal.sprite(cx)), sprite);

        let words = Rect {
            x: area.x.saturating_add(BESIDE),
            width: area.width.saturating_sub(BESIDE.saturating_add(2)),
            ..area
        };
        let wide = usize::from(words.width);
        let mood = self.pal.mood(cx);
        let born = sous.born.map_or_else(
            || "Not met yet. Say hello, and today is its birthday.".to_owned(),
            |born| {
                let cake =
                    if sous.birthday(&self.pal.today) { " Happy birthday to it." } else { "" };
                format!(
                    "Born {}. Day {} together.{cake}",
                    born.strftime("%-d %B %Y"),
                    sous.day(&self.pal.today)
                )
            },
        );
        let said = self.pal.line(cx);
        let feels = format!("{}: {}", mood.name(), mood.why());
        let last = if said.is_empty() {
            vec![faint(clip(&feels, wide))]
        } else {
            let left = wide.saturating_sub(cells(mood.name()).saturating_add(4));
            vec![faint(format!("{}  ", mood.name())), muted(clip(&format!("\"{said}\""), left))]
        };
        let kind = sous.traits.kind();
        let lines = vec![
            Line::from(vec![
                strong(clip(&sous.name, wide)),
                faint(clip(&format!("  {kind}"), wide.saturating_sub(cells(&sous.name)))),
            ]),
            Line::from(muted(clip(sous.traits.species.about(), wide))),
            Line::from(faint(clip(&born, wide))),
            Line::from(last),
        ];
        f.render_widget(Paragraph::new(lines), words);
    }

    /// What it is good at, a bar each.
    fn stats(&self, f: &mut Frame<'_>, area: Rect) {
        let sous = &self.pal.sous;
        let colour = paint(sous.colour);
        let wide = usize::from(area.width);
        let mut lines = vec![heading("  what it is good at")];
        lines.extend(sous.traits.stats().map(|(stat, value)| {
            let mut spans = vec![muted(format!("  {:<8}", stat.name()))];
            spans.extend(bar(10, f64::from(value) / 100.0, colour));
            spans.push(plain(format!(" {value:>3}")));
            spans.push(faint(clip(&format!("  {}", stat.about()), wide.saturating_sub(26))));
            Line::from(spans)
        }));
        f.render_widget(Paragraph::new(lines), area);
    }
}

impl View for Room {
    fn title(&self) -> String {
        "Your sous".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        vec![hint("↑↓", "move"), hint("enter", "change"), hint("esc", "back")]
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let items = self.items();
        self.rows.fit(items.len());
        let listed = u16::try_from(items.len()).unwrap_or(7);
        let card = u16::try_from(sous::sprite::HEIGHT).unwrap_or(4);

        // With room to spare: air above the card and its stats under it.
        // Without: the card and the list, and then the list alone, which
        // keeps three rows before the card gets any.
        let needed = card.saturating_add(2).saturating_add(listed);
        let airy = area.height > needed;
        let with_card = area.height >= card.saturating_add(2).saturating_add(listed.min(3));
        let with_stats = area.height >= needed.saturating_add(1).saturating_add(STATS);
        let (_, rest) = top(area, u16::from(airy));
        let rest = if with_card {
            let (head, rest) = top(rest, card.saturating_add(1));
            self.card(f, Rect { height: card, ..head }, cx);
            rest
        } else {
            rest
        };
        let rest = if with_stats {
            let (stats, rest) = top(rest, STATS);
            self.stats(f, Rect { height: STATS - 1, ..stats });
            rest
        } else {
            rest
        };

        let (name, list) = top(rest, 1);
        let mut title = heading("  the dressing room");
        title.spans.push(faint(format!("  {}", self.rows.place())));
        f.render_widget(Paragraph::new(title), name);
        let (list, foot) = top(list, listed);
        // A short list: kept narrow, so that what is at its right edge is
        // still beside its name on a wide screen.
        let list = Rect { width: list.width.min(LIST), ..list };
        self.list = list;
        let width = usize::from(list.width);
        let window = self.rows.window(usize::from(list.height));
        let lines: Vec<Line<'static>> = window
            .filter_map(|at| items.get(at).map(|item| (at, *item)))
            .map(|(at, item)| {
                let picked = at == self.rows.at;
                Row {
                    mark: if picked { accent("›") } else { faint("·") },
                    name: item.name(),
                    detail: &self.value(item),
                    right: self.sample(item),
                    picked,
                    name_width: 13,
                }
                .line(width)
            })
            .collect();
        f.render_widget(Paragraph::new(lines), list);

        // A word about the row under the cursor, when there is a row for it.
        if foot.height >= 2
            && let Some(item) = items.get(self.rows.at)
        {
            let room = usize::from(foot.width).saturating_sub(4);
            let line = Line::from(vec![faint("  "), muted(clip(item.about(), room))]);
            f.render_widget(
                Paragraph::new(line),
                Rect { y: foot.y.saturating_add(1), height: 1, ..foot },
            );
        }
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        if self.rows.key(key) {
            return Act::Redraw;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ') => self.enter(),
            _ => Act::Pass,
        }
    }

    fn reply(&mut self, reply: &Reply, _cx: &Cx<'_>) -> Act {
        let sous = &self.pal.sous;
        match reply {
            Reply::Picked(HAT, at) => picked(*at, sous.hat).map_or(Act::None, |hat| match hat {
                Hat::None => run("Take its hat off".to_owned(), &["wear", "none"]),
                hat => run(format!("Put on the {}", hat.name()), &["wear", hat.name()]),
            }),
            Reply::Picked(COLOUR, at) => picked::<Colour>(*at, sous.colour)
                .map_or(Act::None, |colour| {
                    run(format!("Paint it {}", colour.name()), &["colour", colour.name()])
                }),
            Reply::Picked(EYES, at) => picked::<Eyes>(*at, sous.eyes).map_or(Act::None, |eyes| {
                run(format!("Give it {} eyes", eyes.name()), &["eyes", eyes.name()])
            }),
            Reply::Picked(MANNER, at) => picked::<Manner>(*at, sous.manner)
                .map_or(Act::None, |manner| {
                    run(format!("Make it {}", manner.name()), &["manner", manner.name()])
                }),
            Reply::Text(NAME, typed) => self.rename(typed),
            Reply::Ran(RAN, _) => {
                self.pal.look();
                Act::Redraw
            }
            _ => Act::None,
        }
    }

    fn shown(&mut self, _cx: &Cx<'_>) -> Act {
        self.pal.look();
        Act::None
    }

    fn tick(&mut self, cx: &Cx<'_>) -> Act {
        if self.pal.keep_up(cx) { Act::Redraw } else { Act::None }
    }

    fn wheel(&mut self, down: bool) {
        self.rows.wheel(down);
    }

    fn click(&mut self, x: u16, y: u16, _cx: &Cx<'_>) -> Act {
        if !self.list.contains((x, y).into()) {
            return Act::None;
        }
        let before = self.rows.at;
        if !self.rows.click(usize::from(y.saturating_sub(self.list.y))) {
            return Act::None;
        }
        // A click picks a row; a click on the picked row opens it.
        if self.rows.at == before { self.enter() } else { Act::Redraw }
    }

    fn commands(&self) -> Vec<(String, String)> {
        self.items()
            .into_iter()
            .map(|item| (format!("Sous: {}", item.name().to_lowercase()), item.about().to_owned()))
            .collect()
    }

    fn command(&mut self, index: usize, _cx: &Cx<'_>) -> Act {
        self.items().get(index).map_or(Act::None, |item| self.open(*item))
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, crossterm::event::KeyModifiers};
    use sous::{Key, Place, Seed};

    use super::{super::companion::tests as pals, *};
    use crate::{snapshot::Snapshot, ui::tabs};

    fn room() -> Room {
        Room::new(pals::companion(pals::noon))
    }

    fn press(room: &mut Room, code: KeyCode, cx: &Cx<'_>) -> Act {
        room.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    fn drawn(room: &mut Room, width: u16, height: u16, cx: &Cx<'_>) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| room.draw(f, f.area(), cx)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect()
    }

    /// The command a reply turns into: its title and its words.
    fn ran(act: Act) -> (String, Vec<String>) {
        let Act::Run(run) = act else { panic!("a run was expected") };
        assert!(run.quiet && run.program.is_none() && run.tag == RAN, "{run:?}");
        (run.title, run.args)
    }

    fn words(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    #[test]
    fn the_card_and_the_dressing_room_are_drawn_when_there_is_room() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut room = room();
        let rows = drawn(&mut room, 100, 26, &cx);
        let text = rows.join("\n");
        let sous = &room.pal.sous;
        for row in sous.sprite(room.pal.pose(&cx)).lines {
            assert!(text.contains(row.trim_end()), "{row:?} in\n{text}");
        }
        assert!(text.contains(&sous.name) && text.contains(&sous.traits.kind()), "{text}");
        assert!(text.contains("Not met yet. Say hello"), "{text}");
        assert!(text.contains(room.pal.line(&cx)), "{text}");
        assert!(text.contains("WHAT IT IS GOOD AT") && text.contains("zest"), "{text}");
        assert!(text.contains("THE DRESSING ROOM  1/7"), "{text}");
        for item in room.items() {
            assert!(text.contains(item.name()), "{}", item.name());
        }
        assert!(text.contains(Item::Name.about()), "{text}");
    }

    #[test]
    fn a_small_screen_keeps_the_list_and_lets_the_rest_go() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        for (width, height) in [(34, 6), (50, 9), (70, 13), (80, 20), (100, 26), (200, 60)] {
            let mut room = room();
            let text = drawn(&mut room, width, height, &cx).join("\n");
            assert!(text.contains("THE DRESSING ROOM"), "{width}x{height}\n{text}");
            assert!(text.contains("Name"), "{width}x{height}\n{text}");
            assert_eq!(text.contains("WHAT IT IS GOOD AT"), height >= 21, "{width}x{height}");
            // The card is there whenever it leaves three rows of the list.
            let sprite = room.pal.sous.sprite(room.pal.pose(&cx)).lines;
            let whole = sprite.iter().all(|row| text.contains(row.trim()));
            assert_eq!(whole, height >= 9, "{width}x{height}\n{text}");
        }
    }

    #[test]
    fn every_row_asks_before_it_runs_and_runs_the_command_a_person_could_type() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut room = room();
        drawn(&mut room, 100, 26, &cx);

        // The name is typed.
        let Act::Prompt(prompt) = press(&mut room, KeyCode::Enter, &cx) else { panic!() };
        assert_eq!((prompt.tag, prompt.secret), (NAME, false));
        assert_eq!(prompt.value, room.pal.sous.name);

        // The hat is picked from the ones there are, the cursor on the one worn.
        assert!(matches!(press(&mut room, KeyCode::Down, &cx), Act::Redraw));
        let Act::Pick(pick) = press(&mut room, KeyCode::Enter, &cx) else { panic!() };
        assert_eq!((pick.tag, pick.at, pick.choices.len()), (HAT, 0, Hat::ALL.len()));
        assert!(pick.choices[1].starts_with("toque     (~~~)  The tall white one."), "{pick:?}");
        let at = |hat| Hat::ALL.iter().position(|one| *one == hat).unwrap();
        assert_eq!(
            ran(room.reply(&Reply::Picked(HAT, at(Hat::Lid)), &cx)),
            ("Put on the lid".to_owned(), words(&["sous", "wear", "lid"]))
        );
        // The one it has already is not a command.
        assert!(matches!(room.reply(&Reply::Picked(HAT, at(Hat::None)), &cx), Act::None));
        assert!(matches!(room.reply(&Reply::Picked(HAT, 99), &cx), Act::None));

        let other = |all: &[Colour]| all.iter().position(|one| *one != room.pal.sous.colour);
        let colour = other(Colour::ALL).unwrap();
        let name = Colour::ALL[colour].name();
        assert_eq!(
            ran(room.reply(&Reply::Picked(COLOUR, colour), &cx)),
            (format!("Paint it {name}"), words(&["sous", "colour", name]))
        );
        let eyes = Eyes::ALL.iter().position(|one| *one != room.pal.sous.eyes).unwrap();
        let name = Eyes::ALL[eyes].name();
        assert_eq!(
            ran(room.reply(&Reply::Picked(EYES, eyes), &cx)),
            (format!("Give it {name} eyes"), words(&["sous", "eyes", name]))
        );
        assert_eq!(
            ran(room.reply(&Reply::Picked(MANNER, 1), &cx)),
            ("Make it dry".to_owned(), words(&["sous", "manner", "dry"]))
        );
        // Somebody else's answer is not for this page.
        assert!(matches!(room.reply(&Reply::Picked("elsewhere", 1), &cx), Act::None));
        assert!(matches!(room.reply(&Reply::Yes(HAT), &cx), Act::None));
    }

    #[test]
    fn a_name_is_tidied_before_it_is_a_command_and_an_empty_one_gives_the_first_back() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let room = room();
        let born = room.pal.sous.traits.name;
        assert_eq!(
            ran(room.rename("  Chef \x1b[31mRoux\x07  ")),
            ("Call it Chef [31mRoux".to_owned(), words(&["sous", "name", "--", "Chef [31mRoux"]))
        );
        assert_eq!(ran(room.rename("-x")).1, words(&["sous", "name", "--", "-x"]));
        assert!(matches!(room.rename("\x07\x1b"), Act::Say(_, Tone::Warn)));
        assert!(matches!(room.rename(born), Act::None));
        // It has its first name already, so there is nothing to give back.
        assert!(matches!(room.rename("  "), Act::Say(_, Tone::Plain)));

        let dir = tempfile::tempdir().unwrap();
        let place = Place::at(Seed::of("a test kitchen"), dir.path().join("sous.json"));
        place.keep(Key::Name, Some("Roux")).unwrap();
        let mut renamed = Room::new(Companion::at(place, pals::noon));
        assert_eq!(
            ran(renamed.reply(&Reply::Text(NAME, String::new()), &cx)),
            ("Give back its first name".to_owned(), words(&["sous", "name", "--reset"]))
        );
    }

    #[test]
    fn it_reads_the_file_again_when_its_command_has_ended() {
        let dir = tempfile::tempdir().unwrap();
        let place = Place::at(Seed::of("a test kitchen"), dir.path().join("sous.json"));
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut room = Room::new(Companion::at(place.clone(), pals::noon));
        // Not met yet: saying hello is on offer, and is the plain command.
        assert_eq!(room.items().last(), Some(&Item::Hello));
        assert_eq!(ran(room.open(Item::Hello)), ("Say hello".to_owned(), words(&["sous", "show"])));

        place.keep(Key::Hat, Some("toque")).unwrap();
        place.meet(&pals::noon()).unwrap();
        assert!(matches!(room.reply(&Reply::Ran("somebody.else", Some(0)), &cx), Act::None));
        assert_eq!(room.pal.sous.hat, Hat::None);
        assert!(matches!(room.reply(&Reply::Ran(RAN, Some(0)), &cx), Act::Redraw));
        assert_eq!(room.pal.sous.hat, Hat::Toque);
        // Met now, so there is no hello left to say.
        assert!(!room.items().contains(&Item::Hello));
        let text = drawn(&mut room, 100, 26, &cx).join("\n");
        assert!(text.contains("Born 27 December 2026. Day 1 together."), "{text}");
        assert!(text.contains("(~~~)"), "{text}");
    }

    #[test]
    fn tasting_only_says_something_and_the_palette_offers_every_row() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut room = room();
        let Act::Say(said, Tone::Plain) = room.open(Item::Taste) else { panic!() };
        assert!(said.contains(room.pal.sous.verdict(&pals::noon())), "{said}");
        let offered = room.commands();
        assert_eq!(offered.len(), room.items().len());
        assert_eq!(offered[1].0, "Sous: hat");
        assert!(matches!(room.command(1, &cx), Act::Pick(_)));
        assert!(matches!(room.command(99, &cx), Act::None));
    }

    #[test]
    fn it_leaves_the_keys_that_work_everywhere_alone() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut room = room();
        for code in [KeyCode::Esc, KeyCode::Char('q'), KeyCode::Char('?'), KeyCode::Char('1')] {
            assert!(matches!(press(&mut room, code, &cx), Act::Pass), "{code:?}");
        }
        assert!(!room.typing());
    }

    #[test]
    fn a_click_picks_a_row_and_a_second_one_opens_it() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut room = room();
        drawn(&mut room, 100, 26, &cx);
        let (x, y) = (room.list.x + 4, room.list.y + 2);
        assert!(matches!(room.click(x, y, &cx), Act::Redraw));
        assert!(matches!(room.click(x, y, &cx), Act::Pick(Pick { tag: COLOUR, .. })));
        assert!(matches!(room.click(0, 0, &cx), Act::None));
    }
}
