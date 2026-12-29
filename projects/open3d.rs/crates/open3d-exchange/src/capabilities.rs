//! Per-format capability and loss declarations.
//!
//! A format's level is a conservative claim about what this build has actually
//! verified, not a promise derived from the file extension. The table is the
//! single place hosts and acceptance reports read before advertising support.

use media_types::Error;

/// Exchange capability levels used by 62-G.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CapabilityLevel {
    /// Recognises the container and basic version.
    F0,
    /// Reads geometry, nodes, units and basic assembly.
    F1,
    /// Materials, textures, UVs, normals and visibility are correct.
    F2,
    /// Rig, weights, morphs, animation and constraints are verified in the declared scope.
    F3,
    /// Re-editable and exportable, verified by an independent reader and a real target consumer.
    F4,
}

impl CapabilityLevel {
    /// Stable label (`F0`..`F4`).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::F0 => "F0",
            Self::F1 => "F1",
            Self::F2 => "F2",
            Self::F3 => "F3",
            Self::F4 => "F4",
        }
    }
}

/// One format's declared capability and known losses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatCapability {
    /// Stable format id.
    pub format: &'static str,
    /// Recognised file extensions, lower-case without a dot.
    pub extensions: &'static [&'static str],
    /// Highest level verified for this build.
    pub level: CapabilityLevel,
    /// Whether import is implemented at the declared level.
    pub read: bool,
    /// Whether export is implemented at the declared level.
    pub write: bool,
    /// What the declared level covers.
    pub scope: &'static str,
    /// Explicit losses, unsupported features or unverified consumers.
    pub losses: &'static [&'static str],
}

const FORMATS: &[FormatCapability] = &[
    FormatCapability {
        format: "glb",
        extensions: &["glb"],
        level: CapabilityLevel::F3,
        read: true,
        write: true,
        scope: "geometry, nodes, materials, textures, UVs, normals, skin, morphs and sampled animation",
        losses: &[
            "F4 is not signed: an independent glTF player matches joints/vertices/morphs, but an external game or animation consumer is not yet verified",
            "unsupported glTF extensions are reported as losses rather than evaluated",
        ],
    },
    FormatCapability {
        format: "gltf",
        extensions: &["gltf"],
        level: CapabilityLevel::F3,
        read: true,
        write: true,
        scope: "same scene scope as GLB; external buffers are resolved by the host resource map",
        losses: &["F4 external consumer is not verified", "external resource resolution follows the import resource map"],
    },
    FormatCapability {
        format: "usda",
        extensions: &["usda"],
        level: CapabilityLevel::F2,
        read: true,
        write: false,
        scope: "units, up axis, prim geometry, material values and composed sublayers",
        losses: &[
            "unsupported composition arcs and schemas must report diagnostics; silent omission is forbidden",
            "export is not implemented",
        ],
    },
    FormatCapability {
        format: "usdz",
        extensions: &["usdz"],
        level: CapabilityLevel::F2,
        read: true,
        write: false,
        scope: "packaged USDA scene with resolved companions",
        losses: &["export is not implemented", "unsupported USD schemas remain explicit losses"],
    },
    FormatCapability {
        format: "fbx",
        extensions: &["fbx"],
        level: CapabilityLevel::F2,
        read: true,
        write: false,
        scope: "static geometry, nodes, materials, UVs and subset motion preparation",
        losses: &["full skeleton retargeting, coordinate-system conversion and animation export are not signed", "export is not implemented"],
    },
    FormatCapability {
        format: "pmx",
        extensions: &["pmx"],
        level: CapabilityLevel::F2,
        read: true,
        write: false,
        scope: "geometry, materials, textures and skeleton/weight reading",
        losses: &["full physics, morph authoring and re-export are not signed", "export is not implemented"],
    },
    FormatCapability {
        format: "vrm",
        extensions: &["vrm"],
        level: CapabilityLevel::F2,
        read: true,
        write: false,
        scope: "humanoid mapping, MToon material values and expression summaries",
        losses: &["physics and full look-at evaluation are not complete", "export is not implemented"],
    },
    FormatCapability {
        format: "obj",
        extensions: &["obj"],
        level: CapabilityLevel::F2,
        read: true,
        write: true,
        scope: "static geometry, UVs and normals",
        losses: &["OBJ carries no rig or animation", "material companion availability depends on the resource map"],
    },
    FormatCapability {
        format: "stl",
        extensions: &["stl"],
        level: CapabilityLevel::F1,
        read: true,
        write: true,
        scope: "static triangle geometry and units",
        losses: &["no materials, UVs, rig or animation"],
    },
    FormatCapability {
        format: "3mf",
        extensions: &["3mf"],
        level: CapabilityLevel::F1,
        read: true,
        write: true,
        scope: "static mesh geometry and components",
        losses: &["advanced production extensions and full material semantics are not signed"],
    },
];

/// Returns the complete declared capability table.
#[must_use]
pub fn format_capabilities() -> &'static [FormatCapability] {
    FORMATS
}

/// Looks up one format by extension or id.
///
/// # Errors
/// Returns `invalid_input` when the format is not declared.
pub fn format_capability(format: &str) -> Result<&'static FormatCapability, Error> {
    let needle = format.trim().trim_start_matches('.').to_ascii_lowercase();
    FORMATS
        .iter()
        .find(|entry| entry.format == needle || entry.extensions.contains(&needle.as_str()))
        .ok_or_else(|| Error::invalid_input(format!("exchange format `{format}` has no declared capability")))
}

/// Canonical JSON declaration for a host's capability report.
///
/// # Errors
/// Returns `invalid_input` if an unknown format is requested or serialization fails.
pub fn format_capability_json(format: &str) -> Result<String, Error> {
    let entry = format_capability(format)?;
    let value = serde_json::json!({
        "format": entry.format,
        "extensions": entry.extensions,
        "level": entry.level.name(),
        "read": entry.read,
        "write": entry.write,
        "scope": entry.scope,
        "losses": entry.losses,
    });
    serde_json::to_string(&value).map_err(|error| Error::invalid_input(format!("capability report: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_declared_extension_resolves_to_its_entry() {
        for entry in FORMATS {
            for extension in entry.extensions {
                assert_eq!(format_capability(extension).expect("declared").format, entry.format);
            }
            assert!(!entry.losses.is_empty(), "{} must list its known losses", entry.format);
        }
        assert!(format_capability("unknown-format").is_err());
    }

    #[test]
    fn f4_is_never_claimed_without_a_verified_target_consumer() {
        for entry in FORMATS {
            assert!(entry.level < CapabilityLevel::F4, "{} still lacks a real external consumer", entry.format);
        }
    }
}