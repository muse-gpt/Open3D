//! A0 architecture boundary lint for Open3D domain crates (54 · A0).
//!
//! Neutral revisions, history, snapshots, patch contributions, impact sets and
//! observation tickets belong to `media-semantics`. Open3D may keep the frozen
//! legacy session/patch types listed below until A7 migrates them; it must not
//! grow a second family.

use std::fs;
use std::path::{Path, PathBuf};

const FORBIDDEN_TYPE_WORDS: &[&str] = &[
    "Revision",
    "History",
    "Snapshot",
    "Patch",
    "PatchContribution",
    "ChangeSet",
    "ImpactSet",
    "ObservationTicket",
    "RunState",
    "Evolution",
];

/// Frozen legacy types: file stem -> allowed type names (see 54A §5).
const FROZEN_ALLOW: &[(&str, &[&str])] = &[
    (
        "session",
        &["Snapshot", "SessionState", "SessionCommit", "DocumentSession"],
    ),
    (
        "style",
        &["MaterialStylePatch", "TextureBindingPatch", "OutlinePatch"],
    ),
    ("face_control", &["FaceControlPatch"]),
];

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

fn type_name(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    let rest = trimmed
        .strip_prefix("pub(crate) ")
        .or_else(|| trimmed.strip_prefix("pub "))
        .unwrap_or(trimmed);
    let rest = rest.strip_prefix("struct ").or_else(|| rest.strip_prefix("enum "))?;
    let name: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if name.is_empty() { None } else { Some(name) }
}

fn allowed(file_stem: &str, name: &str) -> bool {
    FROZEN_ALLOW
        .iter()
        .any(|(stem, names)| *stem == file_stem && names.contains(&name))
}

#[test]
fn open3d_domains_have_no_second_semantics_family() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .to_path_buf();
    let mut files = Vec::new();
    for crate_name in ["open3d-document", "open3d-modeling", "open3d-viewport"] {
        let src = crates.join(crate_name).join("src");
        if src.is_dir() {
            collect_rs(&src, &mut files);
        }
    }
    assert!(!files.is_empty(), "no Open3D crate sources found under {}", crates.display());

    let mut violations = Vec::new();
    for file in &files {
        let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let text = fs::read_to_string(file).expect("read crate source");
        // Skip inline test modules: they may name helpers freely.
        let code_text = text.split("#[cfg(test)]").next().unwrap_or("");
        for (index, line) in code_text.lines().enumerate() {
            if let Some(name) = type_name(line) {
                let forbidden = FORBIDDEN_TYPE_WORDS.iter().any(|word| name.contains(word));
                if forbidden && !allowed(stem, &name) {
                    violations.push(format!(
                        "{}:{}: type {name} is not in the A0 frozen allowlist",
                        file.display(),
                        index + 1
                    ));
                }
            }
            let code = line.split("//").next().unwrap_or("");
            let idents: Vec<&str> = code
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .filter(|part| !part.is_empty())
                .collect();
            let second_family = idents
                .iter()
                .any(|ident| matches!(*ident, "revision_log" | "change_set" | "observation_ticket"));
            let stray_history = stem != "session" && idents.iter().any(|ident| *ident == "history");
            if second_family || stray_history {
                violations.push(format!("{}:{}: {}", file.display(), index + 1, line.trim()));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "Open3D 领域 crate 出现第二套修订/历史/快照/Patch/票据语义（应归 media.semantics）:\n{}",
        violations.join("\n")
    );
}