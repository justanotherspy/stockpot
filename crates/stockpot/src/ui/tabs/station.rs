//! The Station tab: whether this machine is set up to work on.
//!
//! Its first page is `stockpot doctor` as a list: what is in place, what is
//! not, and for each thing that is not, the page or the command that puts it
//! right. The checks run off the screen's thread.

use std::time::Duration;

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    text::Line,
    widgets::Paragraph,
};

use super::menu::Menu;
use crate::{
    doctor::{self, Mark},
    ui::{
        catalog,
        command::CommandPage,
        kit::{
            draw::{Row, bottom, faint, heading, muted, toned, top, waiting},
            rows::Rows,
            sections::Sections,
            task::Task,
            text::fold,
        },
        view::{Act, Cx, Hint, Tone, View, hint},
    },
};

/// A few words about the tab, over its list of commands.
pub(crate) const ABOUT: &str = "Whether this machine is set up to work on: stockpot's short names, \
                         Claude Code, a GitHub token, the mail count, a backup and the toolchain.";

/// The picture that goes with it.
pub(crate) const SCENE: usize = 6;

/// The step that wires the hooks and the status line.
pub(crate) const CLAUDE_CODE: &str = "Claude Code";

/// How long a look at the machine stays good enough.
const FRESH: Duration = Duration::from_secs(20);

/// What puts a step right.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fix {
    /// A tab that deals with it.
    Tab(&'static str),
    /// A command, by its words.
    Command(&'static [&'static str]),
}

/// One thing that has to be in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Step {
    /// Whether it is.
    pub ready: bool,
    /// Whether its absence breaks something, and is not just something left out.
    pub broken: bool,
    /// What it is.
    pub name: &'static str,
    /// How it stands.
    pub detail: String,
    /// What puts it right, when something here can.
    pub fix: Option<Fix>,
}

impl Step {
    /// How it reads at a glance.
    pub(crate) const fn tone(&self) -> Tone {
        match (self.ready, self.broken) {
            (true, _) => Tone::Good,
            (false, true) => Tone::Bad,
            (false, false) => Tone::Warn,
        }
    }
}

/// `stockpot doctor`'s checks as steps to take.
pub(crate) fn steps(checks: Vec<(Mark, &'static str, String)>) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut apart = Vec::new();
    for (mark, what, detail) in checks {
        let ready = matches!(mark, Mark::Good);
        let (name, fix) = match what {
            "binary" => continue,
            // The names are one step, not one each.
            tool if crate::TOOLS.contains(&tool) => {
                if !ready {
                    apart.push(tool);
                }
                continue;
            }
            "settings" => (CLAUDE_CODE, Some(Fix::Tab(super::CLAUDE))),
            "github" => ("GitHub", None),
            "mail" => ("Mail count", None),
            "backup" => ("Backup", Some(Fix::Tab(super::BACKUPS))),
            "toolchain" => ("Updates", None),
            other => (other, None),
        };
        let fix = fix.filter(|_| !ready);
        // Which command does it is what Enter is for.
        let detail = match detail.split_once(" (stockpot ") {
            Some((before, _)) if fix.is_some() => before.to_owned(),
            _ => detail,
        };
        steps.push(Step { ready, broken: matches!(mark, Mark::Bad), name, detail, fix });
    }
    let detail = if apart.is_empty() {
        "garlic, garnish, shuck and restock all run this".to_owned()
    } else {
        format!("{} do not run this yet", apart.join(", "))
    };
    let fix = (!apart.is_empty()).then_some(Fix::Command(&["link"]));
    steps.insert(
        1.min(steps.len()),
        Step { ready: apart.is_empty(), broken: false, name: "Short names", detail, fix },
    );
    steps
}

/// The steps as they stand now. Slow enough to keep off the screen's thread.
pub(crate) fn look() -> Vec<Step> {
    steps(doctor::checks())
}

/// The tab's first page.
pub(crate) fn page() -> Box<dyn View> {
    let commands = Menu::new(super::STATION, ABOUT, SCENE);
    Box::new(Sections::new("Station", vec![Box::new(Checks::default()), Box::new(commands)]))
}

/// The checks, as a list.
#[derive(Default)]
struct Checks {
    task: Task<Vec<Step>>,
    rows: Rows,
    list: Rect,
}

impl Checks {
    fn steps(&self) -> &[Step] {
        self.task.get().map_or(&[], Vec::as_slice)
    }

    fn fix(&self) -> Act {
        match self.steps().get(self.rows.at).and_then(|step| step.fix) {
            Some(Fix::Tab(tab)) => Act::Go(tab),
            Some(Fix::Command(words)) => catalog::find(words)
                .map_or(Act::None, |entry| Act::Push(Box::new(CommandPage::new(entry)))),
            None => Act::Say("Nothing here can do that for you".to_owned(), Tone::Plain),
        }
    }
}

impl View for Checks {
    fn title(&self) -> String {
        "Checks".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        let mut hints = vec![hint("↑↓", "move")];
        if self.steps().get(self.rows.at).is_some_and(|step| step.fix.is_some()) {
            hints.push(hint("enter", "put it right"));
        }
        hints.push(hint("r", "check again"));
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let Some(steps) = self.task.get() else {
            waiting(f, area, "Checking this machine", cx.clock);
            return;
        };
        self.rows.fit(steps.len());
        let (name, rest) = top(area, 2);
        let ready = steps.iter().filter(|step| step.ready).count();
        let mut title = heading("  is this machine set up?");
        title.spans.push(faint(format!("  {ready} of {} in place", steps.len())));
        if self.task.running() {
            title.spans.push(faint("  checking again"));
        }
        f.render_widget(Paragraph::new(vec![Line::default(), title]), name);

        let least = u16::try_from(steps.len().min(3)).unwrap_or(3);
        let (list, foot) = bottom(rest, 4.min(rest.height.saturating_sub(least)));
        self.list = list;
        let width = usize::from(list.width);
        let longest = steps.iter().map(|step| step.name.chars().count()).max().unwrap_or(0);
        let window = self.rows.window(usize::from(list.height));
        let lines: Vec<Line<'static>> = window
            .filter_map(|at| steps.get(at).map(|step| (at, step)))
            .map(|(at, step)| {
                let picked = at == self.rows.at;
                let mark = match step.tone() {
                    Tone::Good => "✓",
                    Tone::Bad => "✗",
                    _ => "·",
                };
                let right = match step.fix {
                    Some(_) if picked => "enter puts it right",
                    Some(_) => "can be put right",
                    None => "",
                };
                Row {
                    mark: toned(mark, step.tone()),
                    name: step.name,
                    detail: &step.detail,
                    right: faint(if width >= 70 { right } else { "" }),
                    picked,
                    name_width: longest,
                }
                .line(width)
            })
            .collect();
        f.render_widget(Paragraph::new(lines), list);

        // The whole of what the row under the cursor says, for when it was cut.
        if let Some(step) = steps.get(self.rows.at) {
            let words = usize::from(foot.width).saturating_sub(4);
            let mut lines = vec![Line::default()];
            lines.extend(
                fold(&step.detail, words)
                    .into_iter()
                    .take(usize::from(foot.height.saturating_sub(1)))
                    .map(|line| Line::from(vec![faint("  "), muted(line)])),
            );
            f.render_widget(Paragraph::new(lines), foot);
        }
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        if self.rows.key(key) {
            return Act::Redraw;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ') => self.fix(),
            KeyCode::Char('r') => {
                self.task.start(look);
                // The rest of the screen looks again with it.
                Act::Refresh
            }
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        if self.task.poll() { Act::Redraw } else { Act::None }
    }

    fn shown(&mut self, _cx: &Cx<'_>) -> Act {
        self.task.refresh(FRESH, look);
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
        if self.rows.at == before { self.fix() } else { Act::Redraw }
    }

    fn busy(&self) -> bool {
        self.task.running()
    }

    fn badge(&self, _cx: &Cx<'_>) -> Option<(String, Tone)> {
        let broken = self.steps().iter().filter(|step| step.broken && !step.ready).count();
        (broken > 0).then(|| (broken.to_string(), Tone::Bad))
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![(
            "Check this machine again".to_owned(),
            "run the doctor's checks once more".to_owned(),
        )]
    }

    fn command(&mut self, _index: usize, _cx: &Cx<'_>) -> Act {
        self.task.start(look);
        Act::Refresh
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, crossterm::event::KeyModifiers};

    use super::*;
    use crate::{snapshot::Snapshot, ui::tabs};

    fn some() -> Vec<Step> {
        steps(vec![
            (Mark::Good, "binary", String::new()),
            (Mark::Good, "garlic", String::new()),
            (Mark::Note, "shuck", String::new()),
            (Mark::Good, "settings", "wired".into()),
            (Mark::Bad, "github", "no token: set GITHUB_TOKEN".into()),
            (Mark::Note, "backup", "never (stockpot freeze makes one)".into()),
        ])
    }

    #[test]
    fn the_names_are_one_step_and_a_ready_one_needs_no_fix() {
        let steps = some();
        let seen: Vec<_> = steps.iter().map(|s| (s.name, s.tone(), s.fix)).collect();
        assert_eq!(
            seen,
            [
                ("Claude Code", Tone::Good, None),
                ("Short names", Tone::Warn, Some(Fix::Command(&["link"]))),
                ("GitHub", Tone::Bad, None),
                ("Backup", Tone::Warn, Some(Fix::Tab("backups"))),
            ]
        );
        assert_eq!(steps[1].detail, "shuck do not run this yet");
        // The command that does it is behind Enter, so the words need not say it.
        assert_eq!(steps[3].detail, "never");
    }

    #[test]
    fn every_fix_leads_somewhere() {
        let ids: Vec<_> = tabs::all().iter().map(|tab| tab.id).collect();
        let all = steps(
            ["binary", "garlic", "settings", "github", "mail", "backup", "toolchain"]
                .into_iter()
                .map(|what| (Mark::Note, what, String::new()))
                .collect(),
        );
        assert!(all.iter().any(|step| step.fix.is_some()));
        for step in all {
            match step.fix {
                Some(Fix::Tab(tab)) => assert!(ids.contains(&tab), "{}", step.name),
                Some(Fix::Command(words)) => assert!(catalog::find(words).is_some(), "{words:?}"),
                None => {}
            }
        }
    }

    #[test]
    fn enter_puts_the_step_under_the_cursor_right() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut checks = Checks::default();
        checks.task.start(some);
        while !checks.task.poll() {
            std::thread::yield_now();
        }
        let mut terminal = Terminal::new(TestBackend::new(90, 20)).unwrap();
        terminal.draw(|f| checks.draw(f, f.area(), &cx)).unwrap();
        let text: String =
            terminal.backend().buffer().content.iter().map(ratatui::buffer::Cell::symbol).collect();
        assert!(text.contains("1 of 4 in place"), "{text}");
        assert_eq!(checks.badge(&cx), Some(("1".to_owned(), Tone::Bad)));

        let press =
            |checks: &mut Checks, code| checks.key(KeyEvent::new(code, KeyModifiers::NONE), &cx);
        assert!(matches!(press(&mut checks, KeyCode::Enter), Act::Say(..)));
        press(&mut checks, KeyCode::Down);
        let Act::Push(page) = press(&mut checks, KeyCode::Enter) else { panic!("link opens") };
        assert_eq!(page.title(), "Link the tools");
        press(&mut checks, KeyCode::End);
        assert!(matches!(press(&mut checks, KeyCode::Enter), Act::Go("backups")));
    }

    #[test]
    fn the_page_draws_at_any_size_with_and_without_an_answer() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        for (width, height) in [(34, 6), (60, 12), (120, 40)] {
            let mut checks = Checks::default();
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|f| checks.draw(f, f.area(), &cx)).unwrap();
            checks.task.start(some);
            while !checks.task.poll() {
                std::thread::yield_now();
            }
            terminal.draw(|f| checks.draw(f, f.area(), &cx)).unwrap();
        }
    }
}
