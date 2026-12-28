//! Static hair-card evaluation on a scalp's control cage, in definition-local millimetres.
//! A guide lives in the oriented triangle frame, not the camera or the last generated mesh.

use geometry::{Quat, Vec3, add3, cross3, dot3, length3, normalize3, scale3, sub3};
use media_mesh::{FaceId, Mesh, VertexId, surface::bezier_point};
use media_types::Error;

/// A rooted cubic guide. Re-evaluate on the matching triangle after a scalp edit.
#[derive(Clone, Debug, PartialEq)]
pub struct HairCard {
    /// Triangle face id in the scalp control cage.
    pub face: u32,
    /// Expected corner ids in order. A reordered face needs an explicit rebind.
    pub triangle: [u32; 3],
    /// Nonnegative weights in the same order, summing to one.
    pub barycentric: Vec3,
    /// Handles and tip relative to the root, in the scalp frame (AB, normal × AB, normal).
    pub guide: [Vec3; 3],
    /// Root width direction in the scalp frame, projected off the guide tangent.
    pub width_axis: Vec3,
    /// Full widths in millimetres at the root and tip.
    pub widths: [f32; 2],
    /// Total right-handed twist about the forward tangent, in degrees.
    pub twist_degrees: f32,
    /// Number of longitudinal segments, 2 through 512.
    pub steps: u32,
}

fn unit(v: Vec3, label: &str) -> Result<Vec3, Error> {
    normalize3(v)
        .filter(|n| (length3(*n) - 1.0).abs() < 1e-5)
        .ok_or_else(|| Error::invalid_input(format!("hair card: invalid {label}")))
}

impl HairCard {
    /// Evaluate a two-column ribbon with per-corner UVs. V increases with sampled arc length.
    /// The result is a baked definition, with no instance transform or live binding.
    ///
    /// # Errors
    /// Rejects missing or stale scalp faces, invalid parameters and degenerate or folded strips.
    pub fn evaluate(&self, scalp: &Mesh) -> Result<Mesh, Error> {
        let weights = self.barycentric;
        let sum = weights.iter().sum::<f32>();
        if !weights.iter().all(|w| (0.0..=1.0).contains(w)) || (sum - 1.0).abs() > 1e-5 {
            return Err(Error::invalid_input(
                "hair card: barycentric weights must be nonnegative and sum to one",
            ));
        }
        if !(2..=512).contains(&self.steps)
            || !self.twist_degrees.is_finite()
            || !self.widths.iter().all(|w| w.is_finite() && *w > 0.0)
        {
            return Err(Error::invalid_input(
                "hair card: expected 2..=512 steps, finite twist and positive full widths",
            ));
        }
        let face = scalp
            .face(FaceId(self.face))
            .ok_or_else(|| Error::invalid_input("hair card: missing scalp face"))?;
        if face.vertices != self.triangle.map(VertexId) {
            return Err(Error::invalid_input(
                "hair card: scalp triangle corner ids or order changed",
            ));
        }
        let vertex = |i| {
            scalp
                .position(VertexId(self.triangle[i]))
                .ok_or_else(|| Error::invalid_input("hair card: missing scalp vertex"))
        };
        let (a, b, c) = (vertex(0)?, vertex(1)?, vertex(2)?);
        let u = unit(sub3(b, a), "scalp edge")?;
        let normal = cross3(u, unit(sub3(c, a), "scalp edge")?);
        if length3(normal) < 1e-5 {
            return Err(Error::invalid_input("hair card: collinear scalp triangle"));
        }
        let n = unit(normal, "scalp triangle")?;
        let v = cross3(n, u);
        let local = |[x, y, z]: Vec3| add3(add3(scale3(u, x), scale3(v, y)), scale3(n, z));
        let root = add3(
            a,
            add3(
                scale3(sub3(b, a), weights[1] / sum),
                scale3(sub3(c, a), weights[2] / sum),
            ),
        );
        let [p1, p2, p3] = self.guide.map(local);
        let control = [[0.0; 3], p1, p2, p3];
        let mut samples = Vec::with_capacity(self.steps as usize + 1);
        let mut length = 0.0;
        let mut last = [0.0; 3];
        for i in 0..=self.steps {
            let t = i as f32 / self.steps as f32;
            let p = bezier_point(control, t)?;
            // Cubic derivative divided by three. Endpoint tangents do not depend on tessellation.
            let s = 1.0 - t;
            let derivative = add3(
                scale3(p1, s * s),
                add3(
                    scale3(sub3(p2, p1), 2.0 * s * t),
                    scale3(sub3(p3, p2), t * t),
                ),
            );
            let tangent = unit(derivative, "guide tangent")?;
            if i != 0 {
                let next = length + length3(sub3(p, last));
                if !next.is_finite() || next <= length {
                    return Err(Error::invalid_input("hair card: collapsed guide interval"));
                }
                length = next;
            }
            samples.push((p, tangent, length));
            last = p;
        }

        let mut mesh = Mesh::new();
        let mut previous = samples[0].1;
        let axis = unit(local(self.width_axis), "root width axis")?;
        if length3(cross3(axis, previous)) < 1e-5 {
            return Err(Error::invalid_input(
                "hair card: root width axis parallel to guide",
            ));
        }
        let mut side = unit(
            sub3(axis, scale3(previous, dot3(axis, previous))),
            "root width projection",
        )?;
        let mut prior: Option<(VertexId, VertexId, f32, f32, Vec3)> = None;
        for (p, tangent, at) in samples {
            // Transport without twist; apply the authored roll only to this cross-section.
            let [x, y, z] = cross3(previous, tangent);
            let w = 1.0 + dot3(previous, tangent);
            if w < 1e-5 {
                return Err(Error::invalid_input(
                    "hair card: guide reverses between samples",
                ));
            }
            side = (Quat { w, x, y, z }).rotate(side);
            side = unit(
                sub3(side, scale3(tangent, dot3(side, tangent))),
                "transported width",
            )?;
            previous = tangent;
            let along = at / length;
            let angle = along * self.twist_degrees;
            let roll = Quat::from_axis_angle(tangent, angle)
                .ok_or_else(|| Error::invalid_input("hair card: invalid twist axis"))?;
            let direction = roll.rotate(side);
            let width = self.widths[0] * (1.0 - along) + self.widths[1] * along;
            let offset = scale3(direction, width * 0.5);
            let centre = add3(root, p);
            let endpoints = [sub3(centre, offset), add3(centre, offset)];
            if !endpoints.iter().flatten().all(|x| x.is_finite()) {
                return Err(Error::invalid_input("hair card: non-finite edge"));
            }
            let [left, right] = endpoints.map(|p| mesh.add_vertex(p));
            let normal = cross3(direction, tangent);
            if let Some((l, r, start, old_angle, old_normal)) = prior {
                if (angle - old_angle).abs() >= 90.0 {
                    return Err(Error::invalid_input(
                        "hair card: twist per segment must be below 90 degrees",
                    ));
                }
                let uv0 = [0.0, start];
                let uv1 = [1.0, start];
                let uv2 = [0.0, along];
                let uv3 = [1.0, along];
                for (ids, uvs, normals) in [
                    (
                        [l, r, left],
                        [uv0, uv1, uv2],
                        [old_normal, old_normal, normal],
                    ),
                    (
                        [r, right, left],
                        [uv1, uv3, uv2],
                        [old_normal, normal, normal],
                    ),
                ] {
                    let face = mesh.add_face(&ids)?;
                    let geometric = mesh
                        .face_normal(face)
                        .ok_or_else(|| Error::invalid_input("hair card: collapsed face"))?;
                    if !normals.iter().all(|n| dot3(geometric, *n) > 0.0) {
                        return Err(Error::invalid_input(
                            "hair card: folded strip, adjust width, guide or sampling",
                        ));
                    }
                    for i in 0..3 {
                        mesh.set_corner_uv(face, i, uvs[i])?;
                        mesh.set_corner_normal(face, i, normals[i])?;
                    }
                }
            }
            prior = Some((left, right, along, angle, normal));
        }
        Ok(mesh)
    }
}
