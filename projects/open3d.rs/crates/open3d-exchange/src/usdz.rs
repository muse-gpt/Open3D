//! Native USDZ archive reader.
//!
//! A USDZ package is an uncompressed ZIP archive carrying a USD layer and its
//! texture resources. This adapter opens the ZIP index, selects the shallowest
//! ASCII `.usda` layer and delegates geometry and material parsing to the USDA
//! reader with archive members added to the resource map. Binary `.usdc` layers
//! are not decoded and produce a clear diagnostic.

use std::collections::BTreeMap;
use std::path::Path;

use boost_source::binary::MemorySource;
use data_binary_core::{Budget, BudgetTracker};
use media_mesh::{ImportReport, MeshDocument};
use media_types::Error;

use crate::usda;

struct UsdzPackage {
    source: MemorySource,
    index: data_binary_zip::ZipArchiveIndex,
}

impl UsdzPackage {
    fn open(bytes: &[u8]) -> Result<Self, Error> {
        if !bytes.starts_with(b"PK\x03\x04") {
            return Err(Error::invalid_input("usdz: package does not start with a ZIP local header"));
        }
        let source = MemorySource::from_bytes("usdz", bytes.to_vec());
        let index = data_binary_zip::index_zip(&source).map_err(|error| Error::invalid_input(format!("usdz: {error}")))?;
        Ok(Self { source, index })
    }

    fn member_name(member: &data_binary_zip::ZipMember) -> String {
        String::from_utf8_lossy(&member.raw_name).replace('\\', "/")
    }

    fn read_member(&self, member: &data_binary_zip::ZipMember) -> Result<Vec<u8>, Error> {
        let mut ledger = BudgetTracker::new(Budget {
            max_read_bytes: 512 * 1024 * 1024,
            max_decoded_bytes: 512 * 1024 * 1024,
            max_container_members: 65_536,
            ..Default::default()
        });
        data_binary_zip::read_member_payload(self.source.clone(), member, &mut ledger)
            .map_err(|error| Error::invalid_input(format!("usdz: member `{}`: {error}", Self::member_name(member))))
    }
}

/// Imports one USDZ archive into an editable document.
pub(crate) fn import_usdz_asset(
    bytes: &[u8],
    resources: &BTreeMap<String, Vec<u8>>,
    strict: bool,
    _resource_root: Option<&Path>,
) -> Result<(MeshDocument, ImportReport), Error> {
    let package = UsdzPackage::open(bytes)?;
    let mut members: Vec<(String, &data_binary_zip::ZipMember)> = Vec::new();
    for member in &package.index.members {
        let name = UsdzPackage::member_name(member);
        if name.ends_with('/') {
            continue;
        }
        members.push((name, member));
    }
    let mut layers: Vec<&(String, &data_binary_zip::ZipMember)> = members
        .iter()
        .filter(|(name, _)| name.to_ascii_lowercase().ends_with(".usda"))
        .collect();
    if layers.is_empty() {
        if members.iter().any(|(name, _)| name.to_ascii_lowercase().ends_with(".usdc")) {
            return Err(Error::invalid_input(
                "usdz: archive contains only binary `.usdc` layers, which are not supported; repackage an ASCII `.usda` layer",
            ));
        }
        return Err(Error::invalid_input("usdz: archive contains no `.usda` layer"));
    }
    layers.sort_by(|a, b| {
        let depth_a = a.0.matches('/').count();
        let depth_b = b.0.matches('/').count();
        depth_a.cmp(&depth_b).then_with(|| a.0.cmp(&b.0))
    });
    let (layer_name, layer_member) = layers[0];
    let layer_bytes = package.read_member(layer_member)?;
    if layer_bytes.starts_with(b"PXR-USDC") {
        return Err(Error::invalid_input(
            "usdz: selected layer is binary USDC, which is not supported; repackage an ASCII `.usda` layer",
        ));
    }
    let layer_parent = match layer_name.rsplit_once('/') {
        Some((parent, _)) => format!("{parent}/"),
        None => String::new(),
    };
    let mut merged = resources.clone();
    for (name, member) in &members {
        if name == layer_name {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if !(lower.ends_with(".png")
            || lower.ends_with(".jpg")
            || lower.ends_with(".jpeg")
            || lower.ends_with(".bmp")
            || lower.ends_with(".tga"))
        {
            continue;
        }
        if let Ok(image) = package.read_member(member) {
            let trimmed = name.trim_start_matches('/').to_string();
            merged.insert(trimmed.clone(), image.clone());
            if !layer_parent.is_empty() {
                if let Some(relative) = trimmed.strip_prefix(&layer_parent) {
                    merged.entry(relative.to_string()).or_insert(image);
                }
            }
        }
    }
    let (document, mut report) = usda::import_usda_asset(&layer_bytes, &merged, strict, None)?;
    if layers.len() > 1 {
        report.warnings.push(format!(
            "usdz: archive contains {} ASCII `.usda` layers; imported `{layer_name}`",
            layers.len()
        ));
    }
    Ok((document, report))
}