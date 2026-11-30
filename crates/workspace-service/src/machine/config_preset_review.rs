//! Review of a changed built-in default preset against the owner's own files.
//!
//! A new package may ship a different `policy/model-settings-default.json`. The
//! owner's `routing.json` and `defaults.json` are never overwritten for that
//! reason. Instead the preset is compared with the two files field by field and
//! the owner chooses which differences to take. The revision of the shipped
//! preset the owner last decided about is kept in `preset-review.json` beside
//! the settings files.
use super::{preset, *};

#[cfg(test)]
#[path = "config_preset_review_tests.rs"]
mod tests;

const RECORD: &str = "preset-review.json";
/// Bound the review within the shared settings reply and the apply request.
const MAX_ENTRIES: usize = 200;
const REVIEW_BYTES: usize = FRAME_BUDGET / 8;

struct Entry {
    file: usize,
    path: Vec<String>,
    shipped: Value,
    yours: Option<Value>,
}
impl Entry {
    fn id(&self) -> String {
        let escaped: Vec<String> = self
            .path
            .iter()
            .map(|k| k.replace('~', "~0").replace('/', "~1"))
            .collect();
        format!("{}:/{}", preset::NAMES[self.file], escaped.join("/"))
    }
}

fn invalid_preset() -> Refused {
    refuse(
        "invalid_default_preset",
        "The bundled preset failed validation; nothing was replaced.",
    )
}
fn parse(bytes: &[u8]) -> Result<Value> {
    serde_json::from_slice(bytes).map_err(|_| invalid_preset())
}
fn shipped_revision(payloads: [&[u8]; 2]) -> String {
    let joined: Vec<u8> = payloads.iter().flat_map(|p| p.iter().copied()).collect();
    write::token(Some(&joined))
}
/// The revision of the shipped preset the owner last reviewed, if any.
fn recorded(folder: &Path) -> Result<Option<Value>> {
    Ok(reader::read_plain(&folder.join(RECORD), true)?
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()))
}
/// Both owner files as objects, or `None` when one is absent or unreadable:
/// an absent file is the Apply preset action's job, never a review.
fn user_documents(bytes: &[Option<Vec<u8>>; 4]) -> Option<[Value; 2]> {
    let read = |i: usize| {
        bytes[i]
            .as_deref()
            .and_then(|b| serde_json::from_slice::<Value>(b).ok())
            .filter(Value::is_object)
    };
    Some([read(0)?, read(1)?])
}

fn walk(shipped: &Value, yours: Option<&Value>, file: usize, path: &mut Vec<String>, out: &mut Vec<Entry>) {
    if yours == Some(shipped) {
        return;
    }
    if let (Value::Object(s), Some(Value::Object(u))) = (shipped, yours) {
        for (key, value) in s {
            path.push(key.clone());
            walk(value, u.get(key), file, path, out);
            path.pop();
        }
        return;
    }
    // Arrays are compared whole: a list is one setting, not many.
    out.push(Entry {
        file,
        path: path.clone(),
        shipped: shipped.clone(),
        yours: yours.cloned(),
    });
}
/// Every field of the shipped preset the owner's file lacks or sets differently.
/// Fields only the owner has are theirs and are never listed.
fn differences(shipped: &[Value; 2], yours: &[Value; 2]) -> Vec<Entry> {
    let mut out = vec![];
    for file in 0..2 {
        walk(&shipped[file], Some(&yours[file]), file, &mut vec![], &mut out);
    }
    out
}
fn exact_entries(all: &[Entry]) -> Option<Vec<Value>> {
    if all.len() > MAX_ENTRIES {
        return None;
    }
    let mut remaining = REVIEW_BYTES;
    let mut entries = Vec::with_capacity(all.len());
    for entry in all {
        let value = json!({"id":entry.id(),"file":preset::FILES[entry.file],
            "path":entry.path.join(" › "),"kind":if entry.yours.is_some() {"changed"} else {"added"},
            "yours":entry.yours.as_ref().map(Value::to_string),"shipped":entry.shipped.to_string(),
            "truncated":false});
        // Count the JSON representation, including any additional escaping and framing.
        remaining = remaining.checked_sub(value.to_string().len() + 2)?;
        entries.push(value);
    }
    Some(entries)
}

/// `config.read`'s `presetReview`. Never fails the settings read.
pub(super) fn view(config: &crate::Config) -> Value {
    review(config).unwrap_or_else(|_| {
        json!({"state":"none","entries":[],"total":0,
            "problem":"The default preset could not be compared with your settings. Nothing was changed."})
    })
}
fn review(config: &crate::Config) -> Result<Value> {
    review_with_payloads(config, &preset::payloads()?)
}
fn review_with_payloads(config: &crate::Config, payloads: &[Vec<u8>; 2]) -> Result<Value> {
    let folder = reader::owner_folder(config)?;
    let (bytes, _) = preset::snapshot(&folder)?;
    let shipped = shipped_revision([&payloads[0], &payloads[1]]);
    let revisions = json!({"routing":write::token(bytes[0].as_deref()),"user_defaults":write::token(bytes[1].as_deref())});
    let Some(yours) = user_documents(&bytes) else {
        return Ok(json!({"state":"none","shippedRevision":shipped,"revisions":revisions,"entries":[],"total":0}));
    };
    let shipped_docs = [parse(&payloads[0])?, parse(&payloads[1])?];
    let all = differences(&shipped_docs, &yours);
    let history = recorded(&folder)?.unwrap_or(Value::Null);
    let reviewed = history["reviewed"].as_str();
    let baseline = history["baseline"].as_str().or(reviewed);
    let state = if all.is_empty() {
        "none"
    } else if reviewed == Some(shipped.as_str()) {
        "reviewed"
    } else if baseline.is_some_and(|prior| prior != shipped) {
        "review"
    } else {
        "comparison"
    };
    let Some(entries) = exact_entries(&all) else {
        return Ok(json!({"state":"none","shippedRevision":shipped,"revisions":revisions,
            "entries":[],"total":all.len(),
            "problem":"The exact preset differences are too large to display. Nothing was changed."}));
    };
    Ok(json!({"state":state,"shippedRevision":shipped,"revisions":revisions,"entries":entries,"total":all.len()}))
}

fn get<'a>(node: &'a write::Ordered, path: &[String]) -> Option<&'a write::Ordered> {
    let mut current = node;
    for key in path {
        let write::Ordered::Object(members) = current else {
            return None;
        };
        current = &members.iter().find(|(k, _)| k == key)?.1;
    }
    Some(current)
}
fn put(node: &mut write::Ordered, path: &[String], value: write::Ordered) -> Result<()> {
    let write::Ordered::Object(members) = node else {
        return Err(refuse(
            "preset_difference_invalid",
            "A setting sits where the preset expects a group; nothing was changed.",
        ));
    };
    let Some((first, rest)) = path.split_first() else {
        return Err(invalid_preset());
    };
    match members.iter().position(|(k, _)| k == first) {
        Some(i) if rest.is_empty() => members[i].1 = value,
        Some(i) => put(&mut members[i].1, rest, value)?,
        None if rest.is_empty() => members.push((first.clone(), value)),
        None => {
            let mut child = write::Ordered::Object(vec![]);
            put(&mut child, rest, value)?;
            members.push((first.clone(), child));
        }
    }
    Ok(())
}
fn record_body(shipped: &str, reviewed: bool) -> Vec<u8> {
    let mut body = serde_json::to_vec_pretty(&json!({
        "baseline": shipped,
        "reviewed": reviewed.then_some(shipped)
    })).unwrap();
    body.push(b'\n');
    body
}

fn record(folder: &Path, shipped: &str, reviewed: bool) -> Result<()> {
    write::replace(&folder.join(RECORD), &record_body(shipped, reviewed))
}

pub(super) fn baseline_body(payloads: [&[u8]; 2]) -> Vec<u8> {
    record_body(&shipped_revision(payloads), false)
}

/// Called under the owner lock after creating or resetting the preset pair.
pub(super) fn record_baseline(folder: &Path, payloads: [&[u8]; 2]) -> Result<()> {
    write::replace(&folder.join(RECORD), &baseline_body(payloads)).map_err(|_| refuse(
        "machine_outcome_unknown",
        "Preset files were written, but the baseline could not be recorded. Inspect settings before retrying.",
    ))
}

fn check_review(params: &Value, before: &[Option<Vec<u8>>; 4], payloads: &[Vec<u8>; 2]) -> Result<String> {
    let expected = |value: &Value| value.as_str().map(str::to_owned).ok_or_else(|| refuse(
        "invalid_expected_revision",
        "Read the preset differences before taking or dismissing them.",
    ));
    let shipped = shipped_revision([&payloads[0], &payloads[1]]);
    write::check("shipped_preset", &expected(&params["shippedRevision"])?, &shipped)?;
    for (i, surface) in ["routing", "user_defaults"].into_iter().enumerate() {
        let revision = expected(&params["revisions"][surface])?;
        write::check(surface, &revision, &write::token(before[i].as_deref()))?;
    }
    Ok(shipped)
}

/// Dismiss only the exact, complete comparison shown to the owner.
pub(super) fn dismiss(config: &crate::Config, params: &Value) -> Result<Value> {
    let folder = reader::owner_folder(config)?;
    let _lock = write::owner_lock(&folder)?;
    let (before, _) = preset::snapshot(&folder)?;
    let payloads = preset::payloads()?;
    let shipped = check_review(params, &before, &payloads)?;
    let all = comparable_entries(&before, &payloads)?;
    if !all.is_empty() {
        record(&folder, &shipped, true)?;
    }
    Ok(json!({"reviewed":shipped}))
}

/// Take the chosen differences from the shipped preset into the owner's files.
pub(super) fn apply(config: &crate::Config, params: &Value) -> Result<Value> {
    apply_with(config, params, preset::stamp, write::replace)
}
fn apply_with(
    config: &crate::Config,
    params: &Value,
    stamp: impl FnOnce() -> Result<String>,
    persist: impl FnMut(&Path, &[u8]) -> Result<()>,
) -> Result<Value> {
    let ids: Vec<&str> = params["ids"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if ids.is_empty()
        || ids.len() > MAX_ENTRIES
        || ids.len() != params["ids"].as_array().map_or(0, Vec::len)
    {
        return Err(refuse(
            "invalid_preset_selection",
            "Choose at least one difference to take from the default preset.",
        ));
    }
    let folder = reader::owner_folder(config)?;
    let _lock = write::owner_lock(&folder)?;
    let (before, _) = preset::snapshot(&folder)?;
    let payloads = preset::payloads()?;
    let shipped_revision = check_review(params, &before, &payloads)?;
    let all = comparable_entries(&before, &payloads)?;
    persist_selection(&folder, before, payloads, all, &shipped_revision, &ids, stamp, persist)
}

fn comparable_entries(before: &[Option<Vec<u8>>; 4], payloads: &[Vec<u8>; 2]) -> Result<Vec<Entry>> {
    let Some(yours) = user_documents(before) else {
        return Err(refuse(
            "preset_files_unavailable",
            "routing.json and defaults.json must both exist and be readable. Nothing was changed.",
        ));
    };
    let shipped_docs = [parse(&payloads[0])?, parse(&payloads[1])?];
    let all = differences(&shipped_docs, &yours);
    if exact_entries(&all).is_none() {
        return Err(refuse(
            "preset_review_too_large",
            "The exact preset differences are too large to display. Nothing was changed.",
        ));
    }
    Ok(all)
}

fn persist_selection(
    folder: &Path,
    before: [Option<Vec<u8>>; 4],
    payloads: [Vec<u8>; 2],
    all: Vec<Entry>,
    shipped_revision: &str,
    ids: &[&str],
    stamp: impl FnOnce() -> Result<String>,
    mut persist: impl FnMut(&Path, &[u8]) -> Result<()>,
) -> Result<Value> {
    let chosen: Vec<&Entry> = all.iter().filter(|e| ids.contains(&e.id().as_str())).collect();
    let skipped: Vec<&str> = ids
        .iter()
        .copied()
        .filter(|id| !chosen.iter().any(|e| e.id() == *id))
        .collect();
    let mut bodies: [Option<Vec<u8>>; 2] = [None, None];
    for file in 0..2 {
        let mine: Vec<&&Entry> = chosen.iter().filter(|e| e.file == file).collect();
        if mine.is_empty() {
            continue;
        }
        let shipped: write::Ordered = serde_json::from_slice(&payloads[file]).map_err(|_| invalid_preset())?;
        let mut document: write::Ordered =
            serde_json::from_slice(before[file].as_deref().unwrap()).map_err(|_| invalid_preset())?;
        for entry in mine {
            let node = get(&shipped, &entry.path).ok_or_else(invalid_preset)?.clone();
            put(&mut document, &entry.path, node)?;
        }
        let mut body = document.pretty();
        body.push(b'\n');
        // A partial take must leave a file the loaders still accept, or one that
        // was no better before.
        let status = super::apply::existing_status;
        let after = status(file, &body);
        if after.as_deref() != Some("current") && after != status(file, before[file].as_deref().unwrap()) {
            return Err(refuse(
                "preset_difference_invalid",
                "Those differences would leave the settings invalid. Take related differences together. Nothing was changed.",
            ));
        }
        bodies[file] = Some(body);
    }
    let stamp = stamp()?;
    let mut backups = json!({});
    for file in 0..2 {
        if bodies[file].is_some() {
            let path = folder.join(format!("{}.cortex-backup-{stamp}", preset::FILES[file]));
            if path.symlink_metadata().is_ok() {
                return Err(refuse(
                    "unsafe_storage",
                    "A preset backup already exists; nothing was replaced.",
                ));
            }
            backups[preset::NAMES[file]] = json!(path);
        }
    }
    for file in 0..2 {
        if bodies[file].is_some() {
            persist(
                Path::new(backups[preset::NAMES[file]].as_str().unwrap()),
                before[file].as_deref().unwrap(),
            )?;
        }
    }
    let mut written: Vec<usize> = vec![];
    for file in 0..2 {
        let Some(body) = &bodies[file] else { continue };
        if let Err(error) = persist(&folder.join(preset::FILES[file]), body) {
            if error.code == "machine_outcome_unknown" {
                return Err(error);
            }
            for done in written.iter().rev() {
                if persist(&folder.join(preset::FILES[*done]), before[*done].as_deref().unwrap()).is_err() {
                    return Err(refuse(
                        "preset_rollback_failed",
                        "Taking the differences and rolling back both failed; restore the private backups.",
                    ));
                }
            }
            return Err(error);
        }
        written.push(file);
    }
    let applied = chosen.len();
    // Nothing left to decide: the shipped preset counts as reviewed.
    let remaining = all.len() - applied;
    if applied != 0 && remaining == 0 {
        record(folder, shipped_revision, true).map_err(|_| refuse(
            "machine_outcome_unknown",
            "Settings were written, but the preset review could not be recorded. Inspect settings before retrying.",
        ))?;
    }
    Ok(json!({"applied":applied,"skipped":skipped,"remaining":remaining,"backups":backups}))
}
