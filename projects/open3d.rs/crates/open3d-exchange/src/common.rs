//! Shared resource resolution and colour helpers for the I4 static adapters.
//!
//! The Boost readers own the container layout, bounds, index checks, source
//! mapping and loss report. This module only builds the in-memory resource map
//! a filesystem resolver would expose: every file under the source asset
//! directory is keyed by its normalized package-relative URI. Path traversal and
//! absolute shapes are rejected by the shared URI normalizer; basename ambiguity
//! is refused by the shared disambiguation instead of guessing.

use std::collections::BTreeMap;
use std::path::Path;

use data_binary_pmx::{normalize_uri, ResourceResolver};
use media_types::Error;

/// Filesystem-backed resolver over the sibling files beside an imported asset.
pub struct FsResolver {
    entries: BTreeMap<String, Vec<u8>>,
    keys: Vec<String>,
}

fn walk(dir: &Path, root: &Path, entries: &mut BTreeMap<String, Vec<u8>>, keys: &mut Vec<String>) -> Result<(), Error> {
    for entry in std::fs::read_dir(dir).map_err(|error| Error::invalid_input(format!("exchange: cannot read `{}`: {error}", dir.display())))? {
        let entry = entry.map_err(|error| Error::invalid_input(format!("exchange: cannot read directory entry: {error}")))?;
        let path = entry.path();
        if path.is_dir() {
            walk(&path, root, entries, keys)?;
            continue;
        }
        let relative = path.strip_prefix(root).map_err(|error| Error::invalid_input(format!("exchange: resource path escapes the asset directory: {error}")))?;
        let uri = normalize_uri(&relative.to_string_lossy()).map_err(|error| Error::invalid_input(format!("exchange: invalid resource path: {error}")))?;
        let bytes = std::fs::read(&path).map_err(|error| Error::invalid_input(format!("exchange: cannot read `{}`: {error}", path.display())))?;
        if entries.insert(uri.clone(), bytes).is_some() {
            return Err(Error::invalid_input(format!("exchange: duplicate normalized resource `{uri}`")));
        }
        keys.push(uri);
    }
    Ok(())
}

impl FsResolver {
    /// Reads every regular file under `root`, normalized to a package URI.
    pub fn new(root: &Path) -> Result<Self, Error> {
        let mut entries = BTreeMap::new();
        let mut keys = Vec::new();
        walk(root, root, &mut entries, &mut keys)?;
        Ok(Self { entries, keys })
    }
}

impl ResourceResolver for FsResolver {
    fn resolve<'a>(&'a self, normalized_uri: &str) -> Option<&'a [u8]> {
        self.entries.get(normalized_uri).map(Vec::as_slice)
    }

    fn normalized_keys(&self) -> &[String] {
        &self.keys
    }
}

/// Builds the resource map for a source path: `None` when there is no asset
/// directory to read. Companion files the host already uploaded are passed in
/// `resources` and win; the filesystem fill only what is still absent.
pub fn fs_map(root: Option<&Path>, resources: &BTreeMap<String, Vec<u8>>) -> Result<BTreeMap<String, Vec<u8>>, Error> {
    let mut map = resources.clone();
    let Some(root) = root.filter(|path| !path.as_os_str().is_empty()) else { return Ok(map) };
    let on_disk = FsResolver::new(root)?;
    for key in &on_disk.keys {
        if let Some(bytes) = on_disk.resolve(key) {
            map.entry(key.clone()).or_insert_with(|| bytes.to_vec());
        }
    }
    Ok(map)
}

/// Converts a linear RGBA factor to the document's hex colour string, with
/// alpha appended only when it is not opaque.
pub fn color_hex(rgba: [f32; 4]) -> String {
    let channel = |value: f32| -> u8 {
        let value = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
        let srgb = if value <= 0.003_130_8 { 12.92 * value } else { 1.055 * value.powf(1.0 / 2.4) - 0.055 };
        (srgb.clamp(0.0, 1.0) * 255.0).round() as u8
    };
    let [r, g, b, a] = rgba;
    let alpha = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
    if alpha >= 255 {
        format!("#{:02x}{:02x}{:02x}", channel(r), channel(g), channel(b))
    } else {
        format!("#{:02x}{:02x}{:02x}{:02x}", channel(r), channel(g), channel(b), alpha)
    }
}

/// Flattens one PMX-family loss entry into a stable report line.
pub fn loss_entry_line(code: &str, message: &str, segment: &Option<String>, resource_uri: &Option<String>) -> String {
    let context = match (segment, resource_uri) {
        (Some(segment), Some(uri)) => format!("segment {segment}, resource {uri}"),
        (Some(segment), None) => format!("segment {segment}"),
        (None, Some(uri)) => format!("resource {uri}"),
        (None, None) => String::new(),
    };
    if context.is_empty() {
        format!("[{code}] {message}")
    } else {
        format!("[{code}] {message} ({context})")
    }
}
