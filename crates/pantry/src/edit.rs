//! Changing one place in a JSON file and nothing else: JSON pointers, the
//! one value they name, the file's own indentation, and a write that goes
//! through a temporary file and leaves a backup beside the original.

use std::{
    fmt::{self, Write as _},
    io::Write as _,
    path::{Path, PathBuf},
};

use serde::{Serialize, Serializer};
use serde_json::{Map, Value, ser::PrettyFormatter};
use sha2::{Digest as _, Sha256};

use crate::mask;

/// A JSON pointer (RFC 6901) to the place these keys lead to.
pub(crate) fn pointer(parts: &[&str]) -> String {
    parts.iter().fold(String::new(), |mut pointer, part| {
        let _ = write!(pointer, "/{}", part.replace('~', "~0").replace('/', "~1"));
        pointer
    })
}

/// The keys a JSON pointer is made of.
pub(crate) fn parts(pointer: &str) -> Vec<String> {
    pointer.split('/').skip(1).map(|part| part.replace("~1", "/").replace("~0", "~")).collect()
}

/// The sha256 of a file's bytes, in hex.
pub(crate) fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

/// One change to one place in a file.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct Op {
    /// The place: a JSON pointer. Empty for the whole file.
    pub pointer: String,
    /// What is there now, with secrets masked. `None`: nothing is.
    pub before: Option<Value>,
    /// What will be there. `None`: it is taken out. Shown masked, written as it is.
    #[serde(serialize_with = "masked")]
    pub after: Option<Value>,
}

// serde hands a field to `serialize_with` by reference, whatever its type.
#[allow(clippy::ref_option, reason = "the signature serde calls")]
fn masked<S: Serializer>(value: &Option<Value>, to: S) -> Result<S::Ok, S::Error> {
    value.as_ref().map(mask::json).serialize(to)
}

impl fmt::Debug for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Op")
            .field("pointer", &self.pointer)
            .field("before", &self.before)
            .field("after", &self.after.as_ref().map(mask::json))
            .finish()
    }
}

/// The change that puts `value` at the place `keys` lead to. Where the way
/// there does not exist yet, the change is planned at the first missing
/// key, with the rest of the way inside it: so the one pointer it names is
/// still the only place that changes. `None` when the value is there already.
pub(crate) fn set(doc: Option<&Value>, keys: &[&str], value: Value) -> Option<Op> {
    let mut here = doc;
    for (depth, key) in keys.iter().enumerate() {
        let below = here.and_then(|at| child(at, key));
        if below.is_none() {
            // Everything from this key on is new: wrap the value in the missing maps.
            let rest = keys.get(depth.saturating_add(1)..).unwrap_or_default();
            let wrapped = rest.iter().rev().fold(value, |inner, key| {
                Value::Object(Map::from_iter([((*key).to_owned(), inner)]))
            });
            let at = keys.get(..=depth).unwrap_or_default();
            return match here {
                // No file at all: the whole document is new.
                None if depth == 0 && doc.is_none() => Some(Op {
                    pointer: String::new(),
                    before: None,
                    after: Some(Value::Object(Map::from_iter([((*key).to_owned(), wrapped)]))),
                }),
                _ => Some(Op { pointer: pointer(at), before: None, after: Some(wrapped) }),
            };
        }
        here = below;
    }
    let now = here?;
    (*now != value).then(|| Op {
        pointer: pointer(keys),
        before: Some(mask::json(now)),
        after: Some(value),
    })
}

/// The change that adds `value` to the end of the list `keys` lead to,
/// making the list when it is not there. `None` when the list has it.
pub(crate) fn push(doc: Option<&Value>, keys: &[&str], value: &str) -> Option<Op> {
    let list = doc.and_then(|doc| doc.pointer(&pointer(keys))).and_then(Value::as_array);
    match list {
        Some(list) if list.iter().any(|item| item.as_str() == Some(value)) => None,
        Some(list) => Some(Op {
            pointer: format!("{}/{}", pointer(keys), list.len()),
            before: None,
            after: Some(Value::String(value.to_owned())),
        }),
        None => set(doc, keys, Value::Array(vec![Value::String(value.to_owned())])),
    }
}

/// The change that takes `value` out of the list `keys` lead to. `None`
/// when it is not in it.
pub(crate) fn pull(doc: Option<&Value>, keys: &[&str], value: &str) -> Option<Op> {
    let list = doc?.pointer(&pointer(keys))?.as_array()?;
    let at = list.iter().position(|item| item.as_str() == Some(value))?;
    Some(Op {
        pointer: format!("{}/{at}", pointer(keys)),
        before: Some(Value::String(value.to_owned())),
        after: None,
    })
}

/// The change that takes out what `keys` lead to. `None` when there is
/// nothing there.
pub(crate) fn remove(doc: Option<&Value>, keys: &[&str]) -> Option<Op> {
    let at = pointer(keys);
    Some(Op { before: Some(mask::json(doc?.pointer(&at)?)), pointer: at, after: None })
}

/// The changes that turn `before` into `after`, a key at a time. A key of
/// the top level whose value is a map on both sides is compared a level
/// further down, so that one event of `hooks` or one key of `statusLine`
/// is one change and the rest of the map is not named at all. With no file
/// before, the whole document is the one change.
pub(crate) fn diff(before: Option<&Value>, after: &Value) -> Vec<Op> {
    let (Some(Value::Object(was)), Value::Object(will)) = (before, after) else {
        return if before == Some(after) {
            Vec::new()
        } else {
            vec![Op {
                pointer: String::new(),
                before: before.map(mask::json),
                after: Some(after.clone()),
            }]
        };
    };
    let mut ops = Vec::new();
    level(was, will, &[], true, &mut ops);
    ops
}

/// One map against another, at `way`; `deeper` says whether a map under a
/// key is taken apart as well.
fn level(
    was: &Map<String, Value>,
    will: &Map<String, Value>,
    way: &[&str],
    deeper: bool,
    ops: &mut Vec<Op>,
) {
    let at = |key: &str| {
        let keys: Vec<&str> = way.iter().copied().chain([key]).collect();
        pointer(&keys)
    };
    for (key, old) in was {
        match (old, will.get(key)) {
            (_, None) => {
                ops.push(Op { pointer: at(key), before: Some(mask::json(old)), after: None });
            }
            (old, Some(new)) if old == new => {}
            (Value::Object(old), Some(Value::Object(new))) if deeper => {
                let inner: Vec<&str> = way.iter().copied().chain([key.as_str()]).collect();
                level(old, new, &inner, false, ops);
            }
            (old, Some(new)) => ops.push(Op {
                pointer: at(key),
                before: Some(mask::json(old)),
                after: Some(new.clone()),
            }),
        }
    }
    for (key, new) in will {
        if !was.contains_key(key) {
            ops.push(Op { pointer: at(key), before: None, after: Some(new.clone()) });
        }
    }
}

/// The value under one key of a map, or one index of a list.
fn child<'a>(at: &'a Value, key: &str) -> Option<&'a Value> {
    match at {
        Value::Object(map) => map.get(key),
        Value::Array(list) => list.get(key.parse::<usize>().ok()?),
        _ => None,
    }
}

/// Carries out one change on a document. Keys keep their order: a key
/// that is replaced stays where it was, a new one goes last.
///
/// # Errors
///
/// A sentence when the place the change names is not there.
pub(crate) fn carry_out(doc: &mut Option<Value>, op: &Op) -> Result<(), String> {
    let keys = parts(&op.pointer);
    let Some((last, way)) = keys.split_last() else {
        doc.clone_from(&op.after);
        return Ok(());
    };
    let gone = || format!("{} is no longer there", op.pointer);
    let way: Vec<&str> = way.iter().map(String::as_str).collect();
    let parent = doc.as_mut().and_then(|doc| doc.pointer_mut(&pointer(&way))).ok_or_else(gone)?;
    match (parent, &op.after) {
        (Value::Object(map), Some(value)) => {
            map.insert(last.clone(), value.clone());
        }
        (Value::Object(map), None) => {
            map.shift_remove(last).ok_or_else(gone)?;
        }
        (Value::Array(items), after) => {
            let at = last.parse::<usize>().map_err(|_| gone())?;
            match after {
                Some(value) if at == items.len() => items.push(value.clone()),
                Some(value) => *items.get_mut(at).ok_or_else(gone)? = value.clone(),
                None if at < items.len() => {
                    items.remove(at);
                }
                None => return Err(gone()),
            }
        }
        _ => return Err(gone()),
    }
    Ok(())
}

/// How a file is laid out, so a rewrite looks like the original.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Style {
    /// What one level is indented by. Empty: the file is on one line.
    indent: String,
    /// Whether the file ends with a newline.
    newline: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self { indent: "  ".to_owned(), newline: true }
    }
}

impl Style {
    /// The layout of a file that is there.
    pub(crate) fn of(bytes: &[u8]) -> Self {
        let text = String::from_utf8_lossy(bytes);
        if text.trim().is_empty() {
            return Self::default();
        }
        let indent =
            text.lines().skip(1).find(|line| !line.trim().is_empty()).map(|line| {
                line.chars().take_while(|c| matches!(c, ' ' | '\t')).collect::<String>()
            });
        Self {
            // One line holds it all, or the second line starts at the edge.
            indent: indent.unwrap_or_default(),
            newline: text.ends_with('\n'),
        }
    }

    /// A document as bytes in this layout.
    ///
    /// # Errors
    ///
    /// When the document cannot be written as JSON, which a parsed one always can.
    pub(crate) fn render(&self, doc: &Value) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        if self.indent.is_empty() {
            serde_json::to_writer(&mut bytes, doc).map_err(|e| e.to_string())?;
        } else {
            let format = PrettyFormatter::with_indent(self.indent.as_bytes());
            let mut to = serde_json::Serializer::with_formatter(&mut bytes, format);
            doc.serialize(&mut to).map_err(|e| e.to_string())?;
        }
        if self.newline {
            bytes.push(b'\n');
        }
        Ok(bytes)
    }
}

/// Puts `contents` where `path` is: written to a temporary file in the same
/// folder and renamed into place, with the mode the file had. A file that
/// is there is first copied to a backup beside it, whose path is returned.
/// A link is followed, so the file it leads to is the one replaced.
///
/// `seen` is what the file held when the new contents were worked out
/// (`None`: there was no file). It is read again at the start and once
/// more just before the rename, and when it holds anything else nothing is
/// replaced: somebody else wrote it in between, and their change stays.
///
/// # Errors
///
/// A sentence when a folder cannot be made, a file cannot be written, or
/// the file is no longer what was seen.
pub(crate) fn replace(
    path: &Path,
    contents: &[u8],
    seen: Option<&[u8]>,
    stamp: u64,
    backup: bool,
) -> Result<Option<PathBuf>, String> {
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let said =
        |what: &str, at: &Path, e: std::io::Error| format!("cannot {what} {}: {e}", at.display());
    let dir = target.parent().ok_or_else(|| format!("{} has no folder", target.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| said("make", dir, e))?;
    let name = target.file_name().ok_or_else(|| format!("{} has no name", target.display()))?;
    let old = std::fs::metadata(&target).ok();
    let mode = old.as_ref().map(mode_of);
    let moved = || {
        format!(
            "{} was changed by something else just now, so it is left alone. Make a new plan.",
            target.display()
        )
    };
    let unchanged = || match std::fs::read(&target) {
        Ok(now) => Ok(seen == Some(now.as_slice())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(seen.is_none()),
        Err(e) => Err(said("read", &target, e)),
    };
    if !unchanged()? {
        return Err(moved());
    }

    let kept = if let (Some(_), true) = (&old, backup) {
        let was = seen.unwrap_or_default();
        let copy = (0..100_u32)
            .map(|n| {
                let mut name = name.to_os_string();
                name.push(if n == 0 {
                    format!(".bak-{stamp}")
                } else {
                    format!(".bak-{stamp}-{n}")
                });
                dir.join(name)
            })
            .find(|candidate| !candidate.exists())
            .ok_or_else(|| format!("too many backups beside {}", target.display()))?;
        write_new(&copy, was, mode).map_err(|e| said("write", &copy, e))?;
        Some(copy)
    } else {
        None
    };

    let mut temp = name.to_os_string();
    temp.push(format!(".tmp.{}", std::process::id()));
    let temp = dir.join(temp);
    // A stale one from a run that died is ours to take away.
    let _ = std::fs::remove_file(&temp);
    // The last look: what is renamed over is what the contents were made from.
    let written = write_new(&temp, contents, mode)
        .map_err(|e| said("write", &target, e))
        .and_then(|()| if unchanged()? { Ok(()) } else { Err(moved()) })
        .and_then(|()| std::fs::rename(&temp, &target).map_err(|e| said("write", &target, e)));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
        // A backup of a file that was not replaced after all is only clutter.
        if let Some(copy) = &kept {
            let _ = std::fs::remove_file(copy);
        }
    }
    written?;
    // The rename is on disk once its folder is.
    if let Ok(folder) = std::fs::File::open(dir) {
        let _ = folder.sync_all();
    }
    Ok(kept)
}

/// A new file with these contents, born with `mode` when one is given.
fn write_new(path: &Path, contents: &[u8], mode: Option<u32>) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = mode;
    let mut file = options.open(path)?;
    file.write_all(contents)?;
    file.sync_all()
}

/// The permission bits of a file.
fn mode_of(meta: &std::fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        meta.permissions().mode() & 0o7777
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        0o644
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn done(doc: &Value, op: &Op) -> Value {
        let mut doc = Some(doc.clone());
        carry_out(&mut doc, op).unwrap();
        doc.unwrap()
    }

    #[test]
    fn a_pointer_escapes_what_a_key_may_hold() {
        assert_eq!(pointer(&["enabledPlugins", "a/b~c@m"]), "/enabledPlugins/a~1b~0c@m");
        assert_eq!(parts("/enabledPlugins/a~1b~0c@m"), ["enabledPlugins", "a/b~c@m"]);
        assert_eq!(pointer(&[]), "");
        assert_eq!(parts(""), Vec::<String>::new());
    }

    #[test]
    fn setting_a_value_changes_one_place_and_keeps_the_order() {
        let doc = json!({"z": 1, "enabledPlugins": {"b@m": true, "a@m": false}, "a": 2});
        let op = set(Some(&doc), &["enabledPlugins", "b@m"], json!(false)).unwrap();
        assert_eq!(op.pointer, "/enabledPlugins/b@m");
        assert_eq!((op.before.clone(), op.after.clone()), (Some(json!(true)), Some(json!(false))));
        let after = done(&doc, &op);
        assert_eq!(
            serde_json::to_string(&after).unwrap(),
            r#"{"z":1,"enabledPlugins":{"b@m":false,"a@m":false},"a":2}"#
        );
        // What is so already is no change.
        assert_eq!(set(Some(&doc), &["enabledPlugins", "a@m"], json!(false)), None);
        // A new key goes last.
        let op = set(Some(&doc), &["enabledPlugins", "c@m"], json!(true)).unwrap();
        assert_eq!(op.before, None);
        assert_eq!(
            serde_json::to_string(&done(&doc, &op)).unwrap(),
            r#"{"z":1,"enabledPlugins":{"b@m":true,"a@m":false,"c@m":true},"a":2}"#
        );
    }

    #[test]
    fn a_missing_way_is_planned_at_its_first_missing_key() {
        let doc = json!({"model": "x"});
        let op =
            set(Some(&doc), &["projects", "/repo", "disabledMcpServers"], json!(["a"])).unwrap();
        assert_eq!(op.pointer, "/projects");
        assert_eq!(op.after, Some(json!({"/repo": {"disabledMcpServers": ["a"]}})));
        assert_eq!(
            done(&doc, &op),
            json!({"model": "x", "projects": {"/repo": {"disabledMcpServers": ["a"]}}})
        );
        // No file: the whole document is the change.
        let op = set(None, &["enabledPlugins", "a@m"], json!(true)).unwrap();
        assert_eq!(op.pointer, "");
        let mut none = None;
        carry_out(&mut none, &op).unwrap();
        assert_eq!(none, Some(json!({"enabledPlugins": {"a@m": true}})));
    }

    #[test]
    fn a_list_gains_and_loses_one_name() {
        let doc = json!({"disabledMcpjsonServers": ["a", "b"]});
        assert_eq!(push(Some(&doc), &["disabledMcpjsonServers"], "a"), None);
        let op = push(Some(&doc), &["disabledMcpjsonServers"], "c").unwrap();
        assert_eq!(op.pointer, "/disabledMcpjsonServers/2");
        assert_eq!(done(&doc, &op), json!({"disabledMcpjsonServers": ["a", "b", "c"]}));
        let op = push(Some(&doc), &["enabledMcpjsonServers"], "c").unwrap();
        assert_eq!(done(&doc, &op)["enabledMcpjsonServers"], json!(["c"]));
        let op = pull(Some(&doc), &["disabledMcpjsonServers"], "a").unwrap();
        assert_eq!(op.pointer, "/disabledMcpjsonServers/0");
        assert_eq!(done(&doc, &op), json!({"disabledMcpjsonServers": ["b"]}));
        assert_eq!(pull(Some(&doc), &["disabledMcpjsonServers"], "z"), None);
        assert_eq!(pull(Some(&doc), &["nope"], "a"), None);
    }

    #[test]
    fn removing_takes_one_place_out_and_shows_what_was_there_masked() {
        let doc = json!({"a": {"env": {"API_TOKEN": "s3cret"}}, "b": [1, 2], "x": 1});
        let op = remove(Some(&doc), &["b", "0"]).unwrap();
        assert_eq!((op.pointer.as_str(), &op.before), ("/b/0", &Some(json!(1))));
        assert_eq!(done(&doc, &op)["b"], json!([2]));
        let op = remove(Some(&doc), &["a"]).unwrap();
        assert!(!format!("{op:?}").contains("s3cret"), "{op:?}");
        assert_eq!(done(&doc, &op), json!({"b": [1, 2], "x": 1}));
        assert_eq!(remove(Some(&doc), &["nope"]), None);
        assert_eq!(remove(None, &["a"]), None);
    }

    #[test]
    fn a_change_whose_place_has_gone_is_refused() {
        let mut doc = Some(json!({"a": [1]}));
        let op = Op { pointer: "/a/3".to_owned(), before: None, after: None };
        assert_eq!(carry_out(&mut doc, &op), Err("/a/3 is no longer there".to_owned()));
        let op = Op { pointer: "/b/c".to_owned(), before: None, after: Some(json!(1)) };
        assert!(carry_out(&mut doc, &op).is_err());
        let op = Op { pointer: "/z".to_owned(), before: None, after: None };
        assert!(carry_out(&mut doc, &op).is_err());
    }

    #[test]
    fn a_change_never_shows_a_secret_it_carries() {
        let doc = json!({"statusLine": {"command": "TOKEN=hunter2 old"}});
        let op = set(Some(&doc), &["statusLine", "command"], json!("API_KEY=hunter3 new")).unwrap();
        let shown = format!("{op:?}") + &serde_json::to_string(&op).unwrap();
        assert!(!shown.contains("hunter"), "{shown}");
        // What is written is the real thing.
        assert_eq!(done(&doc, &op)["statusLine"]["command"], "API_KEY=hunter3 new");
    }

    #[test]
    fn a_rewrite_looks_like_the_file_it_replaces() {
        let doc = json!({"a": {"b": 1}});
        for text in [
            "{\n    \"a\": {\n        \"b\": 1\n    }\n}\n",
            "{\n\t\"a\": {\n\t\t\"b\": 1\n\t}\n}",
            "{\"a\":{\"b\":1}}",
        ] {
            assert_eq!(
                Style::of(text.as_bytes()).render(&doc).unwrap(),
                text.as_bytes(),
                "{text:?}"
            );
        }
        // A new file is two spaces and a newline.
        assert_eq!(
            Style::default().render(&doc).unwrap(),
            b"{\n  \"a\": {\n    \"b\": 1\n  }\n}\n"
        );
        assert_eq!(Style::of(b"  \n"), Style::default());
    }

    #[cfg(unix)]
    #[test]
    fn a_file_is_replaced_whole_with_its_mode_and_a_backup_beside_it() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let backup = replace(&path, b"new", Some(b"old"), 42, true).unwrap().unwrap();
        assert_eq!(backup, dir.path().canonicalize().unwrap().join("settings.json.bak-42"));
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "old");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        for file in [&path, &backup] {
            assert_eq!(std::fs::metadata(file).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // A second backup in the same second does not overwrite the first.
        let second = replace(&path, b"newer", Some(b"new"), 42, true).unwrap().unwrap();
        assert!(second.ends_with("settings.json.bak-42-1"));
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "old");
        // Nothing is left behind.
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|name| !name.contains(".tmp.")), "{names:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_new_file_gets_its_folder_and_a_link_is_followed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("repo/.claude/settings.local.json");
        assert_eq!(replace(&path, b"{}", None, 1, true).unwrap(), None, "nothing to back up");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
        let real = dir.path().join("dotfiles.json");
        std::fs::write(&real, "{}").unwrap();
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        replace(&link, b"{\"a\":1}", Some(b"{}"), 1, false).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "{\"a\":1}");
    }

    #[test]
    fn a_file_somebody_else_wrote_in_between_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, "theirs").unwrap();
        let why = replace(&path, b"mine", Some(b"what I read"), 7, true).unwrap_err();
        assert!(why.contains("left alone"), "{why}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "theirs");
        // A file that appeared where none was seen is somebody's too.
        assert!(replace(&path, b"mine", None, 7, true).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "theirs");
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["settings.json"], "no backup and no temporary file is left");
    }

    #[test]
    fn a_diff_names_only_the_keys_that_differ() {
        let before = json!({
            "model": "x",
            "statusLine": {"type": "command", "command": "garnish", "padding": 1},
            "hooks": {"Stop": [1], "Other": [2]},
            "gone": true
        });
        let after = json!({
            "model": "x",
            "statusLine": {"type": "command", "command": "stockpot line", "padding": 1},
            "hooks": {"Other": [2], "SessionEnd": [3]},
            "new": {"a": 1}
        });
        let ops = diff(Some(&before), &after);
        let places: Vec<&str> = ops.iter().map(|op| op.pointer.as_str()).collect();
        assert_eq!(
            places,
            ["/statusLine/command", "/hooks/Stop", "/hooks/SessionEnd", "/gone", "/new"]
        );
        let mut doc = Some(before);
        for op in &ops {
            carry_out(&mut doc, op).unwrap();
        }
        assert_eq!(doc.unwrap(), after);
        assert_eq!(diff(Some(&after), &after), Vec::<Op>::new());
        // No file: the whole document is the change.
        let whole = diff(None, &after);
        assert_eq!((whole.len(), whole[0].pointer.as_str()), (1, ""));
    }
}
