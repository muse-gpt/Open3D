//! Frozen authoring contract shared by every language binding.
//!
//! The core speaks Rust field names: `per_metre`, `world_derived`,
//! `reorder_stable`. Each export projects those names to its host convention at
//! the boundary (`perMetre`, `worldDerived`, `reorderStable` in JavaScript,
//! `per_metre` in Python), so no host spelling lives in this crate.

use media_types::Error;

/// Length unit of the authoring surface.
#[derive(Debug, Clone, PartialEq)]
pub struct ContractUnits {
    /// Unit name, for example `millimetre`.
    pub name: String,
    /// How many stored units make one metre.
    pub per_metre: f64,
}

/// Where stored coordinates live and how world space derives from them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractSpace {
    /// Storage space of placements, for example `local`.
    pub stored: String,
    /// How the pivot is chosen, for example `explicit`.
    pub pivot: String,
    /// Whether world coordinates are derived instead of stored.
    pub world_derived: bool,
}

/// Identity guarantees for objects and mesh elements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractIdentity {
    /// Identity rule for placements.
    pub objects: String,
    /// Identity rule for mesh elements.
    pub elements: String,
    /// Whether ids survive reordering.
    pub reorder_stable: bool,
}

/// Export formats and the ones still planned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractFormats {
    /// Formats the product can export now.
    pub export: Vec<String>,
    /// Formats planned but not implemented.
    pub planned: Vec<String>,
}

/// Frozen authoring contract a host must agree with before sending work.
#[derive(Debug, Clone, PartialEq)]
pub struct ContractSurface {
    /// Contract schema namespace.
    pub schema: String,
    /// Length unit and its metre scale.
    pub units: ContractUnits,
    /// World up axis.
    pub up: [f32; 3],
    /// World forward axis.
    pub forward: [f32; 3],
    /// World right axis.
    pub right: [f32; 3],
    /// Handedness of the world basis.
    pub handedness: String,
    /// Local-space rules.
    pub space: ContractSpace,
    /// Stable identity rules.
    pub identity: ContractIdentity,
    /// Export format coverage.
    pub formats: ContractFormats,
}

/// The frozen authoring contract this build implements.
#[must_use]
pub fn contract_surface() -> ContractSurface {
    ContractSurface {
        schema: "open-3d.contract/v0".to_owned(),
        units: ContractUnits { name: "millimetre".to_owned(), per_metre: 1000.0 },
        up: [0.0, 1.0, 0.0],
        forward: [0.0, 0.0, 1.0],
        right: [1.0, 0.0, 0.0],
        handedness: "right".to_owned(),
        space: ContractSpace { stored: "local".to_owned(), pivot: "explicit".to_owned(), world_derived: true },
        identity: ContractIdentity { objects: "stable-id".to_owned(), elements: "stable-id".to_owned(), reorder_stable: true },
        formats: ContractFormats {
            export: vec!["obj".to_owned(), "glb".to_owned()],
            planned: vec!["usdz".to_owned()],
        },
    }
}

/// One host-readable failure: `code: message (key=value)`.
///
/// Every binding throws this text, so a host matches one spelling no matter
/// which target answered. Context keys are the stable core names.
#[must_use]
pub fn failure(error: &Error) -> String {
    let mut message = format!("{}: {}", error.code(), error.message);
    for (key, value) in error.context() {
        message.push_str(&format!(" ({key}={value})"));
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_contract_keeps_native_rust_field_names() {
        let contract = contract_surface();
        assert_eq!(contract.schema, "open-3d.contract/v0");
        assert_eq!(contract.units.name, "millimetre");
        assert_eq!(contract.units.per_metre, 1000.0);
        assert_eq!(contract.right, [1.0, 0.0, 0.0]);
        assert_eq!(contract.handedness, "right");
        assert!(contract.space.world_derived);
        assert!(contract.identity.reorder_stable);
        assert_eq!(contract.formats.export, ["obj", "glb"]);
        assert_eq!(contract.formats.planned, ["usdz"]);
    }

    #[test]
    fn a_failure_names_its_code_and_context() {
        let mut error = Error::invalid_input("expected a mesh");
        error = error.with_context("definition", "3");
        let text = failure(&error);
        assert!(text.starts_with(&format!("{}: ", error.code())), "{text}");
        assert!(text.contains("expected a mesh"), "{text}");
        assert!(text.contains("(definition=3)"), "{text}");
    }
}
