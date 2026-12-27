//! Every command `stockpot` has, with its options, for the command list
//! (`:`) and the page that fills one in. The commands themselves stay where
//! they are: this only knows how to spell them, and `tests/ui.rs` holds it
//! against each command's own `--help`.

/// What an option takes.
#[derive(Debug, Clone, Copy)]
pub enum Kind {
    /// On or off.
    Switch(&'static str),
    /// One of these. The first is the default and is not passed.
    Choice(&'static str, &'static [&'static str]),
    /// `--flag=text`.
    Text(&'static str),
    /// Text without a flag, split at spaces.
    Words,
    /// Text without a flag, kept whole.
    Message,
    /// Any of a list: `--flag=a,b`, or words when there is no flag.
    Many(Option<&'static str>, fn() -> Vec<String>),
}

/// One option of a command.
#[derive(Debug)]
pub struct Field {
    /// What it is called on the page.
    pub label: &'static str,
    /// A line about it.
    pub help: &'static str,
    /// What it takes.
    pub kind: Kind,
    /// Whether the command cannot run without it.
    pub required: bool,
}

/// A question before a command that changes something.
#[derive(Debug)]
pub struct Confirm {
    /// The question.
    pub question: &'static str,
    /// The switches that make the command harmless, and the question needless.
    pub unless: &'static [&'static str],
}

/// One command.
#[derive(Debug)]
pub struct Entry {
    /// The id of the tab it belongs to.
    pub tab: &'static str,
    /// What a person calls it.
    pub name: &'static str,
    /// A line about it.
    pub about: &'static str,
    /// Its words on the command line, after `stockpot`.
    pub words: &'static [&'static str],
    /// Its options.
    pub fields: &'static [Field],
    /// The question asked before it runs, when it changes something.
    pub confirm: Option<Confirm>,
}

const SOFTWARE: &str = "software";
const HARDWARE: &str = "hardware";
const BACKUPS: &str = "backups";
const STATION: &str = "station";
const CLAUDE: &str = "claude";
const REPOS: &str = "repos";
const TIME: &str = "time";
const DROPS: &str = "drops";

const fn field(label: &'static str, kind: Kind, help: &'static str) -> Field {
    Field { label, help, kind, required: false }
}

const fn needed(label: &'static str, kind: Kind, help: &'static str) -> Field {
    Field { label, help, kind, required: true }
}

/// A command that only looks, or asks for itself before it changes anything.
const fn show(
    tab: &'static str,
    name: &'static str,
    words: &'static [&'static str],
    about: &'static str,
    fields: &'static [Field],
) -> Entry {
    Entry { tab, name, about, words, fields, confirm: None }
}

/// A command that is asked about before it runs.
const fn asking(entry: Entry, question: &'static str, unless: &'static [&'static str]) -> Entry {
    Entry { confirm: Some(Confirm { question, unless }), ..entry }
}

const TARGET: Field = field(
    "target",
    Kind::Words,
    "a PR number, a PR, run or job URL, or owner/repo 42; empty for this branch's PR",
);
const REFRESH: Field = field("refresh", Kind::Switch("--refresh"), "ignore what is cached");
const JSON: Field = field("json", Kind::Switch("--json"), "machine-readable output");
const ALERTS: Kind = Kind::Choice("--state", &["open", "all", "dismissed", "fixed", "resolved"]);

fn modules() -> Vec<String> {
    devup::modules().unwrap_or_default()
}

fn cleanable() -> Vec<String> {
    devup::CLEANABLE.iter().map(ToString::to_string).collect()
}

/// What the form of "Free disk space" offers: only what comes back by itself.
/// A form's question takes a plain yes, and what is gone for good takes a
/// typed word, which the Disk space page asks for.
fn renewable() -> Vec<String> {
    cleanable().into_iter().filter(|name| devup::comes_back(name)).collect()
}

fn groups() -> Vec<String> {
    freezer::group_names()
}

pub const ENTRIES: &[Entry] = &[
    show(
        SOFTWARE,
        "Update plan",
        &["restock", "--plan"],
        "What an update would do, module by module. It changes nothing.",
        &[
            field(
                "modules",
                Kind::Many(None, modules),
                "only these, due or not; none picked means all that are due",
            ),
            JSON,
        ],
    ),
    asking(
        show(
            SOFTWARE,
            "Update",
            &["restock", "--apply"],
            "Run the plan: update the toolchain, module by module. Some modules ask for your \
             password.",
            &[
                field(
                    "modules",
                    Kind::Many(None, modules),
                    "only these, due or not; none picked means all that are due",
                ),
                field(
                    "no self-update",
                    Kind::Switch("--no-self-update"),
                    "leave the manifest's checkout as it is",
                ),
            ],
        ),
        "Update the toolchain on this laptop?",
        &[],
    ),
    show(
        SOFTWARE,
        "Disk space",
        &["restock", "--clean", "--plan"],
        "What takes up space and can be downloaded or built again. It removes nothing.",
        &[field("items", Kind::Many(None, cleanable), "only these; none picked means all"), JSON],
    ),
    asking(
        show(
            SOFTWARE,
            "Free disk space",
            &["restock", "--clean", "--apply"],
            "Remove what takes up space and comes back by itself. The items picked go without \
             another question; with none picked it asks about each one. Old logs do not come \
             back, so they cannot be picked here: the Disk space page removes them, after a \
             typed word.",
            &[field("items", Kind::Many(None, renewable), "exactly these; none picked: it asks")],
        ),
        "Free disk space? What you picked is removed. With nothing picked, each item is asked \
         about before it goes.",
        &[],
    ),
    show(
        BACKUPS,
        "Backup plan",
        &["freeze", "--plan"],
        "What a backup would hold, where it would go and what it would skip. Writes nothing.",
        &[
            field(
                "groups",
                Kind::Many(Some("--groups"), groups),
                "none picked: those from last time",
            ),
            field("include", Kind::Text("--include"), "one more file or folder in your home"),
            field("to", Kind::Text("--to"), "the backup folder; empty for the last one used"),
            JSON,
        ],
    ),
    asking(
        show(
            BACKUPS,
            "Back up",
            &["freeze", "--apply"],
            "Make the backup the plan shows and read all of it back. It asks for the passphrase \
             unless the keyring keeps it.",
            &[
                field(
                    "groups",
                    Kind::Many(Some("--groups"), groups),
                    "none picked: those from last time",
                ),
                field("include", Kind::Text("--include"), "one more file or folder in your home"),
                field("to", Kind::Text("--to"), "the backup folder; empty for the last one used"),
                field(
                    "keep passphrase",
                    Kind::Switch("--keep-passphrase"),
                    "leave the passphrase with the system keyring from this backup on",
                ),
                field(
                    "when there",
                    Kind::Switch("--when-there"),
                    "when the backup folder is away, say so and stop without an error",
                ),
            ],
        ),
        "Make a backup now?",
        &[],
    ),
    asking(
        show(
            BACKUPS,
            "Forget the passphrase",
            &["freeze", "--forget-passphrase", "--apply"],
            "Take the backup's passphrase out of the system keyring again. The backup stays as \
             it is, and the next one asks for the passphrase.",
            &[field("to", Kind::Text("--to"), "the backup folder; empty for the last one used")],
        ),
        "Take the passphrase out of the keyring?",
        &[],
    ),
    show(
        BACKUPS,
        "Backups in the folder",
        &["thaw", "--list"],
        "The backups in the folder and what is in one. It asks for the passphrase unless the \
         keyring keeps it.",
        &[
            field("from", Kind::Text("--from"), "the backup folder; empty for the last one used"),
            field(
                "snapshot",
                Kind::Text("--snapshot"),
                "an id from the list; empty for the newest",
            ),
            JSON,
        ],
    ),
    show(
        BACKUPS,
        "Restore plan",
        &["thaw", "--plan"],
        "What a restore would bring back, where, and what is in its way. Writes nothing.",
        &[
            field("items", Kind::Words, "groups or paths, such as keys or .config/nvim"),
            field(
                "overwrite",
                Kind::Switch("--overwrite"),
                "plan to replace files that are there already",
            ),
            field("from", Kind::Text("--from"), "the backup folder; empty for the last one used"),
            field("to", Kind::Text("--to"), "where files go; empty for a new folder in your home"),
            field(
                "snapshot",
                Kind::Text("--snapshot"),
                "an id from the list; empty for the newest",
            ),
            JSON,
        ],
    ),
    asking(
        show(
            BACKUPS,
            "Restore",
            &["thaw", "--apply"],
            "Restore a backup, all of it or a part. Files that are already there are kept: the \
             Restore page is where they can be replaced, after a typed word.",
            &[
                field("items", Kind::Words, "groups or paths, such as keys or .config/nvim"),
                field(
                    "from",
                    Kind::Text("--from"),
                    "the backup folder; empty for the last one used",
                ),
                field(
                    "to",
                    Kind::Text("--to"),
                    "where files go; empty for a new folder in your home",
                ),
                field(
                    "snapshot",
                    Kind::Text("--snapshot"),
                    "an id from the list; empty for the newest",
                ),
            ],
        ),
        "Restore files from a backup?",
        &[],
    ),
    show(
        HARDWARE,
        "Firmware plan",
        &["stove", "--plan"],
        "Firmware updates that are waiting and the checks that go before them. Installs nothing.",
        &[field("devices", Kind::Words, "only these, by name or id"), JSON],
    ),
    asking(
        show(
            HARDWARE,
            "Update firmware",
            &["stove", "--apply"],
            "Install firmware updates, after the checks, a word about the last backup, and the \
             word it asks you to type.",
            &[field("devices", Kind::Words, "only these, by name or id")],
        ),
        "Install firmware updates? The laptop may restart.",
        &[],
    ),
    show(
        REPOS,
        "PR report",
        &["shuck", "all"],
        "A pull request's failing CI, its reviews, and the repository's security alerts.",
        &[
            TARGET,
            field("watch", Kind::Switch("--watch"), "wait until every check has finished"),
            field("full", Kind::Switch("--full"), "whole logs of the failed steps"),
            REFRESH,
            JSON,
        ],
    ),
    show(
        REPOS,
        "CI logs",
        &["shuck", "logs"],
        "The failing steps' logs, and only those.",
        &[
            TARGET,
            field("run", Kind::Text("--run"), "one workflow run instead, by id or URL"),
            field("full", Kind::Switch("--full"), "whole logs of the failed steps"),
            REFRESH,
            JSON,
        ],
    ),
    show(
        REPOS,
        "Reviews",
        &["shuck", "reviews"],
        "What reviewers said, and the threads still open.",
        &[TARGET, REFRESH, JSON],
    ),
    show(
        REPOS,
        "Security alerts",
        &["shuck", "security"],
        "Code scanning, secret scanning and Dependabot alerts.",
        &[
            field("repository", Kind::Words, "owner/repo; empty for this one"),
            field("state", ALERTS, "which alerts"),
            REFRESH,
            JSON,
        ],
    ),
    show(
        REPOS,
        "Action pins",
        &["shuck", "pins"],
        "Workflow actions that are not pinned, or whose pin is stale, with the line to paste.",
        &[
            field("directory", Kind::Words, "a checkout; empty for this one"),
            field("offline", Kind::Switch("--offline"), "do not look up releases"),
            REFRESH,
            JSON,
        ],
    ),
    show(
        REPOS,
        "Pin an action",
        &["shuck", "action"],
        "An action's latest tag and commit, ready to paste after uses:.",
        &[needed("action", Kind::Words, "owner/action, or owner/action@v4"), REFRESH, JSON],
    ),
    show(
        REPOS,
        "Monitor",
        &["shuck", "monitor", "status"],
        "What the background monitor follows, and where it stands.",
        &[field("no start", Kind::Switch("--no-start"), "do not start the monitor for this"), JSON],
    ),
    show(
        REPOS,
        "Monitor events",
        &["shuck", "monitor", "events"],
        "CI failures, comments and stale pins since you last looked.",
        &[
            field("all", Kind::Switch("--all"), "everything it still knows, not only what is new"),
            field("follow", Kind::Switch("--follow"), "keep printing them as they arrive"),
            JSON,
        ],
    ),
    show(
        REPOS,
        "Follow",
        &["shuck", "monitor", "watch"],
        "Have the monitor follow a checkout or a pull request.",
        &[field("target", Kind::Words, "a directory or a PR; empty for this checkout")],
    ),
    show(
        REPOS,
        "Stop following",
        &["shuck", "monitor", "unwatch"],
        "Have the monitor drop a checkout or a pull request.",
        &[field("target", Kind::Words, "a directory or a PR; empty for this checkout")],
    ),
    show(
        REPOS,
        "Check now",
        &["shuck", "monitor", "poke"],
        "Have the monitor look again at once.",
        &[field("target", Kind::Words, "a directory or a PR; empty for this checkout")],
    ),
    show(REPOS, "Monitor log", &["shuck", "monitor", "log"], "The monitor's own log.", &[]),
    asking(
        show(REPOS, "Stop monitor", &["shuck", "monitor", "stop"], "Shut the monitor down.", &[]),
        "Stop the background monitor?",
        &[],
    ),
    show(
        TIME,
        "Time",
        &["garlic", "status"],
        "Active time in Claude Code.",
        &[
            field("week", Kind::Switch("--week"), "the last seven days"),
            field("month", Kind::Switch("--month"), "monthly totals, streaks and averages"),
            JSON,
        ],
    ),
    asking(
        show(
            TIME,
            "Pause nudges",
            &["garlic", "ignore"],
            "Turn break nudges off for today, or on again.",
            &[],
        ),
        "Turn today's nudges off, or back on if they are off?",
        &[],
    ),
    asking(
        show(
            TIME,
            "Change a setting",
            &["garlic", "set"],
            "max_prompt_gap_minutes, max_generation_minutes, reset_hour, nudge_thresholds_minutes \
             or nudge_style.",
            &[needed("setting", Kind::Message, "KEY=VALUE, such as nudge_style=spicy")],
        ),
        "Change this setting?",
        &[],
    ),
    asking(
        show(
            TIME,
            "Sync",
            &["garlic", "sync"],
            "Push the time tracked here to the shared backend.",
            &[],
        ),
        "Send today's tracked time to the shared backend?",
        &[],
    ),
    asking(
        show(
            TIME,
            "Reset today",
            &["garlic", "reset", "--yes"],
            "Set today's timer back to zero.",
            &[],
        ),
        "Set today's time back to zero? This cannot be undone.",
        &[],
    ),
    asking(
        show(
            TIME,
            "Set garlic up",
            &["garlic", "setup"],
            "Set time tracking up, or take its hooks out again. Asks as it goes.",
            &[
                field("plugin", Kind::Switch("--plugin"), "for the Claude Code plugin"),
                field("hooks", Kind::Switch("--hooks"), "install the hooks by hand"),
                field("remove hooks", Kind::Switch("--remove-hooks"), "only take the hooks out"),
            ],
        ),
        "Change how garlic is set up in Claude Code?",
        &[],
    ),
    show(
        CLAUDE,
        "Design it",
        &["garnish", "setup"],
        "The status line's own screen: pick a preset, build a layout, install it.",
        &[],
    ),
    show(CLAUDE, "Presets", &["garnish", "presets"], "The gallery of complete examples.", &[]),
    show(CLAUDE, "Modules", &["garnish", "modules"], "What a status line can show.", &[]),
    show(
        CLAUDE,
        "Preview",
        &["garnish", "preview"],
        "Draw the status line for a saved payload.",
        &[
            needed("path", Kind::Message, "a fixture file, or a folder of them"),
            field(
                "preset",
                Kind::Choice("--preset", &["from config", "default", "minimal", "full", "compact"]),
                "instead of the one in your config",
            ),
            field(
                "icons",
                Kind::Choice("--icons", &["from config", "nerd", "unicode", "emoji", "ascii"]),
                "instead of the set in your config",
            ),
            field("theme", Kind::Text("--theme"), "instead of the one in your config"),
            field(
                "color",
                Kind::Choice("--color", &["auto", "always", "never"]),
                "always shows it here",
            ),
            field("width", Kind::Text("--width"), "terminal width to lay out for"),
        ],
    ),
    show(
        CLAUDE,
        "Check config",
        &["garnish", "config", "check"],
        "Every problem in the config file.",
        &[],
    ),
    show(
        CLAUDE,
        "Show config",
        &["garnish", "config", "show"],
        "The configuration in effect, in full.",
        &[],
    ),
    show(CLAUDE, "Config path", &["garnish", "config", "path"], "Where the config file is.", &[]),
    asking(
        show(
            CLAUDE,
            "New config",
            &["garnish", "config", "init"],
            "Write a config file with every setting explained.",
            &[
                field("preset", Kind::Text("--preset"), "a preset's name; empty for the default"),
                field("force", Kind::Switch("--force"), "replace the file there, keeping a backup"),
            ],
        ),
        "Write the status line's config file?",
        &[],
    ),
    asking(
        show(
            CLAUDE,
            "Install",
            &["garnish", "install"],
            "Wire garnish alone into Claude Code. Wire up does this for the whole pot.",
            &[
                field("dry run", Kind::Switch("--dry-run"), "only print what would change"),
                field("no config", Kind::Switch("--no-config"), "do not write a default config"),
                field("no skills", Kind::Switch("--no-skills"), "do not write the skills"),
            ],
        ),
        "Change Claude Code's settings.json? A backup is kept.",
        &["--dry-run"],
    ),
    show(CLAUDE, "Skills", &["garnish", "skills", "list"], "The skills garnish brings.", &[]),
    asking(
        show(
            CLAUDE,
            "Install skills",
            &["garnish", "skills", "install"],
            "Write those skills for Claude Code.",
            &[field("dir", Kind::Text("--dir"), "where to; empty for Claude Code's own folder")],
        ),
        "Write garnish's skills?",
        &[],
    ),
    show(CLAUDE, "Diagnose", &["garnish", "doctor"], "Versions, settings, config and cache.", &[]),
    show(CLAUDE, "Tidy cache", &["garnish", "gc"], "Remove caches idle for more than a day.", &[]),
    asking(
        show(
            DROPS,
            "Send a drop",
            &["drop"],
            "Send one dead drop.",
            &[
                needed("message", Kind::Message, "what to say"),
                field("alias", Kind::Text("--alias"), "sign it; empty stays anonymous"),
                field("endpoint", Kind::Text("--endpoint"), "where to; empty for this machine"),
            ],
        ),
        "Send this drop?",
        &[],
    ),
    show(DROPS, "Queue", &["drop", "queue"], "What waits, and what was given up on.", &[]),
    asking(
        show(DROPS, "Retry", &["drop", "retry"], "Queue the drops given up on again.", &[]),
        "Queue every undelivered drop again?",
        &[],
    ),
    show(
        DROPS,
        "Serve",
        &["serve"],
        "Run the server for drops and garlic's shared state, until you stop it or quit.",
        &[
            field("listen", Kind::Text("--listen"), "an address; empty for 127.0.0.1:8787"),
            field("no drop", Kind::Switch("--no-drop"), "do not take drops"),
            field("no garlic", Kind::Switch("--no-garlic"), "do not serve garlic's state"),
        ],
    ),
    show(
        STATION,
        "Status",
        &["status"],
        "The overview as text.",
        &[field("offline", Kind::Switch("--offline"), "only what this machine knows"), JSON],
    ),
    show(
        STATION,
        "Doctor",
        &["doctor"],
        "Check the wiring, tokens and tools, and say what to fix.",
        &[],
    ),
    asking(
        show(
            CLAUDE,
            "Connect Claude Code",
            &["setup"],
            "Put the status line and hooks into Claude Code's settings.json.",
            &[
                field("dry run", Kind::Switch("--dry-run"), "only print the result"),
                field("remove", Kind::Switch("--remove"), "take the wiring out again"),
            ],
        ),
        "Change Claude Code's settings.json?",
        &["--dry-run"],
    ),
    asking(
        show(
            STATION,
            "Link the tools",
            &["link"],
            "Make garlic, garnish, shuck, restock and devup links to this binary.",
            &[
                field("remove", Kind::Switch("--remove"), "remove the links it made"),
                field("force", Kind::Switch("--force"), "replace other files, kept as NAME.bak"),
                field("dir", Kind::Text("--dir"), "where; empty for next to this binary"),
            ],
        ),
        "Change the links?",
        &[],
    ),
    show(
        CLAUDE,
        "What is set up",
        &["pantry", "list"],
        "Everything Claude Code is set up with, scope by scope.",
        &[JSON],
    ),
    show(CLAUDE, "Your sous", &["sous", "show"], "Meet the companion this machine got.", &[JSON]),
    show(
        REPOS,
        "Repositories",
        &["skim", "repos"],
        "Your repositories, the ones that need you first.",
        &[JSON],
    ),
];

/// The command spelled with exactly these words.
pub fn find(words: &[&str]) -> Option<&'static Entry> {
    ENTRIES.iter().find(|entry| entry.words == words)
}

/// One line for each command: its words, a tab, its flags.
pub fn listing() -> String {
    ENTRIES
        .iter()
        .map(|entry| {
            let flags: Vec<&str> = entry
                .fields
                .iter()
                .filter_map(|field| match field.kind {
                    Kind::Switch(flag) | Kind::Choice(flag, _) | Kind::Text(flag) => Some(flag),
                    Kind::Many(flag, _) => flag,
                    Kind::Words | Kind::Message => None,
                })
                .collect();
            format!("{}\t{}\n", entry.words.join(" "), flags.join(" "))
        })
        .collect()
}
