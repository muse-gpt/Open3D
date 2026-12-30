//! Bakes the source revision into the exported module.
//!
//! This lives in an export crate, so it only reads provenance: the revision and
//! dirty flag come from the checkout that contains this crate, and the geometry
//! pin is read from the workspace manifest. A packaged build without a checkout
//! reports `unknown` instead of inventing a value.

use std::path::{Path, PathBuf};
use std::process::Command;

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).current_dir(root).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn repository_root() -> Option<PathBuf> {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest
        .ancestors()
        .find(|dir| dir.join("Cargo.toml").is_file() && dir.join("Cargo.lock").is_file() && dir.join("projects").is_dir())
        .map(Path::to_path_buf)
}

fn geometry_revision(root: &Path) -> String {
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).unwrap_or_default();
    for line in manifest.lines() {
        if !line.trim_start().starts_with("geometry") {
            continue;
        }
        if let Some(rest) = line.split("rev = \"").nth(1) {
            return rest.split('"').next().unwrap_or("unknown").to_string();
        }
    }
    "unknown".to_string()
}

fn emit_git_watches(root: &Path) {
    let dot_git = root.join(".git");
    if dot_git.is_dir() {
        for name in ["HEAD", "index", "packed-refs", "MERGE_HEAD", "CHERRY_PICK_HEAD"] {
            let path = dot_git.join(name);
            if path.exists() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
        if let Ok(head) = std::fs::read_to_string(dot_git.join("HEAD")) {
            if let Some(reference) = head.trim().strip_prefix("ref: ") {
                let path = dot_git.join(reference);
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    } else if dot_git.is_file() {
        // Worktrees store a `gitdir:` pointer in .git; ask git for the common
        // metadata path so commits in the shared repository still trigger a build.
        if let Ok(git_dir) = Command::new("git")
            .args(["rev-parse", "--absolute-git-dir"])
            .current_dir(root)
            .output()
        {
            if git_dir.status.success() {
                let git_dir = PathBuf::from(String::from_utf8_lossy(&git_dir.stdout).trim());
                for name in ["HEAD", "index", "packed-refs"] {
                    let path = git_dir.join(name);
                    if path.exists() {
                        println!("cargo:rerun-if-changed={}", path.display());
                    }
                }
                if let Ok(head) = std::fs::read_to_string(git_dir.join("HEAD")) {
                    if let Some(reference) = head.trim().strip_prefix("ref: ") {
                        let path = git_dir.join(reference);
                        println!("cargo:rerun-if-changed={}", path.display());
                    }
                }
            }
        }
    }
}

fn emit_source_watches(root: &Path) {
    println!("cargo:rerun-if-changed={}", root.join("Cargo.toml").display());
    println!("cargo:rerun-if-changed={}", root.join("Cargo.lock").display());
    // Cargo resets its default package scan as soon as any rerun-if-changed is
    // emitted, so keep the Rust workspace and this crate's sources explicit.
    println!("cargo:rerun-if-changed={}", root.join("projects/open3d.rs").display());
    emit_git_watches(root);
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let Some(root) = repository_root() else {
        println!("cargo:rustc-env=OPEN3D_SOURCE_REV=unknown");
        println!("cargo:rustc-env=OPEN3D_SOURCE_DIRTY=false");
        println!("cargo:rustc-env=OPEN3D_GEOMETRY_REV=unknown");
        return;
    };
    emit_source_watches(&root);
    let revision = git(&root, &["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".to_string());
    let dirty = git(&root, &["status", "--porcelain"]).is_some_and(|status| !status.is_empty());
    let geometry = geometry_revision(&root);
    println!("cargo:rustc-env=OPEN3D_SOURCE_REV={revision}");
    println!("cargo:rustc-env=OPEN3D_SOURCE_DIRTY={dirty}");
    println!("cargo:rustc-env=OPEN3D_GEOMETRY_REV={geometry}");
}
