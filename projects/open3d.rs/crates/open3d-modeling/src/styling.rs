//! Styling commands over the Open3D styling extension.
//!
//! These commands mutate only the persisted [`Styling`] extension (material
//! shading classes, texture bindings and samplers, outline settings and custom
//! normals) and the neutral document where a texture usage maps onto a neutral
//! material slot. Every input is validated so a failed command leaves both the
//! document and the styling untouched.

use std::collections::{BTreeMap, BTreeSet};

use geometry::{Vec3, add3, dot3, normalize3, scale3};
use media_mesh::{DefinitionId, Mesh, MeshDocument, TextureUsage};
use media_types::Error;
use open3d_document::style::{CornerRef, Styling, TextureUsageStyle, normalize_normal};

use crate::command::{
    GroupOutlineResult, MaterialOutlineResult, MaterialStyleResult, ModelingCommand, ModelingResult, NormalsReport,
    NormalsWriteResult, OutlineStyleResult, SurfaceResponseRemovedResult, SurfaceResponseResult, SurfaceRegionResult, TextureBindingResult,
};

/// Runs one styling command, or answers `None` when the command is not a style command.
pub fn try_run_style_command(
    document: &mut MeshDocument,
    styling: &mut Styling,
    command: &ModelingCommand,
) -> Result<Option<ModelingResult>, Error> {
    let result = match command {
        ModelingCommand::SetMaterialStyle { slot, patch } => {
            require_slot(document, *slot)?;
            let style = styling.apply_material_style(*slot, patch)?;
            ModelingResult::SetMaterialStyle(MaterialStyleResult { slot: *slot, style })
        }
        ModelingCommand::SetObjectMaterialStyle { object, slot, patch } => {
            require_slot(document, *slot)?;
            if !document.objects().iter().any(|existing| existing.id.0 == *object) {
                return Err(Error::invalid_input(format!("styling: object {object} does not exist")));
            }
            let style = styling.apply_object_style(*object, *slot, patch)?;
            ModelingResult::SetMaterialStyle(MaterialStyleResult { slot: *slot, style })
        }
        ModelingCommand::ClearObjectMaterialStyle { object, slot } => {
            require_slot(document, *slot)?;
            if !document.objects().iter().any(|existing| existing.id.0 == *object) {
                return Err(Error::invalid_input(format!("styling: object {object} does not exist")));
            }
            styling.clear_object_override(*object, *slot);
            let style = styling.effective_style_for(*object, *slot);
            ModelingResult::SetMaterialStyle(MaterialStyleResult { slot: *slot, style })
        }
        ModelingCommand::SetTextureBinding { slot, usage, texture, patch } => {
            require_slot(document, *slot)?;
            if let Some(index) = texture
                && document.textures().get(*index as usize).is_none()
            {
                return Err(Error::invalid_input(format!("styling: texture {index} does not exist")));
            }
            if let Some(neutral) = neutral_usage(*usage) {
                document.assign_texture_usage(*slot, *texture, neutral)?;
            }
            let binding = styling.apply_texture_binding(*slot, *usage, *texture, patch)?;
            ModelingResult::SetTextureBinding(TextureBindingResult { slot: *slot, usage: *usage, binding })
        }
        ModelingCommand::SetOutline { patch } => {
            let style = styling.apply_outline(patch)?;
            ModelingResult::SetOutline(OutlineStyleResult { style })
        }
        ModelingCommand::SetMaterialOutline { slot, patch } => {
            require_slot(document, *slot)?;
            let style = styling.apply_material_outline(*slot, patch.as_ref())?;
            ModelingResult::SetMaterialOutline(MaterialOutlineResult { slot: *slot, style })
        }
        ModelingCommand::SetGroupOutline { definition, group, patch } => {
            let mesh = require_mesh(document, *definition)?;
            if group.trim().is_empty() {
                return Err(Error::invalid_input("styling: a face group outline needs a group name"));
            }
            if mesh.face_group(group).is_none() {
                return Err(Error::invalid_input(format!("styling: definition {definition} has no face group `{group}`")));
            }
            let style = styling.apply_group_outline(*definition, group, patch.as_ref())?;
            ModelingResult::SetGroupOutline(GroupOutlineResult { definition: *definition, group: group.clone(), style })
        }
        ModelingCommand::DefineSurfaceRegion { definition, key, slot, mask_usage, channel } => {
            require_slot(document, *slot)?;
            require_mesh(document, *definition)?;
            let surface = styling.surface_of_definition(*definition, *slot)?;
            let declared = styling.define_surface_region(*definition, *slot, key, *mask_usage, *channel)?;
            ModelingResult::DefineSurfaceRegion(SurfaceRegionResult { definition: *definition, surface, region: key.clone(), declared })
        }
        ModelingCommand::SetSurfacePatch { id, object, definition, region, patch } => {
            require_mesh(document, *definition)?;
            if !document.objects().iter().any(|existing| existing.id.0 == *object) {
                return Err(Error::invalid_input(format!("styling: object {object} does not exist")));
            }
            let surface = styling.set_surface_patch(id, region, patch)?;
            let patched = styling
                .surfaces
                .get(&surface)
                .and_then(|surface| surface.regions.iter().find(|candidate| candidate.name == *region))
                .cloned()
                .ok_or_else(|| Error::invalid_input(format!("styling: region `{region}` vanished")))?;
            ModelingResult::SetSurfacePatch(SurfaceResponseResult { id: id.clone(), surface, region: region.clone(), patched })
        }
        ModelingCommand::RemoveSurfacePatch { id } => {
            let removed = styling.remove_surface_patch(id)?;
            ModelingResult::RemoveSurfacePatch(SurfaceResponseRemovedResult { id: id.clone(), removed })
        }
        ModelingCommand::SetCornerNormals { definition, normals } => {
            let mesh = require_mesh(document, *definition)?;
            let mut stored = BTreeMap::new();
            for sample in normals {
                validate_corner(mesh, sample.face, sample.corner)?;
                let normal = normalize_normal(sample.normal)?;
                stored.insert((sample.face, sample.corner), normal);
            }
            let count = stored.len();
            let entry = styling.normals.entry(*definition).or_default();
            entry.corners.extend(stored);
            ModelingResult::SetCornerNormals(NormalsWriteResult { definition: *definition, corners: count, vertices: 0 })
        }
        ModelingCommand::SetVertexNormals { definition, normals } => {
            let mesh = require_mesh(document, *definition)?;
            let live: BTreeSet<u32> = mesh.vertices().map(|vertex| vertex.id.0).collect();
            let mut stored = BTreeMap::new();
            for sample in normals {
                if !live.contains(&sample.vertex) {
                    return Err(Error::invalid_input(format!(
                        "styling: definition {definition} has no vertex {}",
                        sample.vertex
                    )));
                }
                stored.insert(sample.vertex, normalize_normal(sample.normal)?);
            }
            let count = stored.len();
            styling.normals.entry(*definition).or_default().vertices.extend(stored);
            ModelingResult::SetVertexNormals(NormalsWriteResult { definition: *definition, corners: 0, vertices: count })
        }
        ModelingCommand::OffsetNormals { definition, corners, delta } => {
            if !delta.iter().all(|value| value.is_finite()) {
                return Err(Error::invalid_input("styling: an offset normal delta must be finite"));
            }
            let mesh = require_mesh(document, *definition)?;
            let context = NormalContext::build(mesh);
            let mut updates = Vec::with_capacity(corners.len());
            for corner in corners {
                validate_corner(mesh, corner.face, corner.corner)?;
                let current = context
                    .corner_normal(styling, *definition, corner.face, corner.corner)
                    .ok_or_else(|| Error::invalid_input(format!("styling: corner {}/{} is missing", corner.face, corner.corner)))?;
                let updated = normalize_normal(add3(current, *delta))?;
                updates.push(((corner.face, corner.corner), updated));
            }
            let touched = updates.len();
            styling.normals.entry(*definition).or_default().corners.extend(updates);
            ModelingResult::OffsetNormals(NormalsWriteResult { definition: *definition, corners: touched, vertices: 0 })
        }
        ModelingCommand::RelaxNormals { definition, corners, iterations, strength } => {
            let mesh = require_mesh(document, *definition)?;
            let iterations = iterations.unwrap_or(1);
            if !(1..=100).contains(&iterations) {
                return Err(Error::invalid_input(format!("styling: relax iterations must be inside 1..=100, got {iterations}")));
            }
            let strength = strength.unwrap_or(0.5);
            if !strength.is_finite() || !(0.0..=1.0).contains(&strength) {
                return Err(Error::invalid_input(format!("styling: relax strength must be inside 0..=1, got {strength}")));
            }
            let context = NormalContext::build(mesh);
            let targets: BTreeSet<(u32, u32)> = match corners {
                Some(selection) => {
                    let mut set = BTreeSet::new();
                    for corner in selection {
                        validate_corner(mesh, corner.face, corner.corner)?;
                        set.insert((corner.face, corner.corner));
                    }
                    set
                }
                None => context.corners.keys().copied().collect(),
            };
            let mut current: BTreeMap<(u32, u32), Vec3> = context
                .corners
                .keys()
                .filter_map(|key| {
                    context.corner_normal(styling, *definition, key.0, key.1).map(|normal| (*key, normal))
                })
                .collect();
            let mut by_vertex: BTreeMap<u32, Vec<(u32, u32)>> = BTreeMap::new();
            for ((face, corner), (vertex, _)) in &context.corners {
                by_vertex.entry(*vertex).or_default().push((*face, *corner));
            }
            for _ in 0..iterations {
                let snapshot = current.clone();
                for key in &targets {
                    let Some((vertex, _)) = context.corners.get(key)
                    else {
                        continue;
                    };
                    let neighbours = by_vertex.get(vertex).map(Vec::as_slice).unwrap_or(&[]);
                    let mut sum = [0.0f32; 3];
                    let mut count = 0usize;
                    for neighbour in neighbours {
                        if neighbour == key {
                            continue;
                        }
                        if let Some(normal) = snapshot.get(neighbour) {
                            sum = add3(sum, *normal);
                            count += 1;
                        }
                    }
                    if count == 0 {
                        continue;
                    }
                    let Some(average) = normalize3(sum)
                    else {
                        continue;
                    };
                    let Some(old) = snapshot.get(key).copied()
                    else {
                        continue;
                    };
                    let blended = add3(scale3(old, 1.0 - strength), scale3(average, strength));
                    if let Some(normal) = normalize3(blended) {
                        current.insert(*key, normal);
                    }
                }
            }
            let mut stored = Vec::with_capacity(targets.len());
            for key in &targets {
                if let Some(normal) = current.get(key) {
                    stored.push((*key, *normal));
                }
            }
            let touched = stored.len();
            styling.normals.entry(*definition).or_default().corners.extend(stored);
            ModelingResult::RelaxNormals(NormalsWriteResult { definition: *definition, corners: touched, vertices: 0 })
        }
        ModelingCommand::ClearNormals { definition } => {
            require_mesh(document, *definition)?;
            styling.normals.remove(definition);
            ModelingResult::ClearNormals(NormalsWriteResult { definition: *definition, corners: 0, vertices: 0 })
        }
        ModelingCommand::ValidateNormals { definition } => {
            if let Some(definition) = definition {
                require_mesh(document, *definition)?;
            }
            let report = validate_normals(document, styling, *definition)?;
            ModelingResult::ValidateNormals(report)
        }
        _ => return Ok(None),
    };
    Ok(Some(result))
}

fn neutral_usage(usage: TextureUsageStyle) -> Option<TextureUsage> {
    match usage {
        TextureUsageStyle::Base => Some(TextureUsage::Base),
        TextureUsageStyle::Normal => Some(TextureUsage::Normal),
        TextureUsageStyle::MetallicRoughness => Some(TextureUsage::MetallicRoughness),
        _ => None,
    }
}

fn require_slot(document: &MeshDocument, slot: u16) -> Result<(), Error> {
    if document.materials().get(slot as usize).is_some() {
        Ok(())
    }
    else {
        Err(Error::invalid_input(format!("material slot {slot} does not exist")))
    }
}

fn require_mesh<'a>(document: &'a MeshDocument, definition: u32) -> Result<&'a Mesh, Error> {
    document
        .definition_mesh(DefinitionId(definition))
        .ok_or_else(|| Error::invalid_input(format!("no definition {definition}")))
}

fn validate_corner(mesh: &Mesh, face: u32, corner: u32) -> Result<(), Error> {
    let Some(face_entry) = mesh.faces().find(|entry| entry.id.0 == face)
    else {
        return Err(Error::invalid_input(format!("styling: face {face} does not exist")));
    };
    if corner as usize >= face_entry.vertices.len() {
        return Err(Error::invalid_input(format!(
            "styling: face {face} has {} corners, corner {corner} is out of range",
            face_entry.vertices.len()
        )));
    }
    Ok(())
}

struct NormalContext {
    /// `(face, corner) -> (vertex id, geometric smooth normal)`.
    corners: BTreeMap<(u32, u32), (u32, Vec3)>,
    face_normals: BTreeMap<u32, Vec3>,
    incident: BTreeMap<u32, Vec<Vec3>>,
}

impl NormalContext {
    fn build(mesh: &Mesh) -> Self {
        let positions: BTreeMap<u32, Vec3> = mesh.vertices().map(|vertex| (vertex.id.0, vertex.position)).collect();
        let mut face_normals = BTreeMap::new();
        let mut incident: BTreeMap<u32, Vec<Vec3>> = BTreeMap::new();
        for face in mesh.faces() {
            let points: Vec<Vec3> = face.vertices.iter().filter_map(|id| positions.get(&id.0).copied()).collect();
            if points.len() < 3 {
                continue;
            }
            let normal = newell(&points);
            face_normals.insert(face.id.0, normal);
            for id in &face.vertices {
                incident.entry(id.0).or_default().push(normal);
            }
        }
        let mut corners = BTreeMap::new();
        for face in mesh.faces() {
            let face_normal = face_normals.get(&face.id.0).copied().unwrap_or([0.0, 0.0, 1.0]);
            for (index, id) in face.vertices.iter().enumerate() {
                let smooth = smooth_normal(incident.get(&id.0).map_or(&[][..], Vec::as_slice), face_normal);
                corners.insert((face.id.0, index as u32), (id.0, smooth));
            }
        }
        Self { corners, face_normals, incident }
    }

    fn corner_normal(&self, styling: &Styling, definition: u32, face: u32, corner: u32) -> Option<Vec3> {
        if let Some(normals) = styling.normals.get(&definition) {
            if let Some(normal) = normals.corners.get(&(face, corner)) {
                return Some(*normal);
            }
            let vertex = self.corners.get(&(face, corner))?.0;
            if let Some(normal) = normals.vertices.get(&vertex) {
                return Some(*normal);
            }
        }
        self.corners.get(&(face, corner)).map(|(_, normal)| *normal)
    }
}

fn newell(points: &[Vec3]) -> Vec3 {
    let mut normal = [0.0f32; 3];
    for index in 0..points.len() {
        let a = points[index];
        let b = points[(index + 1) % points.len()];
        normal[0] += (a[1] - b[1]) * (a[2] + b[2]);
        normal[1] += (a[2] - b[2]) * (a[0] + b[0]);
        normal[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    normalize3(normal).unwrap_or([0.0, 0.0, 1.0])
}

fn smooth_normal(incident: &[Vec3], face: Vec3) -> Vec3 {
    let mut sum = [0.0f32; 3];
    for normal in incident {
        if dot3(*normal, face) >= 0.5 {
            sum = add3(sum, *normal);
        }
    }
    normalize3(sum).unwrap_or(face)
}

fn validate_normals(document: &MeshDocument, styling: &Styling, definition: Option<u32>) -> Result<NormalsReport, Error> {
    let mut report = NormalsReport { definition, corners: 0, vertices: 0, flipped: 0, invalid: 0, unreferenced: 0, mean_alignment: 1.0 };
    let mut alignment_sum = 0.0f32;
    let mut alignment_count = 0usize;
    let mut entries: Vec<(u32, &open3d_document::style::DefinitionNormals)> = styling
        .normals
        .iter()
        .filter(|(id, _)| definition.is_none_or(|filter| **id == filter))
        .map(|(id, normals)| (*id, normals))
        .collect();
    entries.sort_by_key(|(id, _)| *id);
    for (id, normals) in entries {
        let mesh = document.definition_mesh(DefinitionId(id));
        let context = mesh.map(NormalContext::build);
        for ((face, corner), normal) in &normals.corners {
            report.corners += 1;
            if !is_unit(*normal) {
                report.invalid += 1;
            }
            let Some(context) = &context
            else {
                report.unreferenced += 1;
                continue;
            };
            let Some((_, smooth)) = context.corners.get(&(*face, *corner))
            else {
                report.unreferenced += 1;
                continue;
            };
            let geometric = context.face_normals.get(face).copied().unwrap_or(*smooth);
            let dot = dot3(*normal, geometric).clamp(-1.0, 1.0);
            alignment_sum += dot;
            alignment_count += 1;
            if dot < 0.0 {
                report.flipped += 1;
            }
        }
        for (vertex, normal) in &normals.vertices {
            report.vertices += 1;
            if !is_unit(*normal) {
                report.invalid += 1;
            }
            let Some(context) = &context
            else {
                report.unreferenced += 1;
                continue;
            };
            let Some(incident) = context.incident.get(vertex)
            else {
                report.unreferenced += 1;
                continue;
            };
            let sum = incident.iter().fold([0.0f32; 3], |sum, normal| add3(sum, *normal));
            let geometric = normalize3(sum).unwrap_or([0.0, 0.0, 1.0]);
            let dot = dot3(*normal, geometric).clamp(-1.0, 1.0);
            alignment_sum += dot;
            alignment_count += 1;
            if dot < 0.0 {
                report.flipped += 1;
            }
        }
    }
    if alignment_count > 0 {
        report.mean_alignment = alignment_sum / alignment_count as f32;
    }
    Ok(report)
}

fn is_unit(normal: [f32; 3]) -> bool {
    if !normal.iter().all(|value| value.is_finite()) {
        return false;
    }
    let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
    (length - 1.0).abs() <= 1e-3
}
