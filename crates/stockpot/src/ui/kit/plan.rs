//! A plan: the steps something would take, each one to keep or leave out,
//! shown before anything is done. Nothing in here does a step. It only
//! makes the question that is asked before the steps are run.

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use super::{
    draw::{self, Row, faint, muted, toned},
    rows::Rows,
};
use crate::{
    theme,
    ui::view::{Ask, Risk, Tone},
};

/// One thing a plan would do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Step {
    /// What the command calls it: a module, a device, a path.
    pub id: String,
    /// What a person calls it.
    pub name: String,
    /// What would happen: "1.90 to 1.91", "frees 2.1 GB".
    pub detail: String,
    /// At the right edge: a size, a count.
    pub right: String,
    /// Whether it is part of the plan as it stands.
    pub on: bool,
    /// Whether it can be chosen at all. A step that is up to date, or one
    /// that cannot be done here, is shown and cannot be turned on.
    pub open: bool,
    /// How much it puts at stake.
    pub risk: Risk,
    /// How it stands, for the mark of a step that is not open.
    pub tone: Tone,
    /// A heading drawn above it, when it starts a group.
    pub group: Option<String>,
}

impl Step {
    /// A step that can be chosen, on to begin with.
    pub(crate) fn open(
        id: impl Into<String>,
        name: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            detail: detail.into(),
            on: true,
            open: true,
            risk: Risk::Changes,
            ..Self::default()
        }
    }

    /// A step that is only shown: nothing to do for it, or nothing that can be done.
    pub(crate) fn shown(name: impl Into<String>, detail: impl Into<String>, tone: Tone) -> Self {
        Self { name: name.into(), detail: detail.into(), tone, ..Self::default() }
    }

    /// The same step, off until someone turns it on.
    #[must_use]
    pub(crate) fn off(self) -> Self {
        Self { on: false, ..self }
    }

    /// The same step with this at stake.
    #[must_use]
    pub(crate) fn risking(self, risk: Risk) -> Self {
        Self { risk, ..self }
    }

    /// The same step with this at its right edge.
    #[must_use]
    pub(crate) fn with_right(self, right: impl Into<String>) -> Self {
        Self { right: right.into(), ..self }
    }

    /// The same step under a heading.
    #[must_use]
    pub(crate) fn under(self, group: impl Into<String>) -> Self {
        Self { group: Some(group.into()), ..self }
    }
}

/// The steps and the cursor over them.
#[derive(Debug, Default)]
pub(crate) struct PlanList {
    steps: Vec<Step>,
    rows: Rows,
    /// Which line each step was last drawn on, for the mouse.
    drawn: Vec<(u16, usize)>,
}

impl PlanList {
    /// A plan of these steps.
    pub(crate) fn new(steps: Vec<Step>) -> Self {
        let mut list = Self::default();
        list.set(steps);
        list
    }

    /// New steps. What was turned off by hand stays off, by id.
    pub(crate) fn set(&mut self, mut steps: Vec<Step>) {
        for step in &mut steps {
            if let Some(before) =
                self.steps.iter().find(|s| s.open && s.id == step.id && !s.id.is_empty())
            {
                step.on = before.on && step.open;
            }
        }
        self.steps = steps;
        self.rows.fit(self.steps.len());
    }

    /// Every step.
    pub(crate) fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// The steps that are on.
    pub(crate) fn chosen(&self) -> Vec<&Step> {
        self.steps.iter().filter(|step| step.open && step.on).collect()
    }

    /// The ids of the steps that are on.
    pub(crate) fn chosen_ids(&self) -> Vec<String> {
        self.chosen().into_iter().map(|step| step.id.clone()).collect()
    }

    /// Whether every step that can be chosen is on.
    pub(crate) fn all_on(&self) -> bool {
        self.steps.iter().filter(|step| step.open).all(|step| step.on)
    }

    /// The step under the cursor.
    pub(crate) fn current(&self) -> Option<&Step> {
        self.steps.get(self.rows.at)
    }

    /// The most that any chosen step puts at stake.
    pub(crate) fn risk(&self) -> Risk {
        self.chosen().into_iter().map(|step| step.risk).max().unwrap_or_default()
    }

    /// Moves the cursor, and turns steps on and off: space for the one under
    /// the cursor, `*` for all of them. Whether the key was used.
    pub(crate) fn key(&mut self, key: KeyEvent) -> bool {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return self.rows.key(key);
        }
        match key.code {
            KeyCode::Char(' ') => {
                if let Some(step) = self.steps.get_mut(self.rows.at)
                    && step.open
                {
                    step.on = !step.on;
                }
                // On to the next, so that a run of them is space, space, space.
                let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
                self.rows.key(down);
                true
            }
            KeyCode::Char('*') => {
                let on = !self.all_on();
                for step in self.steps.iter_mut().filter(|step| step.open) {
                    step.on = on;
                }
                true
            }
            _ => self.rows.key(key),
        }
    }

    /// The wheel moves the cursor.
    pub(crate) fn wheel(&mut self, down: bool) {
        self.rows.wheel(down);
    }

    /// A click on a step puts the cursor there; a second one on the same step
    /// turns it. Whether a step was hit.
    pub(crate) fn click(&mut self, y: u16) -> bool {
        let Some(&(_, at)) = self.drawn.iter().find(|(line, _)| *line == y) else { return false };
        if self.rows.at == at {
            if let Some(step) = self.steps.get_mut(at)
                && step.open
            {
                step.on = !step.on;
            }
        } else {
            self.rows.at = at;
        }
        true
    }

    /// One line that says what is chosen: "4 of 6 chosen".
    pub(crate) fn summary(&self) -> String {
        let open = self.steps.iter().filter(|step| step.open).count();
        match (self.chosen().len(), open) {
            (_, 0) => "nothing to do".to_owned(),
            (on, open) if on == open => format!("all {open} chosen"),
            (on, open) => format!("{on} of {open} chosen"),
        }
    }

    /// The question to ask before the chosen steps are run: every one of
    /// them, by name, with the most that is at stake.
    pub(crate) fn ask(&self, title: &str, yes: &str, tag: &'static str) -> Ask {
        let lines = self
            .chosen()
            .into_iter()
            .map(|step| {
                if step.detail.is_empty() {
                    step.name.clone()
                } else {
                    format!("{}: {}", step.name, step.detail)
                }
            })
            .collect();
        Ask {
            title: title.to_owned(),
            lines,
            risk: self.risk(),
            yes: yes.to_owned(),
            word: None,
            tag,
        }
    }

    /// Draws the steps, with their headings, the cursor's row lit when `focus`.
    pub(crate) fn draw(&mut self, f: &mut Frame<'_>, area: Rect, focus: bool) {
        self.drawn.clear();
        let width = usize::from(area.width);
        let name_width =
            self.steps.iter().map(|step| draw_width(&step.name)).max().unwrap_or(0).min(width / 3);
        // A heading takes a line of its own, so fewer steps fit than lines.
        let headings = self.steps.iter().filter(|step| step.group.is_some()).count();
        let window = self.rows.window(usize::from(area.height).saturating_sub(headings.min(3)));
        let mut lines = Vec::new();
        for at in window {
            let Some(step) = self.steps.get(at) else { continue };
            if let Some(group) = &step.group {
                if !lines.is_empty() {
                    lines.push(Line::default());
                }
                lines.push(draw::heading(group));
            }
            let mark = match (step.open, step.on) {
                (true, true) => Span::styled(
                    "◉",
                    Style::new().fg(draw::risk(step.risk)).add_modifier(Modifier::BOLD),
                ),
                (true, false) => faint("○"),
                (false, _) => toned(draw::mark(step.tone), step.tone),
            };
            let line = u16::try_from(lines.len()).unwrap_or(u16::MAX);
            if line < area.height {
                self.drawn.push((area.y.saturating_add(line), at));
            }
            let mut row = Row {
                mark,
                name: &step.name,
                detail: &step.detail,
                right: muted(step.right.clone()),
                picked: focus && at == self.rows.at,
                name_width,
            }
            .line(width);
            if step.open && !step.on {
                let style = row.style.fg(theme::muted());
                row = row.style(style);
            }
            lines.push(row);
        }
        f.render_widget(Paragraph::new(lines), area);
    }
}

fn draw_width(text: &str) -> usize {
    super::text::cells(text)
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;

    fn press(list: &mut PlanList, code: KeyCode) -> bool {
        list.key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn plan() -> PlanList {
        PlanList::new(vec![
            Step::open("rust", "Rust", "1.90 to 1.91").under("Updates"),
            Step::open("node", "Node", "24 to 25"),
            Step::shown("Go", "up to date", Tone::Good),
            Step::open("cache", "Caches", "frees 2 GB")
                .risking(Risk::Destroys)
                .off()
                .under("Space"),
        ])
    }

    #[test]
    fn space_turns_a_step_and_moves_on() {
        let mut list = plan();
        assert_eq!(list.chosen_ids(), ["rust", "node"]);
        press(&mut list, KeyCode::Char(' '));
        assert_eq!(list.chosen_ids(), ["node"]);
        assert_eq!(list.current().map(|s| s.id.as_str()), Some("node"));
        // A step that is only shown cannot be turned on.
        press(&mut list, KeyCode::Down);
        press(&mut list, KeyCode::Char(' '));
        assert_eq!(list.chosen_ids(), ["node"]);
        assert_eq!(list.summary(), "1 of 3 chosen");
    }

    #[test]
    fn a_star_turns_all_of_them() {
        let mut list = plan();
        assert!(!list.all_on());
        press(&mut list, KeyCode::Char('*'));
        assert_eq!(list.chosen_ids(), ["rust", "node", "cache"]);
        assert_eq!(list.summary(), "all 3 chosen");
        press(&mut list, KeyCode::Char('*'));
        assert_eq!(list.chosen(), Vec::<&Step>::new());
        assert_eq!(PlanList::default().summary(), "nothing to do");
    }

    #[test]
    fn the_question_names_every_chosen_step_and_the_most_at_stake() {
        let mut list = plan();
        let ask = list.ask("Update?", "Update", "go");
        assert_eq!(ask.lines, ["Rust: 1.90 to 1.91", "Node: 24 to 25"]);
        assert_eq!((ask.risk, ask.tag), (Risk::Changes, "go"));
        press(&mut list, KeyCode::Char('*'));
        assert_eq!(list.ask("Update?", "Update", "go").risk, Risk::Destroys);
        press(&mut list, KeyCode::Char('*'));
        let nothing = list.ask("Update?", "Update", "go");
        assert_eq!(nothing.lines, Vec::<String>::new());
        assert_eq!(nothing.risk, Risk::Reads);
    }

    #[test]
    fn a_new_plan_keeps_what_was_turned_off_by_hand() {
        let mut list = plan();
        press(&mut list, KeyCode::Char(' '));
        list.set(vec![
            Step::open("rust", "Rust", "1.90 to 1.92"),
            Step::open("deno", "Deno", "new"),
        ]);
        assert_eq!(list.chosen_ids(), ["deno"]);
    }

    #[test]
    fn it_draws_marks_headings_and_takes_clicks() {
        let mut list = plan();
        let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
        terminal.draw(|f| list.draw(f, f.area(), true)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let row = |y: u16| {
            (0..40)
                .map(|x| buffer[(x, y)].symbol().to_owned())
                .collect::<String>()
                .trim_end()
                .to_owned()
        };
        assert_eq!(row(0), "UPDATES");
        assert_eq!(row(1), "▌◉ Rust    1.90 to 1.91");
        assert_eq!(row(2), " ◉ Node    24 to 25");
        assert_eq!(row(3), " ✓ Go      up to date");
        assert_eq!(row(5), "SPACE");
        assert_eq!(row(6), " ○ Caches  frees 2 GB");
        // The first click moves the cursor, the second turns the step.
        assert!(list.click(6));
        assert_eq!(list.chosen_ids(), ["rust", "node"]);
        assert!(list.click(6));
        assert_eq!(list.chosen_ids(), ["rust", "node", "cache"]);
        assert!(!list.click(5));
    }
}
