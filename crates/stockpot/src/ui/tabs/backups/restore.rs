//! The Restore page: the backups in the backup folder, the newest first.
//! Enter on one opens the page that shows what is in it.
//!
//! restic cannot list an encrypted folder without its passphrase. It comes
//! from the keyring when the person had it kept there, and from a masked
//! prompt otherwise. It is used to look, held in memory for as long as the
//! folder stays open on this page, and never drawn, stored or handed to a
//! command.

use std::{path::Path, sync::Arc};

use freezer::Kept;
use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent},
    layout::Rect,
    text::Line,
    widgets::Paragraph,
};

use super::{
    inside::Inside,
    lines::folded,
    source::{Door, Freezer, Shelf},
};
use crate::ui::{
    kit::{
        draw::{Row, bottom, empty, faint, heading, muted, spinner, toned, top, waiting},
        rows::Rows,
        task::Task,
        text::plain,
    },
    view::{Act, Cx, Hint, Prompt, Reply, Tone, View, hint},
};

/// The prompt for the passphrase.
const PASSPHRASE: &str = "backups.restore.passphrase";
/// The prompt for another backup folder.
const FROM: &str = "backups.restore.from";
/// A backup made from the Backup page: there may be one more to list.
const BACKED_UP: &str = "backups.backup.ran";

/// What was found where the backups should be.
enum Found {
    /// No folder, a drive that is away, or no restic to read with.
    Nothing(String),
    /// A folder that wants its passphrase, or another one.
    Locked(String),
    /// The folder, open, and what is in it.
    Open {
        shelf: Arc<dyn Shelf>,
        backups: Vec<Kept>,
        /// Whether the passphrase was typed here. A restore then asks again.
        typed: bool,
    },
}

/// Opens the folder and lists it. Slow, so never on the screen's thread.
fn find(
    source: &dyn Freezer,
    from: Option<&str>,
    passphrase: Option<&str>,
) -> Result<Found, String> {
    Ok(match source.open(from.map(Path::new), passphrase)? {
        Door::Nothing(why) => Found::Nothing(why),
        Door::Locked(why) => Found::Locked(why),
        Door::Open(shelf) => {
            let backups = shelf.backups()?;
            Found::Open { shelf, backups, typed: passphrase.is_some() }
        }
    })
}

/// The page.
pub(super) struct Restore {
    source: Arc<dyn Freezer>,
    found: Task<Result<Found, String>>,
    rows: Rows,
    /// A folder named on this page, in place of the one the last backup went to.
    from: Option<String>,
    list: Rect,
}

impl Restore {
    /// The page over `source`. Nothing is opened until it is shown.
    pub(super) fn new(source: Arc<dyn Freezer>) -> Self {
        Self { source, found: Task::default(), rows: Rows::default(), from: None, list: Rect::ZERO }
    }

    /// Tries the folder, with this passphrase or with the keyring's.
    fn open(&mut self, passphrase: Option<String>) {
        let source = Arc::clone(&self.source);
        let from = self.from.clone();
        self.found.start(move || find(source.as_ref(), from.as_deref(), passphrase.as_deref()));
    }

    /// Lists an open folder again, or tries a closed one once more.
    fn again(&mut self) {
        let Some(Ok(Found::Open { shelf, typed, .. })) = self.found.get() else {
            return self.open(None);
        };
        let (opened, typed) = (Arc::clone(shelf), *typed);
        self.found.start(move || {
            let backups = opened.backups()?;
            Ok(Found::Open { shelf: opened, backups, typed })
        });
    }

    /// Asks for the passphrase, masked.
    fn unlock(why: &str) -> Act {
        Act::Prompt(Prompt {
            title: "The passphrase of the backup".to_owned(),
            help: format!(
                "{} It opens the backup to look inside. It is not shown, not stored, and not \
                 handed to any command.",
                plain(why)
            ),
            value: String::new(),
            secret: true,
            tag: PASSPHRASE,
        })
    }

    /// Asks for another backup folder.
    fn folder(&self) -> Act {
        let now = self.from.clone().or_else(|| match self.found.get() {
            Some(Ok(Found::Open { shelf, .. })) => Some(plain(&shelf.folder())),
            _ => None,
        });
        Act::Prompt(Prompt {
            title: "The backup folder to restore from".to_owned(),
            help: "The folder a backup was made into: it has repo and HOW-TO-RESTORE.txt in it. \
                   ~ is your home. Empty goes back to the one the last backup went to."
                .to_owned(),
            value: now.unwrap_or_default(),
            secret: false,
            tag: FROM,
        })
    }

    /// Enter: into a backup, or on to the passphrase.
    fn enter(&self) -> Act {
        match self.found.get() {
            Some(Ok(Found::Open { shelf, backups, typed })) => {
                backups.get(self.rows.at).map_or(Act::None, |kept| {
                    Act::Push(Box::new(Inside::new(Arc::clone(shelf), kept.clone(), *typed)))
                })
            }
            Some(Ok(Found::Locked(why))) if !self.found.running() => Self::unlock(why),
            _ => Act::None,
        }
    }
}

impl View for Restore {
    fn title(&self) -> String {
        "Restore".to_owned()
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<Hint> {
        let mut hints = Vec::new();
        match self.found.get() {
            Some(Ok(Found::Open { backups, .. })) if !backups.is_empty() => {
                hints.push(hint("↑↓", "move"));
                hints.push(hint("enter", "look inside"));
            }
            Some(Ok(Found::Locked(_))) => hints.push(hint("enter", "passphrase")),
            _ => {}
        }
        hints.push(hint("f", "folder"));
        hints.push(hint("r", "look again"));
        hints
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        self.list = Rect::ZERO;
        let folder = "f names a backup folder to restore from.";
        let (opened, backups) = match self.found.get() {
            None => return waiting(f, area, "Opening the backup folder", cx.clock),
            Some(Err(why)) => {
                let why = format!("{}. r tries again, {folder}", plain(why));
                return empty(f, area, "The backup folder cannot be read", &why);
            }
            Some(Ok(Found::Nothing(why))) => {
                return empty(
                    f,
                    area,
                    "Nothing to restore from",
                    &format!("{} {folder}", plain(why)),
                );
            }
            Some(Ok(Found::Locked(why))) => {
                let why = format!(
                    "{} Enter asks for it, and it is typed out of sight. It is only used to \
                     look inside.",
                    plain(why)
                );
                return empty(f, area, "The backup is locked", &why);
            }
            Some(Ok(Found::Open { shelf, backups, .. })) => (shelf, backups),
        };
        if backups.is_empty() {
            let why =
                format!("{} is a backup folder with no backup in it. {folder}", opened.folder());
            return empty(f, area, "No backups yet", &plain(&why));
        }

        self.rows.fit(backups.len());
        let width = usize::from(area.width);
        let (name, rest) = top(area, 2.min(area.height.saturating_sub(1)));
        // A path keeps its letters as they are, so it is no part of the heading.
        let mut title = heading("  backups in ");
        title.spans.push(muted(plain(&opened.folder())));
        title.spans.push(faint(format!("   newest first   {}", self.rows.place())));
        if self.found.running() {
            title.spans.push(faint(format!("   {} looking again", spinner(cx.clock))));
        }
        let mut lines = vec![title];
        if name.height > 1 {
            lines.insert(0, Line::default());
        }
        f.render_widget(Paragraph::new(lines), name);

        let (list, foot) = bottom(rest, 2.min(rest.height.saturating_sub(3)));
        self.list = list;
        let longest = backups.iter().map(|kept| kept.when.chars().count()).max().unwrap_or(0);
        let lines: Vec<Line<'static>> = self
            .rows
            .window(usize::from(list.height))
            .filter_map(|at| backups.get(at).map(|kept| (at, kept)))
            .map(|(at, kept)| {
                let mut groups = plain(&kept.groups.join(", "));
                if kept.ahead {
                    groups.push_str("  (dated in the future: a clock was wrong)");
                }
                let tone = if kept.ahead { Tone::Warn } else { Tone::Plain };
                Row {
                    mark: toned(if kept.ahead { "!" } else { "·" }, tone),
                    name: &plain(&kept.when),
                    detail: &groups,
                    right: faint(plain(&kept.short)),
                    picked: at == self.rows.at,
                    name_width: longest,
                }
                .line(width)
            })
            .collect();
        f.render_widget(Paragraph::new(lines), list);

        let help = "Enter shows what is in a backup. Nothing is restored before you say where \
                    it goes and say yes.";
        let mut lines = vec![Line::default()];
        lines.extend(folded(help, Tone::Plain, width, 1));
        f.render_widget(Paragraph::new(lines), foot);
    }

    fn key(&mut self, key: KeyEvent, _cx: &Cx<'_>) -> Act {
        let listed = matches!(self.found.get(), Some(Ok(Found::Open { .. })));
        if listed && self.rows.key(key) {
            return Act::Redraw;
        }
        match key.code {
            KeyCode::Enter | KeyCode::Char(' ') => self.enter(),
            KeyCode::Char('f') => self.folder(),
            KeyCode::Char('r') => {
                self.again();
                Act::Redraw
            }
            _ => Act::Pass,
        }
    }

    fn tick(&mut self, _cx: &Cx<'_>) -> Act {
        if !self.found.poll() {
            return Act::None;
        }
        // The list is as long as what was found, before it is drawn too.
        if let Some(Ok(Found::Open { backups, .. })) = self.found.get() {
            self.rows.fit(backups.len());
        }
        Act::Redraw
    }

    fn reply(&mut self, reply: &Reply, _cx: &Cx<'_>) -> Act {
        match reply {
            Reply::Text(PASSPHRASE, text) if !text.is_empty() => {
                self.open(Some(text.clone()));
                Act::Redraw
            }
            Reply::Text(FROM, text) => {
                let text = text.trim();
                self.from = (!text.is_empty()).then(|| text.to_owned());
                self.open(None);
                Act::Redraw
            }
            // One more backup to list, or a first one to find.
            Reply::Ran(BACKED_UP, Some(0)) if !self.found.idle() => {
                self.again();
                Act::Redraw
            }
            _ => Act::None,
        }
    }

    fn shown(&mut self, _cx: &Cx<'_>) -> Act {
        // An open folder stays open: opening it again would ask again.
        if self.found.idle() {
            self.open(None);
        }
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
        if self.rows.at == before { self.enter() } else { Act::Redraw }
    }

    fn busy(&self) -> bool {
        self.found.running()
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::KeyModifiers;

    use super::{
        super::{
            lines::{drawn, settle},
            source::fake::{self, Fake, Lock},
        },
        *,
    };
    use crate::{snapshot::Snapshot, ui::tabs};

    fn page(lock: Lock, cx: &Cx<'_>) -> (Restore, Arc<Fake>) {
        let fake = Arc::new(Fake { lock, ..Fake::default() });
        let mut page = Restore::new(Arc::<Fake>::clone(&fake));
        page.shown(cx);
        settle(&mut page, cx);
        (page, fake)
    }

    fn press(page: &mut Restore, cx: &Cx<'_>, code: KeyCode) -> Act {
        page.key(KeyEvent::new(code, KeyModifiers::NONE), cx)
    }

    #[test]
    fn a_locked_folder_asks_for_its_passphrase_out_of_sight() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (mut page, fake) = page(Lock::Locked, &cx);
        let text = drawn(&mut page, &cx, 90, 20);
        assert!(text.contains("The backup is locked"), "{text}");
        assert!(text.contains("It needs its passphrase."), "{text}");

        let Act::Prompt(prompt) = press(&mut page, &cx, KeyCode::Enter) else { panic!("it asks") };
        assert!(prompt.secret && prompt.value.is_empty());
        assert_eq!(prompt.tag, PASSPHRASE);

        // A wrong one says so and asks again; nothing of it is drawn.
        page.reply(&Reply::Text(PASSPHRASE, "wrong horse".into()), &cx);
        settle(&mut page, &cx);
        let text = drawn(&mut page, &cx, 90, 20);
        assert!(text.contains("That passphrase does not open it."), "{text}");
        assert!(!text.contains("wrong horse"));

        page.reply(&Reply::Text(PASSPHRASE, fake::PASSPHRASE.into()), &cx);
        settle(&mut page, &cx);
        let text = drawn(&mut page, &cx, 90, 20);
        assert!(text.contains("BACKUPS IN ~/safe"), "{text}");
        assert!(text.contains("2026-12-27 10:30  documents, keys"), "{text}");
        assert!(text.contains("ab12cd34"), "{text}");
        assert!(!text.contains(fake::PASSPHRASE));
        assert_eq!(
            fake.asked(),
            ["open from= typed=false", "open from= typed=true", "open from= typed=true"]
        );
    }

    #[test]
    fn enter_on_a_backup_opens_it_and_an_open_folder_is_not_opened_twice() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (mut page, fake) = page(Lock::Kept, &cx);
        press(&mut page, &cx, KeyCode::Down);
        let Act::Push(inside) = press(&mut page, &cx, KeyCode::Enter) else { panic!("it opens") };
        assert_eq!(inside.title(), "2026-12-20 09:00");
        // Coming back, looking again and a backup that ran list it; none opens it anew.
        page.shown(&cx);
        press(&mut page, &cx, KeyCode::Char('r'));
        settle(&mut page, &cx);
        page.reply(&Reply::Ran(BACKED_UP, Some(0)), &cx);
        settle(&mut page, &cx);
        assert_eq!(fake.asked(), ["open from= typed=false"]);
    }

    #[test]
    fn a_folder_named_here_is_the_one_that_is_opened() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        let (mut page, fake) = page(Lock::Nothing, &cx);
        let text = drawn(&mut page, &cx, 90, 20);
        assert!(text.contains("Nothing to restore from"), "{text}");
        assert!(text.contains("f names a backup folder"), "{text}");
        assert!(matches!(press(&mut page, &cx, KeyCode::Enter), Act::None));

        let Act::Prompt(prompt) = press(&mut page, &cx, KeyCode::Char('f')) else { panic!() };
        assert_eq!((prompt.tag, prompt.secret), (FROM, false));
        page.reply(&Reply::Text(FROM, " /mnt/usb/safe ".into()), &cx);
        settle(&mut page, &cx);
        assert_eq!(
            fake.asked().last().map(String::as_str),
            Some("open from=/mnt/usb/safe typed=false")
        );
    }

    #[test]
    fn it_draws_at_any_size_in_every_state() {
        let snapshot = Snapshot::default();
        let cx = tabs::test_cx(&snapshot);
        for lock in [Lock::Nothing, Lock::Locked, Lock::Kept] {
            for (width, height) in [(1, 1), (34, 4), (60, 12), (120, 40)] {
                let fake = Arc::new(Fake { lock, ..Fake::default() });
                let mut page = Restore::new(fake);
                let _ = drawn(&mut page, &cx, width, height);
                page.shown(&cx);
                settle(&mut page, &cx);
                let _ = drawn(&mut page, &cx, width, height);
                let _ = page.hints(&cx);
            }
        }
    }
}
