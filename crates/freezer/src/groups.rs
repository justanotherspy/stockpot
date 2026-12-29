//! What can be backed up, in groups a person can choose between, and what is
//! never worth keeping.

use std::{ffi::OsStr, fs::File, io::Read as _, path::Path};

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
            "Library/Keychains",
        ],
    },
    Group {
        name: CONFIG,
        about: "dotfiles and settings",
        usual: true,
        // Hidden files, and where a Mac keeps the settings of its programs.
        roots: &[
            "Library/Fonts",
            "Library/KeyBindings",
            "Library/LaunchAgents",
            "Library/Preferences",
            "Library/Services",
            "Library/Application Support/Claude",
            "Library/Application Support/Code/User",
            "Library/Application Support/Cursor/User",
            "Library/Application Support/com.mitchellh.ghostty",
            "Library/Application Support/go",
            "Library/Application Support/iTerm2",
            "Library/Application Support/lazygit",
        ],
    },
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
            "Library/Safari",
            "Library/Application Support/Arc",
            "Library/Application Support/BraveSoftware",
            "Library/Application Support/Chromium",
            "Library/Application Support/Firefox",
            "Library/Application Support/Google/Chrome",
            "Library/Application Support/Microsoft Edge",
            "Library/Application Support/Vivaldi",
            "Library/Application Support/zen",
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
        about: "Pictures, Videos or Movies, Music",
        usual: false,
        roots: &["Pictures", "Videos", "Movies", "Music"],
    },
    Group { name: "downloads", about: "Downloads", usual: false, roots: &["Downloads"] },
    Group {
        name: "apps",
        about: "data of desktop apps, such as chat history",
        usual: false,
        roots: &[".var", "snap", "Library/Application Support"],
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

/// Whether programs keep their own files there, and not a person: a hidden
/// folder, or the Library of a Mac.
fn programs(rel: &Path) -> bool {
    hidden(rel) || rel.starts_with("Library")
}

/// Places that programs fill again by themselves.
const REFILLED: &[&str] = &[
    ".Trash",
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
    ".grok/downloads",
    ".grok/runtime",
    ".local/lib",
    ".local/share/Trash",
    ".local/share/containers/cache",
    ".local/share/claude/versions",
    ".local/share/flatpak",
    ".local/share/mise/installs",
    ".local/share/pnpm",
    ".local/share/uv",
    "Library/Application Support/Claude/vm_bundles",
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

/// What a virtualenv is made of, and nothing of yours.
const VENV: &[&str] = &[
    "bin",
    "etc",
    "include",
    "lib",
    "lib64",
    "share",
    "pyvenv.cfg",
    ".gitignore",
    ".lock",
    "CACHEDIR.TAG",
];

/// Cache folders of desktop programs. Only looked for where programs keep
/// their files: a folder of yours may well be called Cache.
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
    // Images can be pulled again. What a container wrote to a volume cannot.
    if rel.parent() == Some(Path::new(".local/share/containers/storage")) && name != "volumes" {
        return Some("caches and downloads");
    }
    // With a virtualenv at its root, a project is more than a virtualenv.
    let of_venv = |up: &Path| up.join("pyvenv.cfg").is_file();
    if name == "site-packages" && dir.ancestors().nth(3).is_some_and(of_venv) {
        return Some("build output");
    }
    // Whatever a checkout says about itself, it holds work.
    if dir.join(".git").symlink_metadata().is_ok() {
        return None;
    }
    if of_venv(dir) && only_venv(dir) {
        return Some("build output");
    }
    if tagged(dir) || (programs(rel) && CACHES.contains(&name.to_lowercase().as_str())) {
        return Some("caches and downloads");
    }
    None
}

/// Whether the folder says it is a cache (<https://bford.info/cachedir/>).
fn tagged(dir: &Path) -> bool {
    const SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";
    let tag = dir.join("CACHEDIR.TAG");
    // A checkout can hold a link to a device, which never ends.
    if !tag.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    let length = u64::try_from(SIGNATURE.len()).unwrap_or(u64::MAX);
    let mut start = Vec::new();
    File::open(tag)
        .and_then(|file| file.take(length).read_to_end(&mut start))
        .is_ok_and(|_| start == SIGNATURE)
}

/// Whether nothing but a virtualenv is in the folder.
fn only_venv(dir: &Path) -> bool {
    dir.read_dir().is_ok_and(|mut entries| {
        entries.all(|entry| {
            entry.is_ok_and(|entry| VENV.iter().any(|name| entry.file_name() == OsStr::new(name)))
        })
    })
}

/// The usual groups that this home directory has something of and a backup of
/// `groups` leaves out.
pub(crate) fn left_out(home: &Path, groups: &[String]) -> Vec<&'static str> {
    let here = |group: &Group| group.roots.iter().any(|root| home.join(root).exists());
    GROUPS
        .iter()
        .filter(|group| group.usual && group.name != "packages")
        .filter(|group| !groups.iter().any(|name| name == group.name))
        .filter(|group| group.name == CONFIG || here(group))
        .map(|group| group.name)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;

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
        let support = |rest: &str| owner(&Path::new("Library/Application Support").join(rest));
        assert_eq!(support("Google/Chrome/Default/Bookmarks"), "browsers");
        assert_eq!(support("Code/User/settings.json"), CONFIG);
        assert_eq!(support("Example Chat/history"), "apps");
        assert_eq!(of("Library/Keychains/login.keychain-db"), "keys");
        assert_eq!(of("Library/Mail"), EXTRA);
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
    fn a_project_with_a_virtualenv_at_its_root_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let make = |files: &[&str]| {
            for file in files {
                let file = tmp.path().join(file);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, "").unwrap();
            }
        };
        make(&["app/pyvenv.cfg", "app/main.py", "app/lib/python3.14/site-packages/x.py"]);
        make(&["app/.venv/pyvenv.cfg", "app/.venv/bin/python", "app/.venv/.gitignore"]);
        make(&["git/pyvenv.cfg", "git/.git/HEAD"]);
        let of = |rel: &str| skipped(&Path::new("repos").join(rel), &tmp.path().join(rel));
        assert_eq!(of("app"), None);
        assert_eq!(of("app/lib"), None);
        assert_eq!(of("app/lib/python3.14/site-packages"), Some("build output"));
        assert_eq!(of("app/.venv"), Some("build output"));
        assert_eq!(of("git"), None);
    }

    #[test]
    fn a_tag_counts_only_as_a_file_and_not_in_a_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let tag = "Signature: 8a477f597d28d172789f06886806bc55\n# more";
        for name in ["cache", "checkout/.git", "device"] {
            fs::create_dir_all(tmp.path().join(name)).unwrap();
        }
        fs::write(tmp.path().join("cache/CACHEDIR.TAG"), tag).unwrap();
        fs::write(tmp.path().join("checkout/CACHEDIR.TAG"), tag).unwrap();
        std::os::unix::fs::symlink("/dev/zero", tmp.path().join("device/CACHEDIR.TAG")).unwrap();
        let of = |rel: &str| skipped(&Path::new("repos").join(rel), &tmp.path().join(rel));
        assert_eq!(of("cache"), Some("caches and downloads"));
        assert_eq!(of("checkout"), None);
        assert_eq!(of("device"), None);
    }

    #[test]
    fn container_volumes_are_kept_and_images_are_not() {
        let of = |rel: &str| skipped(Path::new(rel), &Path::new("/nonexistent").join(rel));
        assert_eq!(of(".local/share/containers/storage/volumes"), None);
        assert!(of(".local/share/containers/storage/overlay").is_some());
    }

    #[test]
    fn a_cache_is_only_guessed_where_programs_keep_files() {
        let nowhere = Path::new("/nonexistent/Cache");
        assert_eq!(skipped(Path::new("Documents/Cache"), nowhere), None);
        assert!(skipped(Path::new(".config/App/Cache"), nowhere).is_some());
        let app = Path::new("Library/Application Support/App/Cache");
        assert!(skipped(app, nowhere).is_some());
        assert!(skipped(Path::new(".Trash"), nowhere).is_some());
    }
}
