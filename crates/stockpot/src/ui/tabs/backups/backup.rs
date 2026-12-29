//! The Backup page: how the last backup stands, what the next one would
//! take and where it would go, and the key that makes it.
//!
//! The page only reads. `a` asks, and a yes runs `stockpot freeze --apply`
//! in the terminal inside the screen, where the passphrase is typed.

use std::{fmt::Write as _, path::PathBuf, sync::Arc, time::Duration};

use freezer::{BackupPlan, Freeze, Health, Last, Place};
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    text::Line,
    widgets::Paragraph,
};

use super::{
    lines::{asked, folded, told},
    source::Freezer,
};
use crate::ui::{
    kit::{
        draw::{self, accent, bottom, faint, heading, muted, spinner, toned, top, waiting},
        plan::{PlanList, Step},
        task::Task,
        text::plain,
    },
    view::{Act, Ask, Cx, Hint, Prompt, Reply, Risk, Run, Tone, View, hint},
};

/// The question before a backup.
const APPLY: &str = "backups.backup.apply";
/// The backup itself.
const RAN: &str = "backups.backup.ran";
/// The prompt for another backup folder.
const TO: &str = "backups.backup.to";
/// The question before the keyring forgets the passphrase.
const FORGET: &str = "backups.backup.forget";
/// The forgetting.
const FORGOT: &str = "backups.backup.forgot";

/// How long a look at the home directory stays good enough.
const FRESH: Duration = Duration::from_secs(60);

/// The page.
pub(super) struct Backup {
    source: Arc<dyn Freezer>,
    last: Task<Last>,
    plan: Task<Result<BackupPlan, String>>,
    groups: PlanList,
    /// A folder named on this page, in place of the one from last time.
    to: Option<String>,
    /// Whether the next backup leaves its passphrase with the keyring.
    keep: bool,
    list: Rect,
}

impl Backup {
    /// The page over `source`. Nothing is looked at until it is shown.
    pub(super) fn new(source: Arc<dyn Freezer>) -> Self {
        Self {
            source,
            last: Task::default(),
            plan: Task::default(),
            groups: PlanList::default(),
            to: None,
            keep: false,
            list: Rect::ZERO,
        }
    }

    /// The choices made on this page, as `stockpot freeze` takes them.
    fn asked(&self) -> Freeze {
        Freeze {
            groups: self.groups.chosen_ids(),
            to: self.to.as_ref().map(PathBuf::from),
            ..Freeze::default()
        }
    }

    /// Reads the record and makes the plan again, off the screen's thread.
    fn look(&mut self) {
        let source = Arc::clone(&self.source);
        self.last.start(move || source.last());
        let source = Arc::clone(&self.source);
        let args = self.asked();
        self.plan.start(move || source.plan(&args));
    }

    /// The plan, when there is one and no newer one is on its way.
    /// Otherwise what to say in its place.
    fn settled(&self) -> Result<&BackupPlan, (String, Tone)> {
        match self.plan.get() {
            Some(Ok(plan)) if !self.plan.running() => Ok(plan),
            Some(Err(why)) if !self.plan.running() => Err((why.clone(), Tone::Bad)),
            _ => Err(("The plan is still being made".to_owned(), Tone::Plain)),
        }
    }

    /// The files and bytes of the groups that are chosen now, and whether
    /// that is the plan's own count or a sum of its groups.
    fn going(&self, plan: &BackupPlan) -> (u64, u64, bool) {
        let chosen = self.groups.chosen_ids();
        let planned = plan.groups.iter().filter(|group| group.chosen).map(|group| &group.name);
        if planned.eq(chosen.iter()) {
            return (plan.files, plan.bytes, true);
        }
        let mine = plan.groups.iter().filter(|group| chosen.contains(&group.name));
        let (files, bytes) = mine.fold((0_u64, 0_u64), |(files, bytes), group| {
            (files.saturating_add(group.files), bytes.saturating_add(group.bytes))
        });
        (files, bytes, false)
    }

    /// What goes in, in a few words: "about 1204 file(s), 3.0 GB".
    fn amount(&self, plan: &BackupPlan) -> String {
        let (files, bytes, exact) = self.going(plan);
        let about = if exact { "" } else { "about " };
        format!("{about}{files} file(s), {}", freezer::size(bytes))
    }

    /// The command line of the backup as it is chosen now.
    fn args(&self) -> Vec<String> {
        let mut args = vec![
            "freeze".to_owned(),
            "--apply".to_owned(),
            format!("--groups={}", self.groups.chosen_ids().join(",")),
        ];
        args.extend(self.to.iter().map(|to| format!("--to={to}")));
        if self.keep {
            args.push("--keep-passphrase".to_owned());
        }
        args
    }

    /// `a`: the question that lists the backup once more, or why there is none.
    fn apply(&self) -> Act {
        let plan = match self.settled() {
            Ok(plan) => plan,
            Err((why, tone)) => return Act::Say(why, tone),
        };
        if let Some(stop) = stops(plan).into_iter().next() {
            return Act::Say(stop, Tone::Warn);
        }
        let chosen = self.groups.chosen();
        if chosen.is_empty() {
            return Act::Say("Choose at least one group with space".to_owned(), Tone::Warn);
        }
        let mut names: Vec<String> = chosen.iter().map(|step| step.name.clone()).collect();
        names.extend(plan.include.iter().map(|path| plain(path)));
        // What a group only makes when the backup starts is in no count.
        let also = plan
            .groups
            .iter()
            .filter(|group| chosen.iter().any(|step| step.id == group.name))
            .filter_map(|group| group.also.as_deref())
            .fold(String::new(), |mut all, also| {
                // Writing into a `String` cannot fail.
                let _ = write!(all, " And {}.", plain(also));
                all
            });
        // "new: the first backup makes it" has a colon of its own.
        let place = plain(&plan.place.words()).replacen(": ", ", ", 1);
        let mut lines = vec![
            format!("Going in: {}. {}.{also}", names.join(", "), capital(&self.amount(plan))),
            format!("Into {}: {place}.", plain(&plan.to)),
            format!("The passphrase: {}.", plain(&plan.passphrase.words)),
        ];
        if let Some(keyring) = plan.passphrase.keyring.as_ref().filter(|_| self.keep) {
            lines.push(format!("It is then kept in {}, for the next backup.", plain(keyring)));
        }
        if !plan.restic {
            lines.push(
                "restic does the encrypting and is fetched first: the official release from \
                 GitHub, checked."
                    .to_owned(),
            );
        }
        lines.push("Afterwards all of it is read back and checked.".to_owned());
        Act::Ask(Ask {
            title: "Make this backup?".to_owned(),
            lines: asked(&lines),
            risk: Risk::Changes,
            yes: "Back up".to_owned(),
            word: None,
            tag: APPLY,
        })
    }

    /// `f`: asks for another backup folder.
    fn folder(&self) -> Act {
        let now = self.to.clone().or_else(|| match self.plan.get() {
            Some(Ok(plan)) => Some(plain(&plan.to)),
            _ => None,
        });
        Act::Prompt(Prompt {
            title: "The backup folder".to_owned(),
            help: "A folder of its own, on a drive that is plugged in or in a synced folder. ~ \
                   is your home. Empty goes back to the one from last time."
                .to_owned(),
            value: now.unwrap_or_default(),
            secret: false,
            tag: TO,
        })
    }

    /// `s`: has the keyring keep the passphrase from the next backup on, or
    /// asks before it forgets one it keeps.
    fn keyring(&mut self) -> Act {
        let plan = match self.settled() {
            Ok(plan) => plan,
            Err((why, tone)) => return Act::Say(why, tone),
        };
        let Some(keyring) = &plan.passphrase.keyring else {
            let none = "There is no system keyring here (secret-tool, or security on a Mac), so \
                        the passphrase is asked for each time";
            return Act::Say(none.to_owned(), Tone::Plain);
        };
        if !plan.passphrase.kept {
            self.keep = !self.keep;
            return Act::Redraw;
        }
        Act::Ask(Ask {
            title: "Forget the kept passphrase?".to_owned(),
            lines: asked(&[
                format!("It is taken out of {}.", plain(keyring)),
                "The backup stays as it is, and the next one asks for the passphrase.".to_owned(),
            ]),
            risk: Risk::Changes,
            yes: "Forget it".to_owned(),
            word: None,
            tag: FORGET,
        })
    }

    /// The lines over the list: how the last backup stands.
    fn head(&self, width: usize, cx: &Cx<'_>) -> Vec<Line<'static>> {
        let mut title = heading("  last backup");
        let Some(last) = self.last.get() else {
            title.spans.push(faint("   looking"));
            return vec![Line::default(), title];
        };
        let tone = health(last.health);
        title.spans.push(faint("   "));
        title.spans.push(toned(format!("{} {}", draw::mark(tone), plain(&last.headline)), tone));
        if self.last.running() || self.plan.running() {
            title.spans.push(faint(format!("   {} looking again", spinner(cx.clock))));
        }
        let mut lines = vec![Line::default(), title];
        let mut numbers = vec![plain(&last.numbers())];
        if !last.groups.is_empty() {
            numbers.push(plain(&last.groups.join(", ")));
        }
        if last.added > 0 {
            numbers.push(format!("the last run added {}", freezer::size(last.added)));
        }
        numbers.retain(|part| !part.is_empty());
        if !numbers.is_empty() {
            lines.extend(folded(&numbers.join(" · "), Tone::Plain, width, 2));
        }
        let note = if last.health == Health::Bad { Tone::Bad } else { Tone::Warn };
        for text in last.notes.iter().take(2) {
            lines.extend(folded(&plain(text), note, width, 2));
        }
        lines
    }

    /// The lines under the list: where it goes, the passphrase, what stays out.
    fn foot(&self, width: usize) -> Vec<Line<'static>> {
        let Some(Ok(plan)) = self.plan.get() else { return Vec::new() };
        let mut lines = vec![Line::default()];
        for stop in stops(plan) {
            lines.extend(folded(&stop, Tone::Bad, width, 3));
        }
        let place = match &plan.place {
            Place::Ready | Place::New => Tone::Plain,
            Place::Away(_) => Tone::Warn,
            Place::Refused(_) => Tone::Bad,
        };
        let mut wher = format!("{} ({})", plain(&plan.to), plain(&plan.place.words()));
        if let Some(free) = plan.free.filter(|_| plan.place.usable()) {
            let _ = write!(wher, ", {} free", freezer::size(free));
        }
        lines.extend(told("Where", &wher, place, width, 3));

        let mut words = plain(&plan.passphrase.words);
        match &plan.passphrase.keyring {
            Some(keyring) if self.keep => {
                let _ = write!(words, ", then kept in {} (s undoes that)", plain(keyring));
            }
            Some(_) if plan.passphrase.kept => words.push_str(" (s forgets it)"),
            Some(_) => words.push_str(" (s has the keyring keep it)"),
            None => {}
        }
        lines.extend(told("Passphrase", &words, Tone::Plain, width, 2));
        if !plan.restic {
            let fetched = "fetched before the first backup: the official release, checked";
            lines.extend(told("restic", fetched, Tone::Plain, width, 2));
        }
        if !plan.include.is_empty() {
            let also = plan.include.iter().map(|path| plain(path)).collect::<Vec<_>>();
            lines.extend(told("Also", &also.join(", "), Tone::Plain, width, 2));
        }
        if !plan.skipped.is_empty() {
            let reasons: Vec<String> = plan
                .skipped
                .iter()
                .map(|skip| format!("{} folder(s) as {}", skip.paths.len(), plain(&skip.why)))
                .collect();
            lines.extend(told("Skipped", &reasons.join(", "), Tone::Plain, width, 1));
        }
        if !plan.unclaimed.is_empty() {
            let text = format!("{}: in no group, so not going in", some(&plan.unclaimed));
            lines.extend(told("Left out", &text, Tone::Plain, width, 2));
        }
        if !plan.links.is_empty() {
            let text = format!("{}: saved as links, without what they lead to", some(&plan.links));
            lines.extend(told("Links", &text, Tone::Plain, width, 1));
        }
        for note in &plan.notes {
            lines.extend(folded(&plain(note), Tone::Warn, width, 2));
        }
        lines
    }
}

/// The first few of `paths`, and how many more there are.
fn some(paths: &[String]) -> String {
    const NAMED: usize = 3;
    let mut text = paths.iter().take(NAMED).map(|path| plain(path)).collect::<Vec<_>>().join(", ");
    if paths.len() > NAMED {
        let _ = write!(text, " and {} more", paths.len().saturating_sub(NAMED));
    }
    text
}

fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| first.to_uppercase().chain(letters).collect())
}

/// How a backup's health reads at a glance.
const fn health(health: Health) -> Tone {
    match health {
        Health::Good => Tone::Good,
        Health::None | Health::Warn => Tone::Warn,
        Health::Bad => Tone::Bad,
    }
}

/// Why a backup would stop before it started, in the page's words: what to
/// press, where the command line names a flag.
fn stops(plan: &BackupPlan) -> Vec<String> {
    match &plan.place {
        Place::Away(why) => vec![format!(
            "The backup folder {} is away: {}. Plug its drive in and press p, or press f to name \
             a folder{}.",
            plain(&plan.to),
            plain(why),
            if plan.place.starts_anew() { " (the same one starts a new backup there)" } else { "" }
        )],
        Place::Refused(why) => {
            vec![format!("{}. Press f to name another folder.", capital(&plain(why)))]
        }
        Place::Ready | Place::New => Vec::new(),
    }
}

/// The groups of a plan as steps to choose from, their sizes at the right.
fn steps(plan: &BackupPlan) -> Vec<Step> {
    plan.groups
        .iter()
        .map(|group| {
            let step = Step::open(group.name.clone(), plain(&group.name), plain(&group.about))
                .with_right(plain(&group.size));
            if group.chosen { step } else { step.off() }
        })
        .collect()
}

impl View for Backup {
    fn title(&self) -> String {
        "Backup".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        let mut hints = vec![hint("space", "choose")];
        if let Some(Ok(plan)) = self.plan.get() {
            if plan.place.usable() {
                hints.push(hint("a", "back up now"));
            }
            hints.push(hint("p", "plan again"));
            hints.push(hint("f", "folder"));
            if plan.passphrase.keyring.is_some() {
                let does = if plan.passphrase.kept { "forget passphrase" } else { "keyring" };
                hints.push(hint("s", does));
            }
        } else {
            hints.push(hint("p", "plan again"));
        }
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let width = usize::from(area.width);
        let head = self.head(width, cx);
        let foot = self.foot(width);
        let shown = self.groups.steps().len().clamp(1, 3);
        let least = u16::try_from(shown).unwrap_or(3).saturating_add(2);
        let fits =
            |lines: &[Line<'_>], room: u16| u16::try_from(lines.len()).unwrap_or(0).min(room);

        let (head_area, rest) = top(area, fits(&head, area.height.saturating_sub(least)));
        f.render_widget(Paragraph::new(head), head_area);
        let (middle, foot_area) = bottom(rest, fits(&foot, rest.height.saturating_sub(least)));
        f.render_widget(Paragraph::new(foot), foot_area);

        let (title_area, list) = top(middle, if middle.height > 3 { 2 } else { 1 });
        let mut title = heading("  what goes in");
        match self.plan.get() {
            Some(Ok(plan)) => {
                let amount = self.amount(plan);
                title.spans.push(faint(format!("   {} · {amount}", self.groups.summary())));
            }
            Some(Err(_)) => {}
            None => title.spans.push(faint("   measuring")),
        }
        let mut title = vec![title];
        if title_area.height > 1 {
            title.insert(0, Line::default());
        }
        f.render_widget(Paragraph::new(title), title_area);

        self.list = list;
        match self.plan.get() {
            Some(Ok(_)) => self.groups.draw(f, list, true),
            Some(Err(why)) => {
                let mut lines = folded(&format!("No plan: {why}."), Tone::Bad, width, 3);
                lines.push(Line::from(vec![faint("  "), accent("p"), muted(" tries again")]));
                f.render_widget(Paragraph::new(lines), list);
            }
            None => waiting(f, list, "Measuring what there is to back up", cx.clock),
        }
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        if !key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('a') => return self.apply(),
                KeyCode::Char('f') => return self.folder(),
                KeyCode::Char('s') => return self.keyring(),
                KeyCode::Char('p') => {
                    self.look();
                    return Act::Redraw;
                }
                _ => {}
            }
        }
        if self.groups.key(key) { Act::Redraw } else { Act::Pass }
    }

    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        let mut news = self.last.poll();
        if self.plan.poll() {
            news = true;
            if let Some(Ok(plan)) = self.plan.get() {
                self.groups.set(steps(plan));
            }
        }
        if news { Act::Redraw } else { Act::None }
    }

    fn reply(&mut self, reply: &Reply, _cx: &Cx<'_>) -> Act {
        match reply {
            Reply::Yes(APPLY) => Act::Run(Run {
                title: "Back up".to_owned(),
                args: self.args(),
                tag: RAN,
                party: true,
                ..Run::default()
            }),
            Reply::Ran(RAN, code) => {
                // The folder a backup went to is the remembered one from now on.
                if *code == Some(0) {
                    self.to = None;
                    self.keep = false;
                }
                self.look();
                Act::Redraw
            }
            Reply::Text(TO, text) => {
                let text = text.trim();
                self.to = (!text.is_empty()).then(|| text.to_owned());
                self.look();
                Act::Redraw
            }
            Reply::Yes(FORGET) => {
                let mut args = vec![
                    "freeze".to_owned(),
                    "--forget-passphrase".to_owned(),
                    "--apply".to_owned(),
                ];
                args.extend(self.to.iter().map(|to| format!("--to={to}")));
                Act::Run(Run {
                    title: "Forget the passphrase".to_owned(),
                    args,
                    tag: FORGOT,
                    quiet: true,
                    ..Run::default()
                })
            }
            Reply::Ran(FORGOT, _) => {
                self.look();
                Act::Redraw
            }
            _ => Act::None,
        }
    }

    fn shown(&mut self, _cx: &Cx<'_>) -> Act {
        let stale = self.plan.age().is_none_or(|age| age > FRESH);
        if stale && !self.plan.running() {
            self.look();
        }
        Act::None
    }

    fn wheel(&mut self, down: bool) {
        self.groups.wheel(down);
    }

    fn click(&mut self, x: u16, y: u16, _cx: &Cx<'_>) -> Act {
        if self.list.contains((x, y).into()) && self.groups.click(y) {
            Act::Redraw
        } else {
            Act::None
        }
    }

    fn busy(&self) -> bool {
        self.last.running() || self.plan.running()
    }

    fn badge(&self, cx: &Cx<'_>) -> Option<(String, Tone)> {
        // The same question the snapshot answers, so that the mark does not
        // change its meaning once the page has read the record itself.
        let recent = match self.last.get() {
            Some(last) => last.recent,
            None if cx.looked => cx.snapshot.laptop.backup.recent,
            None => return None,
        };
        (!recent).then(|| ("!".to_owned(), Tone::Warn))
    }

    fn commands(&self) -> Vec<(String, String)> {
        vec![
            ("Back up now".to_owned(), "make the backup the Backup page shows".to_owned()),
            ("Plan the backup again".to_owned(), "measure again what would go in".to_owned()),
        ]
    }

    fn command(&mut self, index: usize, _cx: &Cx<'_>) -> Act {
        if index == 0 {
            return self.apply();
        }
        self.look();
        Act::Redraw
    }
}

#[cfg(test)]
mod tests {
    use freezer::Passphrase;

    use super::{
        super::{
            lines::{drawn, settle, unfolded},
            source::fake::{self, Fake},
        },
        *,
    };
    use crate::{snapshot::Snapshot, ui::tabs};

    fn last() -> Last {
        Last {
            health: Health::Good,
            recent: true,
            headline: "checked 2 days ago".into(),
            to: Some("~/safe".into()),
            groups: vec!["documents".into(), "keys".into()],
            files: 1204,
            bytes: 3_000_009_000,
            added: 12_000_000,
            checked: true,
            ..Last::default()
        }
    }

    fn page(fake: Fake) -> (Backup, Arc<Fake>) {
        let fake = Arc::new(fake);
        (Backup::new(Arc::<Fake>::clone(&fake)), fake)
    }

    fn ready(fake: Fake, cx: &Cx<'_>) -> (Backup, Arc<Fake>) {
        let (mut page, fake) = page(fake);
        page.shown(cx);
        settle(&mut page, cx);
        (page, fake)
    }

    fn press(page: &mut Backup, cx: &Cx<'_>, code: KeyCode) -> Act {
        page.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    #[test]
    fn it_asks_first_and_a_yes_runs_the_command_with_what_was_chosen() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let fake = Fake { last: last(), plan: Some(fake::plan()), ..Fake::default() };
        let (mut page, fake) = ready(fake, &cx);
        // Nothing was asked of the folder, and the plan was made once.
        assert_eq!(fake.asked(), ["plan groups= to="]);

        // Documents off, media on.
        press(&mut page, &cx, KeyCode::Char(' '));
        press(&mut page, &cx, KeyCode::Down);
        press(&mut page, &cx, KeyCode::Char(' '));
        let Act::Ask(ask) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("it asks") };
        assert_eq!((ask.risk, ask.tag, ask.word.as_deref()), (Risk::Changes, APPLY, None));
        let all = unfolded(&ask.lines);
        assert!(
            all.contains(
                "Going in: keys, media. About 304 file(s), 80.0 GB. And the list of what is on \
                 the key ring."
            ),
            "{all}"
        );
        assert!(all.contains("Into ~/safe: a backup is there, and this adds to it."), "{all}");
        assert!(all.contains("The passphrase: asked for when the backup starts."), "{all}");
        assert!(all.contains("read back and checked"), "{all}");

        // A no runs nothing.
        assert!(matches!(page.reply(&Reply::No(APPLY), &cx), Act::None));
        let Act::Run(run) = page.reply(&Reply::Yes(APPLY), &cx) else { panic!("yes runs it") };
        assert_eq!(run.args, ["freeze", "--apply", "--groups=keys,media"]);
        assert_eq!((run.tag, run.program, run.quiet), (RAN, None, false));

        // Afterwards the record and the plan are read again.
        page.reply(&Reply::Ran(RAN, Some(0)), &cx);
        settle(&mut page, &cx);
        assert_eq!(fake.asked().last().map(String::as_str), Some("plan groups=keys,media to="));
    }

    #[test]
    fn an_untouched_plan_is_counted_as_the_plan_counted_it() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let fake = Fake { last: last(), plan: Some(fake::plan()), ..Fake::default() };
        let (mut page, _) = ready(fake, &cx);
        let text = drawn(&mut page, &cx, 110, 30);
        assert!(text.contains("LAST BACKUP   ✓ checked 2 days ago"), "{text}");
        assert!(text.contains("1204 file(s), 3.0 GB, in ~/safe · documents, keys"), "{text}");
        assert!(text.contains("2 of 3 chosen · 1204 file(s), 3.0 GB"), "{text}");
        assert!(text.contains("◉ documents"), "{text}");
        assert!(text.contains("○ media"), "{text}");
        assert!(text.contains("80.0 GB"), "{text}");
        assert!(text.contains("Where        ~/safe (a backup is there"), "{text}");
        assert!(text.contains("Skipped      2 folder(s) as a cache"), "{text}");
        assert!(text.contains("Left out     ~/odds: in no group"), "{text}");
        assert_eq!(page.badge(&cx), None);
    }

    /// The mark on the tab is for no recent backup, the same before the page
    /// has read the record and after: something worth knowing about a recent
    /// one is on the page, not on the tab.
    #[test]
    fn the_mark_on_the_tab_is_for_no_recent_backup_and_nothing_else() {
        let mut snapshot = Snapshot::default();
        snapshot.laptop.backup.recent = true;
        let cx = tabs::test_cx(&snapshot);
        // Recent and whole, but on this laptop's own disk: the default folder.
        let own_disk = Last { health: Health::Warn, recent: true, ..last() };
        let (unread, _) = page(Fake { last: own_disk.clone(), ..Fake::default() });
        assert_eq!(unread.badge(&cx), None);
        let (read, _) = ready(Fake { last: own_disk, ..Fake::default() }, &cx);
        assert_eq!(read.badge(&cx), None);

        for last in [
            Last { health: Health::Warn, recent: false, ..last() },
            Last { health: Health::Good, recent: false, ..last() },
            Last::default(),
        ] {
            let (page, _) = ready(Fake { last, ..Fake::default() }, &cx);
            assert_eq!(page.badge(&cx), Some(("!".to_owned(), Tone::Warn)));
        }
    }

    #[test]
    fn a_first_backup_is_asked_about_in_one_sentence() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let plan = BackupPlan { place: Place::New, ..fake::plan() };
        let (mut page, _) = ready(Fake { plan: Some(plan), ..Fake::default() }, &cx);
        let Act::Ask(ask) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("it asks") };
        let all = unfolded(&ask.lines);
        assert!(all.contains("Into ~/safe: new, the first backup makes it."), "{all}");
    }

    #[test]
    fn a_folder_that_is_away_is_said_plainly_and_nothing_is_offered() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let away = "its drive is not plugged in (nothing is mounted under /media for it)";
        let plan = BackupPlan {
            to: "/media/cook/usb/safe".into(),
            place: Place::Away(away.into()),
            ..fake::plan()
        };
        let (mut page, _) = ready(Fake { plan: Some(plan), ..Fake::default() }, &cx);
        let text = drawn(&mut page, &cx, 100, 30);
        assert!(text.contains("The backup folder /media/cook/usb/safe is away"), "{text}");
        assert!(text.contains("Plug its drive in and press p"), "{text}");
        assert!(!text.contains("the same one"), "{text}");
        let Act::Say(why, Tone::Warn) = press(&mut page, &cx, KeyCode::Char('a')) else {
            panic!("it says why and asks nothing")
        };
        assert!(why.contains("is away: its drive is not plugged in"), "{why}");
        assert!(!page.hints(&cx).iter().any(|hint| hint.keys == "a"));
        // No backup yet is a mark on the tab.
        assert_eq!(page.badge(&cx), Some(("!".to_owned(), Tone::Warn)));
    }

    #[test]
    fn a_folder_named_here_and_a_kept_passphrase_reach_the_command() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (mut page, fake) = ready(Fake { plan: Some(fake::plan()), ..Fake::default() }, &cx);
        let Act::Prompt(prompt) = press(&mut page, &cx, KeyCode::Char('f')) else { panic!() };
        assert_eq!((prompt.value.as_str(), prompt.secret, prompt.tag), ("~/safe", false, TO));
        page.reply(&Reply::Text(TO, " ~/usb drive/safe ".into()), &cx);
        // While the new plan is on its way, the old one is not acted on.
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('a')), Act::Say(..)));
        settle(&mut page, &cx);
        assert_eq!(
            fake.asked().last().map(String::as_str),
            Some("plan groups=documents,keys to=~/usb drive/safe")
        );

        assert!(matches!(press(&mut page, &cx, KeyCode::Char('s')), Act::Redraw));
        let Act::Ask(ask) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("it asks") };
        assert!(unfolded(&ask.lines).contains("It is then kept in the test keyring"));
        let Act::Run(run) = page.reply(&Reply::Yes(APPLY), &cx) else { panic!("yes runs it") };
        assert_eq!(
            run.args,
            [
                "freeze",
                "--apply",
                "--groups=documents,keys",
                "--to=~/usb drive/safe",
                "--keep-passphrase"
            ]
        );
        // A backup that failed keeps the choices for the next try.
        page.reply(&Reply::Ran(RAN, Some(1)), &cx);
        assert!(page.keep && page.to.is_some());
        page.reply(&Reply::Ran(RAN, Some(0)), &cx);
        assert!(!page.keep && page.to.is_none());
    }

    #[test]
    fn a_kept_passphrase_is_forgotten_only_after_a_yes() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let kept = Passphrase {
            keyring: Some("the test keyring".into()),
            kept: true,
            words: "kept in the test keyring, so nothing is asked".into(),
        };
        let plan = BackupPlan { passphrase: kept, ..fake::plan() };
        let (mut page, _) = ready(Fake { plan: Some(plan), ..Fake::default() }, &cx);
        let Act::Ask(ask) = press(&mut page, &cx, KeyCode::Char('s')) else { panic!("it asks") };
        assert_eq!((ask.tag, ask.risk), (FORGET, Risk::Changes));
        let Act::Run(run) = page.reply(&Reply::Yes(FORGET), &cx) else { panic!("yes runs it") };
        assert_eq!(run.args, ["freeze", "--forget-passphrase", "--apply"]);
        assert!(run.quiet);

        // Without a keyring there is nothing to keep it in.
        let none = Passphrase {
            words: "asked for when the backup starts".into(),
            ..Passphrase::default()
        };
        let plan = BackupPlan { passphrase: none, ..fake::plan() };
        let (mut page, _) = ready(Fake { plan: Some(plan), ..Fake::default() }, &cx);
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('s')), Act::Say(..)));
        assert!(!page.keep);
    }

    #[test]
    fn nothing_chosen_and_no_plan_run_nothing() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (mut page, _) = ready(Fake { plan: Some(fake::plan()), ..Fake::default() }, &cx);
        press(&mut page, &cx, KeyCode::Char('*'));
        press(&mut page, &cx, KeyCode::Char('*'));
        assert_eq!(page.groups.chosen(), Vec::<&Step>::new());
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('a')), Act::Say(_, Tone::Warn)));

        let (mut page, _) = ready(Fake::default(), &cx);
        let text = drawn(&mut page, &cx, 80, 24);
        assert!(text.contains("No plan: the home directory cannot be read."), "{text}");
        assert!(matches!(press(&mut page, &cx, KeyCode::Char('a')), Act::Say(_, Tone::Bad)));
    }

    #[test]
    fn text_from_outside_cannot_move_the_cursor() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let mut plan = fake::plan();
        plan.to = "~/sa\x1b[2Jfe".into();
        plan.unclaimed = vec!["~/od\x07ds\x1b[31m".into()];
        let last = Last { headline: "checked\x1b[5m now".into(), ..last() };
        let (mut page, _) = ready(Fake { last, plan: Some(plan), ..Fake::default() }, &cx);
        let text = drawn(&mut page, &cx, 110, 30);
        assert!(!text.contains('\x1b') && !text.contains('\x07'), "{text:?}");
        let Act::Ask(ask) = press(&mut page, &cx, KeyCode::Char('a')) else { panic!("it asks") };
        assert!(!ask.lines.join("").contains('\x1b'));
    }

    #[test]
    fn it_draws_at_any_size_before_and_after_the_plan() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        for (width, height) in [(1, 1), (34, 4), (50, 10), (70, 13), (100, 25), (220, 66)] {
            let fake = Fake { last: last(), plan: Some(fake::plan()), ..Fake::default() };
            let (mut page, _) = page(fake);
            let before = drawn(&mut page, &cx, width, height);
            assert!(!before.contains("documents"));
            page.shown(&cx);
            settle(&mut page, &cx);
            let after = drawn(&mut page, &cx, width, height);
            if height >= 10 && width >= 50 {
                assert!(after.contains("documents"), "{width}x{height}\n{after}");
            }
        }
    }
}
