//! Document change set types shared by every export.
//!
//! A change set names which definitions, placements, materials, textures,
//! skeleton and clips a batch touched, plus every placement whose picture may
//! differ. Hosts project these native values at their own boundary.

pub use media_mesh::{
    ChangeSet, ClipChange, DefinitionChange, DefinitionReason, IdDelta, MaterialChange, ObjectChange, ObjectReason, PresenceChange,
    TextureChange, TopologyDelta,
};

/// Canonical presence name used by hosts and the persisted protocol.
#[must_use]
pub fn presence_name(value: PresenceChange) -> &'static str {
    match value {
        PresenceChange::Added => "added",
        PresenceChange::Removed => "removed",
        PresenceChange::Changed => "changed",
    }
}

/// Canonical definition reason name used by hosts and the persisted protocol.
#[must_use]
pub fn definition_reason_name(value: DefinitionReason) -> &'static str {
    match value {
        DefinitionReason::Added => "added",
        DefinitionReason::Removed => "removed",
        DefinitionReason::Name => "name",
        DefinitionReason::Geometry => "geometry",
        DefinitionReason::Topology => "topology",
        DefinitionReason::FaceMaterial => "face-material",
        DefinitionReason::FaceGroups => "face-groups",
        DefinitionReason::Uv => "uv",
        DefinitionReason::Modifiers => "modifiers",
        DefinitionReason::Weights => "weights",
        DefinitionReason::Morphs => "morphs",
    }
}

/// Canonical placement reason name used by hosts and the persisted protocol.
#[must_use]
pub fn object_reason_name(value: ObjectReason) -> &'static str {
    match value {
        ObjectReason::Added => "added",
        ObjectReason::Removed => "removed",
        ObjectReason::Name => "name",
        ObjectReason::Definition => "definition",
        ObjectReason::Transform => "transform",
        ObjectReason::Visibility => "visibility",
        ObjectReason::MaterialOverride => "material-override",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_names_use_kebab_case() {
        assert_eq!(presence_name(PresenceChange::Changed), "changed");
        assert_eq!(definition_reason_name(DefinitionReason::FaceMaterial), "face-material");
        assert_eq!(definition_reason_name(DefinitionReason::FaceGroups), "face-groups");
        assert_eq!(object_reason_name(ObjectReason::MaterialOverride), "material-override");
    }
}
