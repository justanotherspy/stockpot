//! What can be backed up, in groups a person can choose between, and what is
//! never worth keeping.

use std::{fs, path::Path};

/// One thing to choose.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Group {
    pub name: &'static str,
    pub about: &'static str,
    /// Chosen the first time.
    pub usual: bool,
    /// Paths in the home directory. The longest one that fits a file decides
    /// its group.
    roots: &'static [&'static str],
}

/// Where the package lists are written, to be backed up from there.
pub(crate) const PACKAGES: &str = ".local/state/stockpot/packages";

/// Hidden files that no other group claims.
pub(crate) const CONFIG: &str = "config";

/// Paths named with `--include`.
pub(crate) const EXTRA: &str = "extra";

pub(crate) const GROUPS: &[Group] = &[
    Group {
        name: "documents",
        about: "Documents, Desktop, Templates",
        usual: true,
        roots: &["Documents", "Desktop", "Templates"],
    },
    Group {
        name: "keys",
        about: "SSH, GPG, keyrings, cloud credentials",
        usual: true,
        roots: &[
            ".ssh",
            ".gnupg",
            ".password-store",
            ".pki",
            ".aws",
            ".kube",
            ".config/age",
            ".config/sops",
            ".local/share/keyrings",
        ],
    },
    Group { name: CONFIG, about: "dotfiles and settings", usual: true, roots: &[] },
    Group {
        name: "repos",
        about: "code, with uncommitted and unpushed work",
        usual: true,
        roots: &[
            "repos",
            "src",
            "code",
            "Code",
            "projects",
            "Projects",
            "dev",
            "work",
            "git",
            "workspace",
        ],
    },
    Group {
        name: "browsers",
        about: "profiles: bookmarks, logins, open tabs",
        usual: true,
        roots: &[
            ".mozilla",
            ".zen",
            ".config/google-chrome",
            ".config/chromium",
            ".config/BraveSoftware",
            ".config/microsoft-edge",
            ".config/vivaldi",
            ".var/app/org.mozilla.firefox",
            ".var/app/org.chromium.Chromium",
            ".var/app/com.google.Chrome",
            ".var/app/com.brave.Browser",
            ".var/app/com.vivaldi.Vivaldi",
            ".var/app/app.zen_browser.zen",
            "snap/firefox",
            "snap/chromium",
        ],
    },
    Group {
        name: "packages",
        about: "lists of what is installed, to install it again",
        usual: true,
        roots: &[PACKAGES],
    },
    Group {
        name: "media",
        about: "Pictures, Videos, Music",
        usual: false,
        roots: &["Pictures", "Videos", "Music"],
    },
    Group { name: "downloads", about: "Downloads", usual: false, roots: &["Downloads"] },
    Group {
        name: "apps",
        about: "data of Flatpak and Snap apps, such as chat history",
        usual: false,
        roots: &[".var", "snap"],
    },
];

pub(crate) fn named(name: &str) -> Option<&'static Group> {
    GROUPS.iter().find(|group| group.name == name)
}

/// Every group's own paths.
pub(crate) fn roots() -> impl Iterator<Item = (&'static str, &'static Path)> {
    GROUPS.iter().flat_map(|group| group.roots.iter().map(|root| (group.name, Path::new(*root))))
}

/// The group a path in the home directory belongs to.
pub(crate) fn owner(rel: &Path) -> &'static str {
    roots()
        .filter(|(_, root)| rel.starts_with(root))
        .max_by_key(|(_, root)| root.components().count())
        .map_or_else(|| if hidden(rel) { CONFIG } else { EXTRA }, |(name, _)| name)
}

/// Whether a path starts in a hidden file or folder of the home directory.
pub(crate) fn hidden(rel: &Path) -> bool {
    rel.as_os_str().as_encoded_bytes().first() == Some(&b'.')
}

/// Places that programs fill again by themselves.
const REFILLED: &[&str] = &[
    ".cache",
    ".cargo/bin",
    ".cargo/git",
    ".cargo/registry",
    ".rustup",
    ".nvm",
    ".npm",
    ".bun",
    ".gradle/caches",
    ".m2/repository",
    ".ollama/models",
    ".vscode/extensions",
    ".config/Claude/vm_bundles",
    ".local/lib",
    ".local/share/Trash",
    ".local/share/containers",
    ".local/share/flatpak",
    ".local/share/pnpm",
    ".local/share/uv",
];

/// Folders that a build or a tool makes, wherever they are.
const BUILT: &[&str] = &[
    "node_modules",
    "__pycache__",
    ".cache",
    ".gradle",
    ".mypy_cache",
    ".next",
    ".nox",
    ".pytest_cache",
    ".ruff_cache",
    ".svelte-kit",
    ".tox",
    ".turbo",
];

/// Cache folders of desktop programs. Only looked for in hidden folders: a
/// folder of yours may well be called Cache.
const CACHES: &[&str] = &[
    "cache",
    "cache2",
    "caches",
    "cachestorage",
    "cacheddata",
    "cachedextensionvsixs",
    "code cache",
    "dawncache",
    "dawngraphitecache",
    "dawnwebgpucache",
    "gpucache",
    "graphitedawncache",
    "grshadercache",
    "shadercache",
    "startupcache",
];

/// Why the folder `rel` is left out, if it is. `dir` is where it is on disk.
pub(crate) fn skipped(rel: &Path, dir: &Path) -> Option<&'static str> {
    // Git's own files are taken as they are: a branch can have any name.
    if rel.components().any(|part| part.as_os_str() == ".git") {
        return None;
    }
    if REFILLED.iter().any(|path| rel == Path::new(path)) {
        return Some("caches and downloads");
    }
    let name = rel.file_name()?.to_str()?;
    if BUILT.contains(&name) {
        return Some("build output");
    }
    let beside = |file: &str| dir.with_file_name(file).is_file();
    if name == "target" && (beside("Cargo.toml") || beside("pom.xml")) {
        return Some("build output");
    }
    if dir.join("pyvenv.cfg").is_file() {
        return Some("build output");
    }
    if tagged(dir) || (hidden(rel) && CACHES.contains(&name.to_lowercase().as_str())) {
        return Some("caches and downloads");
    }
    None
}

/// Whether the folder says it is a cache (<https://bford.info/cachedir/>).
fn tagged(dir: &Path) -> bool {
    fs::read(dir.join("CACHEDIR.TAG"))
        .is_ok_and(|text| text.starts_with(b"Signature: 8a477f597d28d172789f06886806bc55"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_root_decides() {
        let of = |p: &str| owner(Path::new(p));
        assert_eq!(of("Documents/a"), "documents");
        assert_eq!(of("Documents2"), EXTRA);
        assert_eq!(of(".config/nvim/init.lua"), CONFIG);
        assert_eq!(of(".config/chromium/Default"), "browsers");
        assert_eq!(of(".var/app/org.chromium.Chromium/x"), "browsers");
        assert_eq!(of(".var/app/org.example.Chat/x"), "apps");
        assert_eq!(of(".local/share/keyrings/login"), "keys");
        assert_eq!(of(PACKAGES), "packages");
        assert_eq!(of("notes.txt"), EXTRA);
    }

    #[test]
    fn a_folder_called_target_is_only_build_output_beside_a_manifest() {
        let tmp = tempfile::tempdir().unwrap();
        let (mine, built) = (tmp.path().join("a/target"), tmp.path().join("b/target"));
        fs::create_dir_all(&mine).unwrap();
        fs::create_dir_all(&built).unwrap();
        fs::write(tmp.path().join("b/Cargo.toml"), "").unwrap();
        assert_eq!(skipped(Path::new("repos/a/target"), &mine), None);
        assert_eq!(skipped(Path::new("repos/b/target"), &built), Some("build output"));
        assert_eq!(skipped(Path::new("repos/b/.git/refs/heads/target"), &built), None);
    }

    #[test]
    fn a_cache_is_only_guessed_in_hidden_folders() {
        let nowhere = Path::new("/nonexistent/Cache");
        assert_eq!(skipped(Path::new("Documents/Cache"), nowhere), None);
        assert!(skipped(Path::new(".config/App/Cache"), nowhere).is_some());
    }
}
