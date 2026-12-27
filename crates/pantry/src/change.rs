//! The changes the pantry knows how to make, and the command line each
//! one is. A change is only a wish: [`crate::plan`] says what it would do.

use std::path::Path;

use serde::Serialize;
use shuck_core::plain::one_line;

use crate::{mask, model::Scope, roots::Roots};

/// One thing to change about Claude Code's setup. Where a change is about
/// a repository, it is the main project of the roots it is planned for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "change", rename_all = "kebab-case")]
pub enum Change {
    /// Turn a plugin on or off in one scope's settings.
    Plugin {
        /// The plugin, as `name@marketplace`.
        id: String,
        /// On, or off.
        on: bool,
        /// The settings file to say so in.
        scope: Scope,
    },
    /// Install a plugin.
    Install {
        /// The plugin, as `name@marketplace`.
        id: String,
        /// Who it is installed for.
        scope: Scope,
    },
    /// Update an installed plugin.
    Update {
        /// The plugin.
        id: String,
        /// The install to update, when there are several.
        scope: Option<Scope>,
    },
    /// Uninstall a plugin.
    Uninstall {
        /// The plugin.
        id: String,
        /// The install to remove, when there are several.
        scope: Option<Scope>,
        /// Keep the plugin's data folder.
        keep_data: bool,
    },
    /// Add a marketplace.
    AddMarketplace {
        /// A GitHub `owner/repo`, a git URL or a folder.
        source: String,
        /// The settings file that names it.
        scope: Scope,
    },
    /// Remove a marketplace, and with it the plugins installed from it.
    RemoveMarketplace {
        /// What it is called.
        name: String,
    },
    /// Turn an MCP server on or off for the main project.
    Mcp {
        /// The server.
        name: String,
        /// On, or off.
        on: bool,
    },
    /// Remove an MCP server's definition.
    RemoveMcp {
        /// The server.
        name: String,
        /// The scope it is defined in, when it is defined in several.
        scope: Option<Scope>,
    },
    /// Switch all hooks off, or on again, in one scope's settings.
    Hooks {
        /// On, or off.
        on: bool,
        /// The settings file to say so in.
        scope: Scope,
    },
    /// Take one hook out of the file it is in.
    RemoveHook {
        /// The hook's short name, as the inventory gives it.
        id: String,
    },
    /// Set the status line's command in one scope's settings, or clear it.
    StatusLine {
        /// The command. `None` clears the status line.
        command: Option<String>,
        /// The settings file.
        scope: Scope,
    },
}

impl Change {
    /// The same change as it may be printed: a secret in a status line's
    /// command or in a marketplace's address is masked.
    #[must_use]
    pub fn shown(&self) -> Self {
        match self {
            Self::AddMarketplace { source, scope } => {
                Self::AddMarketplace { source: mask::url(&one_line(source)), scope: *scope }
            }
            Self::StatusLine { command: Some(command), scope } => {
                Self::StatusLine { command: Some(mask::command(&one_line(command))), scope: *scope }
            }
            other => other.clone(),
        }
    }

    /// The words after `stockpot` that plan this change. With `--apply`
    /// after them they carry it out, which is how a screen runs a change:
    /// one command, shown before it is run.
    #[must_use]
    pub fn words(&self, roots: &Roots) -> Vec<String> {
        // What comes first, the scope when one is named, whether a
        // repository is touched whatever the scope, and what comes last.
        let (head, scope, project, tail): (Vec<&str>, Option<Scope>, bool, &[&str]) = match self {
            Self::Plugin { id, on, scope } => {
                (vec![if *on { "enable" } else { "disable" }, id], Some(*scope), false, &[])
            }
            Self::Install { id, scope } => (vec!["install", id], Some(*scope), false, &[]),
            Self::Update { id, scope } => (vec!["update", id], *scope, false, &[]),
            Self::Uninstall { id, scope, keep_data } => {
                let tail: &[&str] = if *keep_data { &["--keep-data"] } else { &[] };
                (vec!["uninstall", id], *scope, false, tail)
            }
            Self::AddMarketplace { source, scope } => {
                (vec!["marketplace", "add", source], Some(*scope), false, &[])
            }
            Self::RemoveMarketplace { name } => {
                (vec!["marketplace", "remove", name], None, true, &[])
            }
            Self::Mcp { name, on } => {
                (vec!["mcp", if *on { "enable" } else { "disable" }, name], None, true, &[])
            }
            Self::RemoveMcp { name, scope } => (vec!["mcp", "remove", name], *scope, true, &[]),
            Self::Hooks { on, scope } => {
                (vec!["hooks", if *on { "on" } else { "off" }], Some(*scope), false, &[])
            }
            Self::RemoveHook { id } => (vec!["hook", "remove", id], None, true, &[]),
            Self::StatusLine { command: Some(command), scope } => {
                (vec!["statusline", "set", command], Some(*scope), false, &[])
            }
            Self::StatusLine { command: None, scope } => {
                (vec!["statusline", "clear"], Some(*scope), false, &[])
            }
        };
        let mut words: Vec<String> = std::iter::once("pantry")
            .chain(head)
            .chain(scope.iter().flat_map(|scope| ["--scope", scope.word()]))
            .chain(tail.iter().copied())
            .map(str::to_owned)
            .collect();
        // A change that touches a repository names it, so it means the
        // same wherever it is run from.
        let project = project || matches!(scope, Some(Scope::Project | Scope::Local));
        if project {
            words.extend(["--dir".to_owned(), roots.project.to_string_lossy().into_owned()]);
        }
        words
    }
}

/// Why a name cannot be handed to a command, or `None` when it can. A name
/// that starts with a dash would be read as an option, and one with a
/// control character is nobody's name.
pub(crate) fn unusable(what: &str, name: &str) -> Option<String> {
    if name.trim().is_empty() {
        Some(format!("The {what} is empty."))
    } else if name.starts_with('-') {
        Some(format!("The {what} starts with a dash, which a command would read as an option."))
    } else if name.chars().any(char::is_control) {
        Some(format!("The {what} holds a control character."))
    } else {
        None
    }
}

/// A scope's settings, in words.
pub(crate) fn place(scope: Scope, project: &Path) -> String {
    match scope {
        Scope::User => "your user settings".to_owned(),
        Scope::Project => format!("the shared settings of {}", project.display()),
        Scope::Local => format!("the local settings of {}", project.display()),
        Scope::Managed => "the managed settings".to_owned(),
        Scope::Plugin => "a plugin".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_change_is_one_command_line() {
        let roots = Roots::at("/cfg", "/repo");
        let line = |change: Change| change.words(&roots).join(" ");
        let id = || "hey@37signals".to_owned();
        assert_eq!(
            line(Change::Plugin { id: id(), on: true, scope: Scope::User }),
            "pantry enable hey@37signals --scope user"
        );
        assert_eq!(
            line(Change::Plugin { id: id(), on: false, scope: Scope::Local }),
            "pantry disable hey@37signals --scope local --dir /repo"
        );
        assert_eq!(
            line(Change::Install { id: id(), scope: Scope::Project }),
            "pantry install hey@37signals --scope project --dir /repo"
        );
        assert_eq!(line(Change::Update { id: id(), scope: None }), "pantry update hey@37signals");
        assert_eq!(
            line(Change::Uninstall { id: id(), scope: Some(Scope::User), keep_data: true }),
            "pantry uninstall hey@37signals --scope user --keep-data"
        );
        assert_eq!(
            line(Change::AddMarketplace {
                source: "basecamp/claude-plugins".to_owned(),
                scope: Scope::User
            }),
            "pantry marketplace add basecamp/claude-plugins --scope user"
        );
        assert_eq!(
            line(Change::RemoveMarketplace { name: "37signals".to_owned() }),
            "pantry marketplace remove 37signals --dir /repo"
        );
        assert_eq!(
            line(Change::Mcp { name: "linear".to_owned(), on: false }),
            "pantry mcp disable linear --dir /repo"
        );
        assert_eq!(
            line(Change::RemoveMcp { name: "linear".to_owned(), scope: Some(Scope::User) }),
            "pantry mcp remove linear --scope user --dir /repo"
        );
        assert_eq!(
            line(Change::Hooks { on: false, scope: Scope::User }),
            "pantry hooks off --scope user"
        );
        assert_eq!(
            line(Change::RemoveHook { id: "a1b2c3d4".to_owned() }),
            "pantry hook remove a1b2c3d4 --dir /repo"
        );
        assert_eq!(
            Change::StatusLine { command: Some("stockpot garnish".to_owned()), scope: Scope::User }
                .words(&roots),
            ["pantry", "statusline", "set", "stockpot garnish", "--scope", "user"]
        );
        assert_eq!(
            line(Change::StatusLine { command: None, scope: Scope::Local }),
            "pantry statusline clear --scope local --dir /repo"
        );
    }

    #[test]
    fn a_name_a_command_would_misread_is_turned_away() {
        assert_eq!(unusable("plugin", "hey@37signals"), None);
        assert!(unusable("plugin", "--scope").unwrap().contains("starts with a dash"));
        assert!(unusable("plugin", " ").unwrap().contains("is empty"));
        assert!(unusable("plugin", "a\u{1b}b").unwrap().contains("control character"));
    }
}
