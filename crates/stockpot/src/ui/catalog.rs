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

fn groups() -> Vec<String> {
    freezer::group_names()
}

fn fixable() -> Vec<String> {
    skim::posture::FIXABLE.iter().map(ToString::to_string).collect()
}

const SKIM_REPO: Field =
    field("repository", Kind::Words, "OWNER/NAME or a GitHub URL; empty for the one you are in");
const SKIM_OWNER: Field =
    field("owner", Kind::Text("--owner"), "every repository of this owner instead");
const SKIM_PULL: Field =
    needed("pull request", Kind::Words, "its number, OWNER/NAME#NUMBER, or its URL");
const SKIM_EXPECT: Field =
    needed("expect", Kind::Text("--expect"), "the digest on the last line of the plan you read");
const SKIM_MAJOR: Field =
    field("include major", Kind::Switch("--include-major"), "major updates too");
const SKIM_METHOD: Field = field(
    "method",
    Kind::Choice("--method", &["first allowed", "squash", "merge", "rebase"]),
    "how to merge",
);
const SKIM_APPROVE: Field = field("approve", Kind::Switch("--approve"), "approve it");
const SKIM_MERGE: Field =
    field("merge", Kind::Choice("--merge", &["no", "squash", "merge", "rebase"]), "merge it");
const SKIM_COMMENT: Field = field("comment", Kind::Text("--comment"), "comment with this text");
const SKIM_REVIEW: Field = field(
    "review",
    Kind::Choice("--review", &["no", "comment", "approve", "request-changes"]),
    "submit a review, with the comments on lines kept in the Repos tab",
);
const SKIM_SUMMARY: Field =
    field("summary", Kind::Text("--summary"), "with a review: its own text");
const SKIM_FIXES: Field = field(
    "checks",
    Kind::Many(Some("--fix"), fixable),
    "only these; none picked means every check that has a fix",
);

pub const ENTRIES: &[Entry] = &[
    asking(
        show(
            SOFTWARE,
            "Update everything",
            &["restock"],
            "Update the toolchain, module by module. Some modules ask for your password.",
            &[
                field("modules", Kind::Many(None, modules), "only these; none picked means all"),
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
        "Update plan",
        &["restock", "--plan"],
        "What an update would do, without doing it.",
        &[field("modules", Kind::Many(None, modules), "only these; none picked means all"), JSON],
    ),
    show(
        SOFTWARE,
        "Disk space",
        &["restock", "--clean", "--plan"],
        "What takes up space and can be downloaded or built again. Removes nothing.",
        &[field("items", Kind::Many(None, cleanable), "only these; none picked means all")],
    ),
    asking(
        show(
            SOFTWARE,
            "Clean up",
            &["restock", "--clean"],
            "Free that space. Asks about each item, and removes only what you say yes to.",
            &[field("items", Kind::Many(None, cleanable), "only these; none picked means all")],
        ),
        "Free disk space? Each item is asked about again before it goes.",
        &[],
    ),
    show(
        BACKUPS,
        "Backup plan",
        &["freeze", "--plan"],
        "What a backup would hold and what it would skip.",
        &[
            field(
                "groups",
                Kind::Many(Some("--groups"), groups),
                "none picked: those from last time",
            ),
            field("include", Kind::Text("--include"), "one more file or folder in your home"),
        ],
    ),
    asking(
        show(
            BACKUPS,
            "Back up",
            &["freeze"],
            "Back up into an encrypted folder and check it. It asks for the passphrase.",
            &[
                field("groups", Kind::Many(Some("--groups"), groups), "none picked: it asks"),
                field("include", Kind::Text("--include"), "one more file or folder in your home"),
                field("to", Kind::Text("--to"), "the backup folder; empty for the last one used"),
            ],
        ),
        "Make a backup now?",
        &[],
    ),
    asking(
        show(
            BACKUPS,
            "Restore",
            &["thaw"],
            "Restore a backup, all of it or a part. It asks for the passphrase.",
            &[
                field("items", Kind::Words, "groups or paths, such as keys or .config/nvim"),
                field("list", Kind::Switch("--list"), "only list the backups and what is in one"),
                field("plan", Kind::Switch("--plan"), "only show what would be restored"),
                field(
                    "overwrite",
                    Kind::Switch("--overwrite"),
                    "replace files that are there already",
                ),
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
        &["--plan", "--list"],
    ),
    show(
        HARDWARE,
        "Firmware",
        &["stove"],
        "Firmware updates that are waiting. Installs nothing.",
        &[],
    ),
    asking(
        show(
            HARDWARE,
            "Update firmware",
            &["stove", "--apply"],
            "Install firmware updates, after checking power and the last backup, and asking.",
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
    show(
        TIME,
        "Pause nudges",
        &["garlic", "ignore"],
        "Turn break nudges off for today, or on again.",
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
    show(
        TIME,
        "Sync",
        &["garlic", "sync"],
        "Push the time tracked here to the shared backend.",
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
        &[
            field(
                "owner",
                Kind::Text("--owner"),
                "whose; empty for the owner of the repository you are in",
            ),
            field("repo", Kind::Text("--repo"), "only this one, as OWNER/NAME"),
            JSON,
        ],
    ),
    show(
        REPOS,
        "Updates",
        &["skim", "updates"],
        "Renovate's open pull requests, and which can be merged now.",
        &[SKIM_REPO, SKIM_OWNER, JSON],
    ),
    show(
        REPOS,
        "Merge plan",
        &["skim", "updates", "--merge-ready"],
        "What merging every ready update would send to GitHub. Changes nothing.",
        &[SKIM_REPO, SKIM_OWNER, SKIM_MAJOR, SKIM_METHOD, JSON],
    ),
    asking(
        show(
            REPOS,
            "Merge updates",
            &["skim", "updates", "--merge-ready", "--apply"],
            "Merge the updates that are ready. Each is read again first; one that moved is left.",
            &[SKIM_EXPECT, SKIM_REPO, SKIM_OWNER, SKIM_MAJOR, SKIM_METHOD],
        ),
        "Merge these updates on GitHub? A merge cannot be undone from here.",
        &[],
    ),
    show(
        REPOS,
        "Pull requests",
        &["skim", "prs"],
        "Every open pull request, and whether it can merge.",
        &[SKIM_REPO, SKIM_OWNER, JSON],
    ),
    show(
        REPOS,
        "Pull request",
        &["skim", "pr"],
        "One pull request: summary, files, checks, reviews. With an action: the plan for it.",
        &[
            SKIM_PULL,
            field("diff", Kind::Switch("--diff"), "the patches too"),
            SKIM_APPROVE,
            SKIM_REVIEW,
            SKIM_SUMMARY,
            SKIM_MERGE,
            SKIM_COMMENT,
            JSON,
        ],
    ),
    asking(
        show(
            REPOS,
            "Act on a pull request",
            &["skim", "pr", "--apply"],
            "Approve, review, merge or comment. It is read again first; nothing is sent if it moved.",
            &[
                SKIM_PULL,
                SKIM_EXPECT,
                SKIM_APPROVE,
                SKIM_REVIEW,
                SKIM_SUMMARY,
                SKIM_MERGE,
                SKIM_COMMENT,
            ],
        ),
        "Send this to GitHub? An approval, a review, a merge or a comment is not taken back from here.",
        &[],
    ),
    show(
        REPOS,
        "Security posture",
        &["skim", "secure"],
        "The security settings of a repository, check by check, and its open alerts.",
        &[SKIM_REPO, SKIM_OWNER, JSON],
    ),
    show(
        REPOS,
        "Posture fix plan",
        &["skim", "secure", "--fix"],
        "What fixing the posture would send to GitHub. Changes nothing.",
        &[SKIM_FIXES, SKIM_REPO, JSON],
    ),
    asking(
        show(
            REPOS,
            "Fix posture",
            &["skim", "secure", "--apply", "--fix"],
            "Change the repository's settings on GitHub. Each is read again first.",
            &[SKIM_EXPECT, SKIM_FIXES, SKIM_REPO],
        ),
        "Change these settings of the repository on GitHub?",
        &[],
    ),
    show(
        REPOS,
        "Renovate",
        &["skim", "renovate"],
        "Whether Renovate is set up, what its config extends, and what looks off.",
        &[SKIM_REPO, SKIM_OWNER, JSON],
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
