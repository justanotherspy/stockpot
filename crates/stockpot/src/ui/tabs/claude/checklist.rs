//! The first part of the Claude tab: whether Claude Code is set up for
//! stockpot, as the checklist `stockpot setup` prints, and under it what the
//! pantry's doctor finds. `a` asks and then runs `stockpot setup --apply`.

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    text::Line,
    widgets::Paragraph,
};

use super::{
    reader::Reader,
    stock::{self, Handle, Stock},
};
use crate::{
    setup::{State, Way},
    ui::{
        kit::{
            draw::{Row, bottom, empty, faint, heading, muted, toned, top, waiting},
            rows::Rows,
            text::{fold, plain},
        },
        view::{Act, Ask, Cx, Hint, Reply, Risk, Run, Tone, View, hint},
    },
};

/// The tag of the question before the setup is applied.
const ASK: &str = "claude.setup.ask";
/// The tag of the command that applies it.
const RUN: &str = "claude.setup.run";

/// The checklist and the doctor's findings, as one list.
pub(super) struct Checklist {
    shared: Handle,
    rows: Rows,
    list: Rect,
}

/// One row: what it is called, how it stands, and what Enter says about it.
struct Shown {
    mark: &'static str,
    tone: Tone,
    name: String,
    detail: String,
    right: &'static str,
    more: Vec<String>,
}

/// The rows for what a look found: the checklist, then the findings.
fn shown(stock: &Stock) -> Vec<Shown> {
    let items = stock.survey.items.iter().map(|item| {
        let (mark, tone, right, lead) = match item.state {
            State::Done => ("✓", Tone::Good, "", ""),
            State::Missing => ("+", Tone::Warn, "a sets it up", "What a would do:"),
            State::Optional => ("·", Tone::Plain, "if you want it", "If you want it:"),
            State::ByHand => ("!", Tone::Warn, "yours to do", "Yours to do:"),
        };
        let mut more = vec![
            item.about.to_owned(),
            String::new(),
            "How it stands:".to_owned(),
            plain(&item.detail),
        ];
        // Why this way and not the other, unless the row said so already.
        let why = stock.survey.why.as_str();
        if item.key == "time" && !why.is_empty() && !item.detail.contains(why) {
            more.push(String::new());
            more.push(
                match stock.survey.way {
                    Way::Plugin => "Why the plugin:",
                    Way::Hooks => "Why the classic hooks:",
                }
                .to_owned(),
            );
            more.push(stock.tilded(&stock.survey.why));
        }
        if !item.would.is_empty() {
            more.push(String::new());
            if !lead.is_empty() {
                more.push(lead.to_owned());
            }
            more.extend(item.would.iter().map(|line| plain(line)));
        }
        Shown { mark, tone, name: item.name.to_owned(), detail: plain(&item.detail), right, more }
    });
    let problems = stock.problems.iter().map(|problem| {
        let (mark, tone) = match problem.level {
            pantry::Level::Error => ("✗", Tone::Bad),
            pantry::Level::Warning => ("!", Tone::Warn),
            pantry::Level::Note => ("·", Tone::Plain),
        };
        let what = stock.tilded(&problem.what);
        let mut more = vec!["What the pantry's doctor found:".to_owned(), what.clone()];
        if let Some(source) = &problem.source {
            more.push(String::new());
            more.push("Where:".to_owned());
            more.push(format!("{} ({})", stock.tilde(&source.file), stock.whence(source)));
        }
        if let Some(fix) = &problem.fix {
            more.push(String::new());
            more.push("What to do:".to_owned());
            more.push(stock.tilded(fix));
        }
        Shown { mark, tone, name: problem.level.word().to_owned(), detail: what, right: "", more }
    });
    items.chain(problems).collect()
}

impl Checklist {
    /// The part, on the tab's shared look.
    pub(super) fn new(shared: Handle) -> Self {
        Self { shared, rows: Rows::default(), list: Rect::ZERO }
    }

    /// The question before `stockpot setup --apply`, with every step it
    /// would take. Nothing to do, or a plan that is refused, is said instead.
    fn ask(&self) -> Act {
        let shared = self.shared.borrow();
        let Some(stock) = shared.stock() else { return Act::None };
        let plan = stock.survey.plan();
        if let Some(why) = plan.refused() {
            return Act::Ask(Ask {
                title: "That cannot be done".to_owned(),
                lines: stock::head(&stock.tilded(why)),
                risk: Risk::Reads,
                yes: "All right".to_owned(),
                word: None,
                tag: stock::NOTHING,
            });
        }
        if plan.acts() == 0 {
            let said = if stock.survey.by_hand() > 0 {
                "Nothing left that stockpot can do. Enter on a ! line says what is yours to do"
            } else {
                "Claude Code is set up. Nothing to do"
            };
            return Act::Say(said.to_owned(), Tone::Good);
        }
        let lines = plan
            .steps
            .iter()
            .filter(|step| step.acts())
            .flat_map(|step| stock::lines_of(step, stock))
            .collect();
        Act::Ask(Ask {
            title: "Set Claude Code up?".to_owned(),
            lines,
            risk: Risk::Changes,
            yes: "Set up".to_owned(),
            word: None,
            tag: ASK,
        })
    }

    /// The page that says what the row under the cursor is about.
    fn explain(&self) -> Act {
        let shared = self.shared.borrow();
        let Some(stock) = shared.stock() else { return Act::None };
        shown(stock)
            .get(self.rows.at)
            .map_or(Act::None, |row| Act::Push(Box::new(Reader::of(row.name.clone(), &row.more))))
    }

    fn look_again(&self, cx: &Cx<'_>) -> Act {
        self.shared.borrow_mut().start(cx.dir);
        Act::Refresh
    }
}

impl View for Checklist {
    fn title(&self) -> String {
        "Setup".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        let shared = self.shared.borrow();
        let mut hints = vec![hint("↑↓", "move"), hint("enter", "explain")];
        if shared.stock().is_some_and(|stock| stock.survey.missing() > 0) {
            hints.insert(0, hint("a", "set up what is missing"));
        }
        hints.push(hint("r", "look again"));
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let shared = self.shared.borrow();
        let Some(stock) = shared.stock() else {
            match shared.error() {
                Some(why) => empty(f, area, "Claude Code could not be looked at", &plain(why)),
                None => waiting(f, area, "Looking at how Claude Code is set up", cx.clock),
            }
            return;
        };
        let rows = shown(stock);
        self.rows.fit(rows.len());
        let (name, rest) = top(area, 2);
        let items = stock.survey.items.len();
        let open = stock.survey.missing().saturating_add(stock.survey.by_hand());
        let mut title = heading("  is claude code set up?");
        title.spans.push(match (open, stock.survey.missing()) {
            (0, _) => toned("  yes, all of it. Nothing to do here", Tone::Good),
            (_, 0) => faint(format!(
                "  {} of {items} in place, the rest is yours",
                items.saturating_sub(open)
            )),
            _ => faint(format!(
                "  {} of {items} in place · a sets up the rest",
                items.saturating_sub(open)
            )),
        });
        if shared.running() {
            title.spans.push(faint("  looking again"));
        }
        f.render_widget(Paragraph::new(vec![Line::default(), title]), name);

        let least = u16::try_from(rows.len().min(3)).unwrap_or(3);
        let (list, foot) = bottom(rest, 4.min(rest.height.saturating_sub(least)));
        self.list = list;
        let width = usize::from(list.width);
        let longest = rows.iter().map(|row| row.name.chars().count()).max().unwrap_or(0);
        let window = self.rows.window(usize::from(list.height));
        let lines: Vec<Line<'static>> = window
            .filter_map(|at| rows.get(at).map(|row| (at, row)))
            .map(|(at, row)| {
                Row {
                    mark: toned(row.mark, row.tone),
                    name: &row.name,
                    detail: &row.detail,
                    right: faint(stock::aside(row.right, width >= 80)),
                    picked: at == self.rows.at,
                    name_width: longest,
                }
                .line(width)
            })
            .collect();
        f.render_widget(Paragraph::new(lines), list);

        // The whole of what the row under the cursor says, for when it was cut.
        if let Some(row) = rows.get(self.rows.at) {
            let words = usize::from(foot.width).saturating_sub(4);
            let mut lines = vec![Line::default()];
            lines.extend(
                fold(&row.detail, words)
                    .into_iter()
                    .take(usize::from(foot.height.saturating_sub(1)))
                    .map(|line| Line::from(vec![faint("  "), muted(line)])),
            );
            f.render_widget(Paragraph::new(lines), foot);
        }
    }

    fn key(&mut self, key: KeyEvent, cx: &Cx<'_>) -> Act {
        if self.rows.key(key) {
            return Act::Redraw;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return Act::Pass;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ') => self.explain(),
            KeyCode::Char('a') => self.ask(),
            KeyCode::Char('r') => self.look_again(cx),
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, cx: &Cx<'_>) -> Act {
        let mut shared = self.shared.borrow_mut();
        // Once the screen has had its first look, so that the tab's mark
        // is there before the tab is opened.
        if cx.looked && !shared.started() {
            shared.start(cx.dir);
        }
        if shared.poll() { Act::Redraw } else { Act::None }
    }

    fn reply(&mut self, reply: &Reply, cx: &Cx<'_>) -> Act {
        // Every part hears every answer. The folder of repositories is the
        // whole tab's, so one part takes it: this one, which is always there.
        if let Some(act) = stock::scope_reply(&self.shared, reply, cx) {
            return act;
        }
        match reply {
            Reply::Yes(ASK) => Act::Run(Run {
                title: "Set up Claude Code".to_owned(),
                args: vec!["setup".to_owned(), "--apply".to_owned()],
                tag: RUN,
                party: true,
                ..Run::default()
            }),
            Reply::Ran(RUN, code) => {
                self.shared.borrow_mut().start(cx.dir);
                if *code == Some(0) {
                    let next = "Restart Claude Code or run /reload-plugins, then try /stockpot";
                    Act::Say(next.to_owned(), Tone::Good)
                } else {
                    Act::Redraw
                }
            }
            _ => Act::None,
        }
    }

    fn shown(&mut self, cx: &Cx<'_>) -> Act {
        self.shared.borrow_mut().refresh(cx.dir);
        Act::None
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
        if self.rows.at == before { self.explain() } else { Act::Redraw }
    }

    fn busy(&self) -> bool {
        self.shared.borrow().running()
    }

    fn badge(&self, _cx: &Cx<'_>) -> Option<(String, Tone)> {
        let shared = self.shared.borrow();
        let stock = shared.stock()?;
        let open = stock.survey.missing().saturating_add(stock.survey.by_hand());
        if open > 0 {
            return Some((open.to_string(), Tone::Warn));
        }
        stock.trouble().map(|(count, tone)| (count.to_string(), tone))
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![
            (
                "Look at Claude Code's setup again".to_owned(),
                "read the settings, plugins, hooks and servers once more".to_owned(),
            ),
            (
                "Set up Claude Code".to_owned(),
                "the plan first, then stockpot setup --apply".to_owned(),
            ),
        ]
    }

    fn command(&mut self, index: usize, cx: &Cx<'_>) -> Act {
        if index == 0 { self.look_again(cx) } else { self.ask() }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::{
        snapshot::Snapshot,
        ui::tabs::{self, claude::stock::testing::Kitchen},
    };

    fn press(page: &mut Checklist, code: KeyCode, cx: &Cx<'_>) -> Act {
        page.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    fn drawn(page: &mut Checklist, width: u16, height: u16, cx: &Cx<'_>) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| page.draw(f, f.area(), cx)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_checklist_is_drawn_with_a_mark_each_and_counted_on_the_tab() {
        let kitchen = Kitchen::empty();
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = Checklist::new(kitchen.shared());
        let text = drawn(&mut page, 110, 24, &cx);
        for name in [
            "stockpot on PATH",
            "Claude Code",
            "Time and CI",
            "Status line",
            "MCP server",
            "GitHub token",
        ] {
            assert!(text.contains(name), "{name}: {text}");
        }
        assert!(text.contains("IS CLAUDE CODE SET UP?"), "{text}");
        assert!(text.contains("a sets up the rest"), "{text}");
        assert!(text.contains("+ Time and CI") && text.contains("! GitHub token"), "{text}");
        // Two that apply would do, three that are the person's own.
        let (count, tone) = page.badge(&cx).unwrap();
        assert_eq!(tone, Tone::Warn);
        let stock_open = {
            let shared = page.shared.borrow();
            let survey = &shared.stock().unwrap().survey;
            survey.missing() + survey.by_hand()
        };
        assert_eq!(count, stock_open.to_string());
        assert!(page.hints(&cx).iter().any(|hint| hint.keys == "a"));
    }

    #[test]
    fn a_asks_with_every_step_and_only_a_yes_runs_setup() {
        let kitchen = Kitchen::empty();
        let snapshot = Snapshot::default();
        let mut cx = tabs::test_cx(&snapshot);
        cx.dir = &kitchen.repo;
        let mut page = Checklist::new(kitchen.shared());
        let Act::Ask(ask) = press(&mut page, KeyCode::Char('a'), &cx) else { panic!("a asks") };
        assert_eq!((ask.tag, ask.risk), (ASK, Risk::Changes));
        let text = ask.lines.join("\n");
        assert!(text.contains("Wire the classic hooks into ~/cfg/settings.json"), "{text}");
        assert!(text.contains("make ~/cfg/settings.json"), "{text}");
        assert!(
            ask.lines.iter().all(|line| line.chars().count() <= 54),
            "the sheet cuts nothing: {text}"
        );
        assert!(ask.lines.len() < 20, "a whole file of JSON is not read out: {text}");
        assert!(text.contains("Point the status line at stockpot"), "{text}");
        assert!(!kitchen.config.join("settings.json").exists(), "asking wrote nothing");

        assert!(matches!(page.reply(&Reply::No(ASK), &cx), Act::None));
        let Act::Run(run) = page.reply(&Reply::Yes(ASK), &cx) else { panic!("yes runs") };
        assert_eq!(run.args, ["setup", "--apply"]);
        assert_eq!((run.tag, run.program.is_none()), (RUN, true));
        assert!(!kitchen.config.join("settings.json").exists(), "the page itself changes nothing");
        // When the command has ended the page looks again and says what is next.
        let Act::Say(next, Tone::Good) = page.reply(&Reply::Ran(RUN, Some(0)), &cx) else {
            panic!()
        };
        assert!(next.contains("/reload-plugins") && next.contains("/stockpot"), "{next}");
        assert!(page.busy(), "a new look is under way");
        assert!(matches!(page.reply(&Reply::Ran(RUN, Some(1)), &cx), Act::Redraw));
        assert!(matches!(page.reply(&Reply::Yes("someone.else"), &cx), Act::None));
    }

    #[test]
    fn enter_explains_the_row_and_the_doctor_s_findings_are_rows_too() {
        let kitchen = Kitchen::stocked();
        // A hook whose program is nowhere: something for the doctor to find.
        let settings = kitchen.config.join("settings.json");
        let mut doc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
        doc["statusLine"]["command"] = "/nowhere/at/all line".into();
        std::fs::write(&settings, doc.to_string()).unwrap();
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = Checklist::new(kitchen.shared());
        let problems = page.shared.borrow().stock().unwrap().problems.len();
        assert!(problems > 0, "the doctor finds the status line that cannot run");
        let text = drawn(&mut page, 120, 30, &cx);
        assert!(text.contains("/nowhere/at/all"), "{text}");

        let Act::Push(about) = press(&mut page, KeyCode::Enter, &cx) else {
            panic!("enter explains")
        };
        assert_eq!(about.title(), "stockpot on PATH");
        press(&mut page, KeyCode::End, &cx);
        let Act::Push(about) = press(&mut page, KeyCode::Enter, &cx) else { panic!() };
        assert!(["error", "warning", "note"].contains(&about.title().as_str()));
    }

    #[test]
    fn why_it_is_the_plugin_or_the_hooks_is_said_once() {
        let kitchen = Kitchen::empty();
        let mut stock = kitchen.stock();
        let why = stock.survey.why.clone();
        assert_ne!(why, "");
        let at = stock.survey.items.iter().position(|item| item.key == "time").unwrap();
        // The row says it itself while there is something to do.
        let more = shown(&stock)[at].more.join("\n");
        assert_eq!(more.matches(why.as_str()).count(), 1, "{more}");
        assert!(!more.contains("Why the"), "{more}");
        // When the row has nothing to say about it, the page still does.
        stock.survey.items[at].detail = "It is all in place.".to_owned();
        let more = shown(&stock)[at].more.join("\n");
        assert!(more.contains("Why the") && more.contains(&stock.tilded(&why)), "{more}");
    }

    #[test]
    fn with_everything_in_place_it_says_so_and_has_no_mark() {
        let kitchen = Kitchen::empty();
        let mut stock = kitchen.stock();
        for item in &mut stock.survey.items {
            item.state = State::Done;
            item.would.clear();
        }
        stock.survey.steps.clear();
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = Checklist::new(stock::Shared::holding(stock));
        let text = drawn(&mut page, 100, 20, &cx);
        assert!(text.contains("yes, all of it. Nothing to do here"), "{text}");
        assert_eq!(page.badge(&cx), None);
        assert!(!page.hints(&cx).iter().any(|hint| hint.keys == "a"));
        assert!(matches!(press(&mut page, KeyCode::Char('a'), &cx), Act::Say(_, Tone::Good)));
    }

    #[test]
    fn it_waits_for_the_first_look_and_starts_one_only_after_the_screen_s() {
        let snapshot = Snapshot::default();
        let mut cx = tabs::test_cx(&snapshot);
        let shared = stock::Shared::new(|_, _| Err("the folder is gone".to_owned()));
        let mut page = Checklist::new(shared);
        cx.looked = false;
        assert!(matches!(page.tick(&cx), Act::None));
        assert!(!page.shared.borrow().started(), "not before the screen has looked");
        assert!(drawn(&mut page, 80, 12, &cx).contains("Looking at how Claude Code is set up"));
        assert_eq!(page.badge(&cx), None);
        cx.looked = true;
        page.tick(&cx);
        assert!(page.shared.borrow().started());
        while page.shared.borrow().running() {
            page.tick(&cx);
            std::thread::yield_now();
        }
        let text = drawn(&mut page, 80, 12, &cx);
        assert!(
            text.contains("could not be looked at") && text.contains("the folder is gone"),
            "{text}"
        );
        for (width, height) in [(34, 6), (50, 12), (220, 70)] {
            drawn(&mut page, width, height, &cx);
        }
    }

    #[test]
    fn the_keys_that_work_everywhere_are_left_alone() {
        let kitchen = Kitchen::empty();
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut page = Checklist::new(kitchen.shared());
        for code in [
            KeyCode::Char('1'),
            KeyCode::Tab,
            KeyCode::Char('?'),
            KeyCode::Char(':'),
            KeyCode::Char('q'),
            KeyCode::Char('t'),
            KeyCode::Esc,
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Char('h'),
            KeyCode::Char('l'),
        ] {
            assert!(matches!(press(&mut page, code, &cx), Act::Pass), "{code:?}");
        }
        for (width, height) in [(34, 6), (70, 18), (132, 43)] {
            drawn(&mut page, width, height, &cx);
        }
    }
}
