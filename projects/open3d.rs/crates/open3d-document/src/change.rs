//! Document change set types shared by every export.
//!
//! A change set names which definitions, placements, materials, textures,
//! skeleton and clips a batch touched, plus every placement whose picture may
//! differ. Hosts project these native values at their own boundary.

pub use media_mesh::{
    ChangeSet, ClipChange, DefinitionChange, DefinitionReason, IdDelta, MaterialChange, ObjectChange, ObjectReason, PresenceChange,
    TextureChange, TopologyDelta,
};
use media_mesh::{DefinitionId, MeshDocument};
use serde::Serialize;

use crate::semantics::SceneSemantics;
use crate::style::Styling;

/// One `(object, slot)` pair whose sparse material override changed.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "camelCase")]
pub struct ObjectStyleChange {
    /// Object placement id.
    pub object: u32,
    /// Material slot id.
    pub slot: u16,
}

/// Styling part of an edit report.
///
/// [`ChangeSet`] only sees the neutral mesh document, so every styling edit
/// used to come back as an empty change set. This carries the styling scope on
/// its own while the mesh change set is widened below so existing hosts refresh
/// the placements whose picture may differ.
#[derive(Serialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StylingChange {
    /// Slots whose shared material style entry changed.
    pub material_slots: Vec<u16>,
    /// Object/slot overrides that were added, changed or removed.
    pub object_styles: Vec<ObjectStyleChange>,
    /// Shared named surfaces changed.
    pub surfaces: bool,
    /// Texture bindings changed.
    pub bindings: bool,
    /// Global outline changed.
    pub outline: bool,
    /// Per-material outlines changed.
    pub material_outlines: bool,
    /// Per-group outlines changed.
    pub group_outlines: bool,
    /// Authored normals changed.
    pub normals: bool,
    /// Display settings changed.
    pub display: bool,
}

impl StylingChange {
    /// Whether no styling category changed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.material_slots.is_empty()
            && self.object_styles.is_empty()
            && !self.surfaces
            && !self.bindings
            && !self.outline
            && !self.material_outlines
            && !self.group_outlines
            && !self.normals
            && !self.display
    }

    /// Compares two styling snapshots by the categories a host invalidates on.
    #[must_use]
    pub fn between(before: &Styling, after: &Styling) -> Self {
        let mut material_slots = Vec::new();
        let slots: std::collections::BTreeSet<u16> = before.materials.keys().chain(after.materials.keys()).copied().collect();
        for slot in slots {
            if before.materials.get(&slot) != after.materials.get(&slot) {
                material_slots.push(slot);
            }
        }
        let mut object_styles = Vec::new();
        let objects: std::collections::BTreeSet<u32> = before.object_styles.keys().chain(after.object_styles.keys()).copied().collect();
        for object in objects {
            let slots: std::collections::BTreeSet<u16> = before
                .object_styles
                .get(&object)
                .into_iter()
                .flat_map(|slots| slots.keys())
                .chain(after.object_styles.get(&object).into_iter().flat_map(|slots| slots.keys()))
                .copied()
                .collect();
            for slot in slots {
                if before.object_override(object, slot) != after.object_override(object, slot) {
                    object_styles.push(ObjectStyleChange { object, slot });
                }
            }
        }
        Self {
            material_slots,
            object_styles,
            surfaces: before.surfaces != after.surfaces,
            bindings: before.bindings != after.bindings,
            outline: before.outline != after.outline,
            material_outlines: before.material_outlines != after.material_outlines,
            group_outlines: before.group_outlines != after.group_outlines,
            normals: before.normals != after.normals,
            display: before.display != after.display,
        }
    }
}

/// Complete edit report: the neutral mesh change set widened with styling and
/// identity changes, plus the explicit styling scope.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChangeReport {
    /// Mesh change set with styling-invalidated placements folded in.
    pub changes: ChangeSet,
    /// Explicit styling scope of the same edit.
    pub styling: StylingChange,
    /// Whether neutral definition/use identities changed.
    pub semantics: bool,
}

impl ChangeReport {
    /// Reports everything an edit touched relative to the state it was based on.
    #[must_use]
    pub fn between(
        before: &MeshDocument,
        before_styling: &Styling,
        before_semantics: &SceneSemantics,
        after: &MeshDocument,
        after_styling: &Styling,
        after_semantics: &SceneSemantics,
    ) -> Self {
        let mut changes = after.changes_since(before);
        let styling = StylingChange::between(before_styling, after_styling);
        let semantics = before_semantics != after_semantics;
        let all_objects = || {
            before
                .objects()
                .iter()
                .chain(after.objects().iter())
                .map(|object| object.id.0)
                .collect::<Vec<_>>()
        };
        let mut affected: std::collections::BTreeSet<u32> = changes.affected.iter().copied().collect();
        for slot in &styling.material_slots {
            let slot32 = u32::from(*slot);
            if !changes.materials.iter().any(|entry| entry.slot == slot32) {
                let name = after
                    .materials()
                    .get(*slot as usize)
                    .or_else(|| before.materials().get(*slot as usize))
                    .map(|material| material.name.clone())
                    .unwrap_or_else(|| format!("slot-{slot}"));
                let change = match (before.materials().get(*slot as usize).is_some(), after.materials().get(*slot as usize).is_some()) {
                    (false, true) => PresenceChange::Added,
                    (true, false) => PresenceChange::Removed,
                    _ => PresenceChange::Changed,
                };
                changes.materials.push(MaterialChange { slot: slot32, name, change });
            }
            for document in [before, after] {
                affected.extend(objects_using_slot(document, *slot));
            }
        }
        for entry in &styling.object_styles {
            affected.insert(entry.object);
            let existing = changes.objects.iter_mut().find(|change| change.id == entry.object);
            match existing {
                Some(change) => {
                    if !change.reasons.contains(&ObjectReason::MaterialOverride) {
                        change.reasons.push(ObjectReason::MaterialOverride);
                    }
                }
                None => {
                    let name = after
                        .objects()
                        .iter()
                        .find(|object| object.id.0 == entry.object)
                        .or_else(|| before.objects().iter().find(|object| object.id.0 == entry.object))
                        .map(|object| object.name.clone())
                        .unwrap_or_default();
                    changes.objects.push(ObjectChange {
                        id: entry.object,
                        kind: PresenceChange::Changed,
                        reasons: vec![ObjectReason::MaterialOverride],
                        name,
                    });
                }
            }
        }
        changes.objects.sort_by_key(|change| change.id);
        let global = styling.surfaces
            || styling.bindings
            || styling.outline
            || styling.material_outlines
            || styling.group_outlines
            || styling.normals
            || styling.display
            || semantics;
        if global {
            affected.extend(all_objects());
        }
        changes.affected = affected.into_iter().collect();
        Self { changes, styling, semantics }
    }
}

/// Placements that paint, override or replace any of the given material slots.
fn objects_using_slot(document: &MeshDocument, slot: u16) -> Vec<u32> {
    let mut out = Vec::new();
    for object in document.objects() {
        let overridden = object
            .material_overrides
            .iter()
            .any(|(source, target)| *source == slot || *target == slot);
        let painted = document
            .definition_mesh(DefinitionId(object.definition.0))
            .is_some_and(|mesh| mesh.faces().any(|face| face.material == slot));
        if overridden || painted {
            out.push(object.id.0);
        }
    }
    out
}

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
