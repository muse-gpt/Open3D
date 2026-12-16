//! Bakes the source revision into the binary so a shipped `.node` can name the
//! commit it was built from. The revision is read from the checkout that
//! contains this crate; a packaged build without one reports `unknown` instead
//! of inventing a value.

use std::process::Command;

use serde_json::Value;

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).current_dir(env!("CARGO_MANIFEST_DIR")).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // The revision and the dependency set both change what this binary contains,
    // so a new commit or a bumped upstream pin must refresh the provenance.
    println!("cargo:rerun-if-changed=../../../../Cargo.toml");
    println!("cargo:rerun-if-changed=../../../../Cargo.lock");
    let revision = git(&["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".to_string());
    let dirty = git(&["status", "--porcelain"]).is_some_and(|status| !status.is_empty());
    let geometry_revision = geometry_provenance();
    println!("cargo:rustc-env=OPEN3D_SOURCE_REV={revision}");
    println!("cargo:rustc-env=OPEN3D_SOURCE_DIRTY={dirty}");
    println!("cargo:rustc-env=OPEN3D_GEOMETRY_REV={geometry_revision}");
}

/// Resolve the exact `geometry` package Cargo compiled, including a local patch.
///
/// A manifest pin alone is not enough: an ignored development overlay can
/// replace git sources with a live checkout. Metadata reports that distinction
/// instead of letting an addon claim a revision it did not build.
fn geometry_provenance() -> String {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let output = [Some(manifest), manifest.ancestors().nth(4)].into_iter().flatten().find_map(|dir| {
        Command::new("cargo")
            .args(["metadata", "--locked", "--offline", "--format-version", "1", "--manifest-path"])
            .arg(manifest.join("Cargo.toml"))
            .current_dir(dir)
            .output()
            .ok()
            .filter(|result| result.status.success())
    });
    let Some(output) = output else {
        return "cargo-metadata-failed".to_string();
    };
    let Ok(metadata) = serde_json::from_slice::<Value>(&output.stdout) else {
        return "cargo-metadata-invalid".to_string();
    };
    let Some(packages) = metadata["packages"].as_array() else {
        return "cargo-metadata-invalid".to_string();
    };
    for package in packages {
        if package["name"] != "geometry" {
            continue;
        }
        let source = package["source"].as_str().unwrap_or("path");
        if let Some(rev) = source.split("rev=").nth(1).and_then(|rest| rest.split(['#', '&']).next()) {
            return rev.to_string();
        }
        let manifest_path = std::path::Path::new(package["manifest_path"].as_str().unwrap_or_default());
        if let Some(root) = manifest_path.ancestors().nth(3) {
            if let Some(output) = Command::new("git").args(["rev-parse", "HEAD"]).current_dir(root).output().ok().filter(|o| o.status.success()) {
                if let Ok(rev) = String::from_utf8(output.stdout) {
                    return format!("path:{}", rev.trim());
                }
            }
        }
        return "unknown".to_string();
    }
    "geometry-package-missing".to_string()
}
