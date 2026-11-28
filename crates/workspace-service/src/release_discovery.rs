//! Bounded inventory of release-related inputs. None of these declarations is
//! trusted policy or evidence that a CI check ran.
use crate::native_project::{open_project_root, openat};
use cortex_core::{CoreError, CoreResult};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::Path,
};

const MAX_LISTING: usize = 256 * 1024;
const MAX_FILES: usize = 32;
const MAX_BYTES: usize = 32 * 1024;
const MAX_FACTS: usize = 24;
const MAX_OBSERVATION: usize = 64 * 1024;
const PATHS: &[&str] = &[
    "AGENTS.md",
    "README.md",
    "RELEASE.md",
    "RELEASING.md",
    "CONTRIBUTING.md",
    "docs",
    ".github/workflows",
    ".gitlab-ci.yml",
    "Jenkinsfile",
    ".circleci/config.yml",
];

#[derive(Clone, Copy)]
enum Source {
    Rules,
    Github,
    Unsupported(&'static str),
}

fn source(path: &str) -> Option<Source> {
    if path.is_empty()
        || path.len() > 240
        || !path.split('/').all(|part| {
            !part.is_empty()
                && !matches!(part, "." | "..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
    {
        return None;
    }
    if matches!(
        path,
        "AGENTS.md" | "README.md" | "RELEASE.md" | "RELEASING.md" | "CONTRIBUTING.md"
    ) || (path.starts_with("docs/")
        && path.ends_with(".md")
        && path.split('/').all(|part| !part.starts_with('.'))
        && path.split('/').any(|part| {
            ["releas", "packag", "verif"]
                .iter()
                .any(|p| part.starts_with(p))
        }))
    {
        return Some(Source::Rules);
    }
    if let Some(name) = path.strip_prefix(".github/workflows/") {
        return (!name.starts_with('.')
            && !name.contains('/')
            && (name.ends_with(".yml") || name.ends_with(".yaml")))
        .then_some(Source::Github);
    }
    match path {
        ".gitlab-ci.yml" => Some(Source::Unsupported("gitlab")),
        "Jenkinsfile" => Some(Source::Unsupported("jenkins")),
        ".circleci/config.yml" => Some(Source::Unsupported("circleci")),
        _ => None,
    }
}

/// Open the exact confined inode once. Symlinks, mounts, hardlinks and special
/// files cannot supply policy context, including after Git listed the path.
fn read(root: &File, path: &str) -> CoreResult<String> {
    let descriptor = openat(root, path, libc::O_PATH)?;
    let before = descriptor.metadata()?;
    if !before.is_file() || before.nlink() != 1 || before.len() > MAX_BYTES as u64 {
        return Err(CoreError::Refused("release_discovery_source_unavailable"));
    }
    let file = File::open(format!("/proc/self/fd/{}", descriptor.as_raw_fd()))?;
    let mut bytes = Vec::new();
    (&file).take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    if bytes.len() as u64 != before.len()
        || after.len() != before.len()
        || after.mtime() != before.mtime()
        || after.mtime_nsec() != before.mtime_nsec()
        || after.ctime() != before.ctime()
        || after.ctime_nsec() != before.ctime_nsec()
    {
        return Err(CoreError::Refused("release_discovery_source_changed"));
    }
    String::from_utf8(bytes).map_err(|_| CoreError::Refused("release_discovery_source_unavailable"))
}

fn rule_lines(body: &str) -> (Vec<Value>, bool) {
    let mut rows = Vec::new();
    let mut clipped = false;
    for (index, text) in body.lines().enumerate() {
        let line = text.to_ascii_lowercase();
        let subject = if line.contains("release") || line.contains("publish") {
            "release"
        } else if line.contains("verification") || line.contains("qualification") {
            "verification"
        } else if line.contains("package") || line.contains("artifact") {
            "artifact"
        } else {
            continue;
        };
        if rows.len() == MAX_FACTS {
            clipped = true;
            break;
        }
        rows.push(json!({"line":index + 1,"subject":subject}));
    }
    (rows, clipped)
}

fn simple_name(text: &str) -> Option<&str> {
    let text = text.trim();
    let text = text
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| text.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .unwrap_or(text);
    (!text.is_empty()
        && text.len() <= 96
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b)))
    .then_some(text)
}

fn property<'a>(body: &'a str, key: &str) -> Option<&'a str> {
    body.strip_prefix(key)?.strip_prefix(':').map(str::trim)
}

fn indentation(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// This is a deliberately narrow inventory, not a YAML evaluator. No
/// expressions, templates, reusable workflow expansion or command evaluation.
fn workflow(body: &str) -> (Vec<Value>, BTreeSet<&'static str>) {
    let mut limitations = BTreeSet::from(["static_workflow_inventory_only"]);
    let mut jobs = Vec::new();
    let lines: Vec<_> = body
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty() && !line.trim_start().starts_with('#'))
        .collect();
    let sections: Vec<_> = lines
        .iter()
        .enumerate()
        .filter(|(_, (_, line))| property(line, "jobs").is_some())
        .collect();
    let [(start, (_, declaration))] = sections.as_slice() else {
        limitations.insert("workflow_jobs_unobservable");
        return (jobs, limitations);
    };
    if property(declaration, "jobs") != Some("") || body.contains('\t') {
        limitations.insert("unsupported_workflow_syntax");
        return (jobs, limitations);
    }
    let children = &lines[start + 1..];
    let children = &children[..children
        .iter()
        .position(|(_, s)| indentation(s) == 0)
        .unwrap_or(children.len())];
    let Some((_, first)) = children.first() else {
        return (jobs, limitations);
    };
    let indent = indentation(first);
    let mut offset = 0;
    let mut ids = BTreeSet::new();
    while offset < children.len() {
        let (source_line, line) = children[offset];
        let end = offset
            + 1
            + children[offset + 1..]
                .iter()
                .take_while(|(_, s)| indentation(s) > indent)
                .count();
        let fields = &children[offset + 1..end];
        offset = end;
        let Some(id) = line
            .trim()
            .strip_suffix(':')
            .and_then(simple_name)
            .filter(|id| !id.contains(' ') && !id.contains('.'))
        else {
            limitations.insert("unsupported_job_syntax");
            continue;
        };
        if indentation(line) != indent || !ids.insert(id) {
            limitations.insert("ambiguous_job");
            return (Vec::new(), limitations);
        }
        if jobs.len() == MAX_FACTS {
            limitations.insert("workflow_fact_limit");
            break;
        }
        let field_indent = fields
            .iter()
            .map(|(_, s)| indentation(s))
            .min()
            .unwrap_or(indent + 1);
        let mut name = Some(id);
        let mut explicit_name = false;
        let mut dynamic = false;
        let mut artifacts = Vec::new();
        let mut steps = None;
        for (index, (_, field)) in fields
            .iter()
            .enumerate()
            .filter(|(_, (_, s))| indentation(s) == field_indent)
        {
            let field = field.trim();
            if let Some(value) = property(field, "name") {
                name = if explicit_name {
                    None
                } else {
                    simple_name(value)
                };
                explicit_name = true;
            }
            if property(field, "strategy").is_some() || property(field, "uses").is_some() {
                limitations.insert("dynamic_or_reusable_job");
                dynamic = true;
            }
            if property(field, "steps") == Some("") {
                steps = Some(index);
            } else if field.starts_with("- ") {
                limitations.insert("unsupported_step_indentation");
            }
        }
        if dynamic {
            name = None;
        }
        if name.is_none() {
            limitations.insert("job_display_name_unobservable");
        }
        if let Some(index) = steps {
            let rows = &fields[index + 1..];
            let rows = &rows[..rows
                .iter()
                .position(|(_, s)| indentation(s) <= field_indent)
                .unwrap_or(rows.len())];
            if let Some((_, first)) = rows.first() {
                let step_indent = indentation(first);
                let mut offset = 0;
                while offset < rows.len() {
                    let (line, first) = rows[offset];
                    let end = offset
                        + 1
                        + rows[offset + 1..]
                            .iter()
                            .take_while(|(_, s)| indentation(s) > step_indent)
                            .count();
                    let tail = &rows[offset + 1..end];
                    offset = end;
                    let Some(first) = first.trim().strip_prefix("- ") else {
                        continue;
                    };
                    let fields = tail
                        .iter()
                        .take_while(|(_, s)| indentation(s) >= step_indent + 2);
                    let upload = std::iter::once(first)
                        .chain(
                            fields
                                .filter(|(_, s)| indentation(s) == step_indent + 2)
                                .map(|(_, s)| s.trim()),
                        )
                        .filter_map(|s| property(s, "uses"))
                        .any(|value| value.starts_with("actions/upload-artifact@"));
                    if !upload {
                        continue;
                    }
                    // Only a direct, unique static with.name is reported.
                    let with: Vec<_> = tail
                        .iter()
                        .enumerate()
                        .filter(|(_, (_, s))| {
                            indentation(s) == step_indent + 2
                                && property(s.trim(), "with") == Some("")
                        })
                        .collect();
                    let [(with_index, _)] = with.as_slice() else {
                        limitations.insert("artifact_name_unobservable");
                        continue;
                    };
                    let options: Vec<_> = tail[with_index + 1..]
                        .iter()
                        .take_while(|(_, s)| indentation(s) > step_indent + 2)
                        .collect();
                    let option_indent = options
                        .iter()
                        .map(|(_, s)| indentation(s))
                        .min()
                        .unwrap_or(step_indent + 3);
                    let names: Vec<_> = options
                        .iter()
                        .filter(|(_, s)| indentation(s) == option_indent)
                        .filter_map(|(_, s)| property(s.trim(), "name"))
                        .collect();
                    let name = match names.as_slice() {
                        [value] => simple_name(value),
                        _ => None,
                    };
                    if let Some(value) = name.filter(|_| artifacts.len() < MAX_FACTS) {
                        artifacts.push(json!({"name":value,"line":line + 1}));
                    } else {
                        limitations.insert("artifact_name_unobservable");
                    }
                }
            }
        }
        jobs.push(json!({"id":id,"name":name,"line":source_line + 1,"artifacts":artifacts}));
    }
    (jobs, limitations)
}

pub(crate) async fn discover(root: &Path) -> CoreResult<Value> {
    let folder = open_project_root(root)?;
    let identity =
        crate::native_effects::git_with_limit(root, &["rev-parse", "--show-toplevel"], 8192)
            .await?;
    if identity.strip_suffix(b"\n") != Some(root.as_os_str().as_encoded_bytes()) {
        return Err(CoreError::Refused("release_discovery_requires_git_root"));
    }
    let mut args = vec!["ls-files", "--cached", "--stage", "-z", "--"];
    args.extend_from_slice(PATHS);
    let listing = crate::native_effects::git_with_limit(root, &args, MAX_LISTING).await?;
    let mut candidates = BTreeMap::new();
    let mut incomplete = false;
    for row in listing.split(|b| *b == 0).filter(|row| !row.is_empty()) {
        let Ok(row) = std::str::from_utf8(row) else {
            incomplete = true;
            continue;
        };
        let Some((meta, path)) = row.split_once('\t') else {
            continue;
        };
        let Some(kind) = source(path) else { continue };
        let mut meta = meta.split_ascii_whitespace();
        let regular = matches!(meta.next(), Some("100644" | "100755"))
            && meta.next().is_some()
            && meta.next() == Some("0")
            && meta.next().is_none();
        candidates
            .entry(path)
            .and_modify(|entry: &mut (Source, bool)| entry.1 = false)
            .or_insert((kind, regular));
    }
    let mut rules = Vec::new();
    let mut workflows = Vec::new();
    let mut unavailable = Vec::new();
    let mut unsupported = Vec::new();
    incomplete |= candidates.len() > MAX_FILES;
    let mut remaining = MAX_OBSERVATION - 16 * 1024;
    for (path, (kind, regular)) in candidates.into_iter().take(MAX_FILES) {
        if let Source::Unsupported(provider) = kind {
            unsupported.push(json!({"path":path,"provider":provider}));
            incomplete = true;
            continue;
        }
        let Some(body) = regular.then(|| read(&folder, path)).and_then(Result::ok) else {
            unavailable.push(path);
            incomplete = true;
            continue;
        };
        let sha256 = format!("{:x}", Sha256::digest(body.as_bytes()));
        match kind {
            Source::Rules => {
                let (lines, clipped) = rule_lines(&body);
                incomplete |= clipped;
                push_fact(
                    &mut rules,
                    json!({"path":path,"sha256":sha256,"lines":lines,"clipped":clipped}),
                    &mut remaining,
                    &mut incomplete,
                )?;
            }
            Source::Github => {
                let (jobs, limitations) = workflow(&body);
                incomplete |= limitations.len() > 1;
                push_fact(
                    &mut workflows,
                    json!({"path":path,"sha256":sha256,"provider":"github_actions","jobs":jobs,"limitations":limitations}),
                    &mut remaining,
                    &mut incomplete,
                )?;
            }
            Source::Unsupported(_) => unreachable!(),
        }
    }
    let original = folder.metadata()?;
    let current = open_project_root(root)?.metadata()?;
    if (original.dev(), original.ino()) != (current.dev(), current.ino()) {
        return Err(CoreError::Refused("release_discovery_source_changed"));
    }
    let snapshot = json!({"rules":rules,"workflows":workflows,"unsupported":unsupported,"unavailable":unavailable,"incomplete":incomplete});
    let fingerprint = format!("{:x}", Sha256::digest(serde_json::to_vec(&snapshot)?));
    Ok(
        json!({"observation":snapshot,"discoveryFingerprint":fingerprint,"authority":"unapproved_suggestion"}),
    )
}

fn push_fact(
    rows: &mut Vec<Value>,
    row: Value,
    remaining: &mut usize,
    incomplete: &mut bool,
) -> CoreResult<()> {
    let size = serde_json::to_vec(&row)?.len() + 1;
    if size > *remaining {
        *incomplete = true;
    } else {
        *remaining -= size;
        rows.push(row);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink, process::Command};

    #[test]
    fn reports_only_direct_static_job_and_artifact_names() {
        let (jobs, limits) = workflow("name: Release\njobs:\n  publish:\n    name: Publish package\n    steps:\n      - run: |\n          uses: actions/upload-artifact@v4\n      - uses: actions/upload-artifact@v4\n        with:\n          name: release-linux\n          path: dist/*\n  matrix:\n    strategy:\n      matrix:\n        os: [ubuntu]\n    name: package ${{ matrix.os }}\n");
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0]["name"], "Publish package");
        assert_eq!(
            jobs[0]["artifacts"],
            json!([{"name":"release-linux","line":8}])
        );
        assert_eq!(jobs[1]["name"], Value::Null);
        assert!(limits.contains("dynamic_or_reusable_job"));
        let (dup, limits) = workflow("jobs:\n  build:\n    name: A\n  build:\n    name: B\n");
        assert!(dup.is_empty());
        assert!(limits.contains("ambiguous_job"));
    }

    struct Fixture(std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn reads_only_tracked_confined_files_without_executing_workflow() {
        let fixture = Fixture(std::env::temp_dir().canonicalize().unwrap().join(format!(
            "cortex-release-discovery-{}",
            crate::identity().unwrap()
        )));
        let root = &fixture.0;
        fs::create_dir(root).unwrap();
        let git = |args: &[&str]| {
            assert!(Command::new("/usr/bin/git")
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .current_dir(root)
                .args(args)
                .status()
                .unwrap()
                .success())
        };
        git(&["init", "-q"]);
        fs::create_dir_all(root.join(".github/workflows")).unwrap();
        fs::write(
            root.join("README.md"),
            "## Release\nPublish this package after checks\n",
        )
        .unwrap();
        fs::write(root.join("RELEASE.md"), "unused\n").unwrap();
        fs::write(root.join("RELEASING.md"), "untracked\n").unwrap();
        fs::write(root.join(".gitlab-ci.yml"), "test\n").unwrap();
        fs::write(
            root.join(".github/workflows/release.yml"),
            "jobs:\n  build:\n    steps:\n      - run: touch forbidden\n",
        )
        .unwrap();
        git(&[
            "add",
            "README.md",
            "RELEASE.md",
            ".github",
            ".gitlab-ci.yml",
        ]);
        fs::remove_file(root.join("RELEASE.md")).unwrap();
        symlink("README.md", root.join("RELEASE.md")).unwrap();
        let first = discover(root).await.unwrap();
        assert_eq!(first["authority"], "unapproved_suggestion");
        let observation = &first["observation"];
        assert_eq!(observation["rules"].as_array().unwrap().len(), 1);
        assert_eq!(observation["unavailable"], json!(["RELEASE.md"]));
        assert_eq!(observation["unsupported"][0]["provider"], "gitlab");
        assert_eq!(observation["workflows"][0]["jobs"][0]["id"], "build");
        assert_eq!(observation["incomplete"], true);
        assert!(!root.join("forbidden").exists());
        fs::write(root.join("README.md"), "## Updated release\n").unwrap();
        assert_ne!(
            first["discoveryFingerprint"],
            discover(root).await.unwrap()["discoveryFingerprint"]
        );
    }
}
