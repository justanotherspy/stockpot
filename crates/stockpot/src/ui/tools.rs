//! The tabs: what each tool is for, in plain words, and where to start.

/// A tab.
#[derive(Debug)]
pub struct Tool {
    pub name: &'static str,
    /// The names it goes by on the command line.
    pub commands: &'static str,
    /// One line, for a list.
    pub brief: &'static str,
    /// A short paragraph, for someone who has never used it.
    pub about: &'static str,
    /// What to try first: why, and the command's words in the catalogue.
    pub start: &'static [(&'static str, &'static [&'static str])],
}

pub const HOME: usize = 0;
pub const LAPTOP: usize = 1;
pub const GITHUB: usize = 2;
pub const TIME: usize = 3;
pub const LINE: usize = 4;
pub const DROPS: usize = 5;
pub const SETUP: usize = 6;

pub const TOOLS: [Tool; 7] = [
    Tool {
        name: "Home",
        commands: "",
        brief: "what needs you, across every tool",
        about: "",
        start: &[],
    },
    Tool {
        name: "Laptop",
        commands: "restock  freeze  thaw  stove",
        brief: "updates, disk space, backups and firmware",
        about: "Looks after this laptop. One command updates every developer tool on it, another \
                finds disk space to free, and a third makes an encrypted backup, which you want \
                before a firmware update. Nothing is removed or installed without asking.",
        start: &[
            ("See what an update would do", &["restock", "--plan"]),
            ("Update everything", &["restock"]),
            ("Make a backup", &["freeze"]),
        ],
    },
    Tool {
        name: "GitHub",
        commands: "shuck",
        brief: "why a pull request is red, and what reviewers want",
        about: "Tells you why a pull request is red. It brings only the logs of the steps that \
                failed, what reviewers asked for, and open security alerts, so there is no \
                clicking through the Actions pages. It looks at the branch you are on.",
        start: &[
            ("Read the failing steps' logs", &["shuck", "logs"]),
            ("See what reviewers said", &["shuck", "reviews"]),
            ("Check that actions are pinned", &["shuck", "pins"]),
        ],
    },
    Tool {
        name: "Time",
        commands: "garlic",
        brief: "hours in Claude Code, and when to take a break",
        about: "Counts the time you really spend in Claude Code. Sessions side by side count \
                once, and agents working alone are kept apart from you. As the day gets long it \
                nudges you to take a break.",
        start: &[
            ("See today's time", &["garlic", "status"]),
            ("Pause today's nudges", &["garlic", "ignore"]),
        ],
    },
    Tool {
        name: "Status line",
        commands: "garnish",
        brief: "the line under Claude Code's prompt, your way",
        about: "Draws the line under Claude Code's prompt: folder, branch, model, cost, limits \
                and more. Start from a preset, then move things around until it is yours. What \
                you see below is what you get.",
        start: &[
            ("Pick a design or build your own", &["garnish", "setup"]),
            ("Check the config for mistakes", &["garnish", "config", "check"]),
        ],
    },
    Tool {
        name: "Drops",
        commands: "drop  serve",
        brief: "anonymous messages, sent and received",
        about: "A dead drop is an anonymous message. Send one from here, see what still waits to \
                be delivered, or run the server that takes them in and posts them to Slack.",
        start: &[
            ("Send a drop", &["drop"]),
            ("See what is waiting", &["drop", "queue"]),
            ("Run the server", &["serve"]),
        ],
    },
    Tool {
        name: "Setup",
        commands: "setup  link  doctor",
        brief: "connect it all to Claude Code and your shell",
        about: "Connects the tools to Claude Code and to your shell. Each line below says what is \
                ready. Press Enter on one that is not, and it does that step for you.",
        start: &[],
    },
];
