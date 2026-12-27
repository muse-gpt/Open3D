//! Small affine transform helper shared by the static scene adapters.
//!
//! Matrices use column-vector convention: `p' = linear * p + translation`.
//! Sources whose own convention is row-vector or left-handed convert before
//! calling these helpers so every adapter feeds the document in one form.

#[derive(Clone, Copy, Debug)]
pub(crate) struct Transform {
    pub linear: [[f32; 3]; 3],
    pub translation: [f32; 3],
}

impl Transform {
    pub fn identity() -> Self {
        Self {
            linear: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            translation: [0.0; 3],
        }
    }

    pub fn from_rows(rows: [[f32; 3]; 3], translation: [f32; 3]) -> Self {
        Self {
            linear: [
                [rows[0][0], rows[1][0], rows[2][0]],
                [rows[0][1], rows[1][1], rows[2][1]],
                [rows[0][2], rows[1][2], rows[2][2]],
            ],
            translation,
        }
    }

    pub fn translation_only(translation: [f32; 3]) -> Self {
        Self { translation, ..Self::identity() }
    }

    pub fn scale(scale: [f32; 3]) -> Self {
        Self {
            linear: [[scale[0], 0.0, 0.0], [0.0, scale[1], 0.0], [0.0, 0.0, scale[2]]],
            translation: [0.0; 3],
        }
    }

    pub fn rotation_axis_angle(axis: [f32; 3], radians: f32) -> Self {
        let length = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
        if length <= 1.0e-12 || !radians.is_finite() {
            return Self::identity();
        }
        let (x, y, z) = (axis[0] / length, axis[1] / length, axis[2] / length);
        let (s, c) = radians.sin_cos();
        let t = 1.0 - c;
        Self {
            linear: [
                [t * x * x + c, t * x * y - s * z, t * x * z + s * y],
                [t * x * y + s * z, t * y * y + c, t * y * z - s * x],
                [t * x * z - s * y, t * y * z + s * x, t * z * z + c],
            ],
            translation: [0.0; 3],
        }
    }

    /// Returns `self * child` (apply `child` first, then `self`).
    pub fn compose(&self, child: &Self) -> Self {
        let mut linear = [[0.0f32; 3]; 3];
        for row in 0..3 {
            for column in 0..3 {
                linear[row][column] =
                    (0..3).map(|k| self.linear[row][k] * child.linear[k][column]).sum();
            }
        }
        let moved = self.apply_linear(child.translation);
        Self {
            linear,
            translation: [
                moved[0] + self.translation[0],
                moved[1] + self.translation[1],
                moved[2] + self.translation[2],
            ],
        }
    }

    pub fn apply_linear(&self, point: [f32; 3]) -> [f32; 3] {
        [
            self.linear[0][0] * point[0] + self.linear[0][1] * point[1] + self.linear[0][2] * point[2],
            self.linear[1][0] * point[0] + self.linear[1][1] * point[1] + self.linear[1][2] * point[2],
            self.linear[2][0] * point[0] + self.linear[2][1] * point[1] + self.linear[2][2] * point[2],
        ]
    }

    pub fn apply_point(&self, point: [f32; 3]) -> [f32; 3] {
        let moved = self.apply_linear(point);
        [
            moved[0] + self.translation[0],
            moved[1] + self.translation[1],
            moved[2] + self.translation[2],
        ]
    }

    pub fn determinant(&self) -> f32 {
        let m = self.linear;
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    }

    /// Transforms a normal by the inverse transpose of the linear part.
    pub fn apply_normal(&self, normal: [f32; 3]) -> [f32; 3] {
        let m = self.linear;
        let det = self.determinant();
        if det.abs() <= 1.0e-12 {
            return normalize(self.apply_linear(normal));
        }
        let cofactor = [
            [
                m[1][1] * m[2][2] - m[1][2] * m[2][1],
                -(m[1][0] * m[2][2] - m[1][2] * m[2][0]),
                m[1][0] * m[2][1] - m[1][1] * m[2][0],
            ],
            [
                -(m[0][1] * m[2][2] - m[0][2] * m[2][1]),
                m[0][0] * m[2][2] - m[0][2] * m[2][0],
                -(m[0][0] * m[2][1] - m[0][1] * m[2][0]),
            ],
            [
                m[0][1] * m[1][2] - m[0][2] * m[1][1],
                -(m[0][0] * m[1][2] - m[0][2] * m[1][0]),
                m[0][0] * m[1][1] - m[0][1] * m[1][0],
            ],
        ];
        // inverse = cofactor^T / det, then inverse transpose = cofactor / det.
        let result = [
            (cofactor[0][0] * normal[0] + cofactor[0][1] * normal[1] + cofactor[0][2] * normal[2]) / det,
            (cofactor[1][0] * normal[0] + cofactor[1][1] * normal[1] + cofactor[1][2] * normal[2]) / det,
            (cofactor[2][0] * normal[0] + cofactor[2][1] * normal[1] + cofactor[2][2] * normal[2]) / det,
        ];
        normalize(result)
    }

    /// Mirrors Z in place (used by left-handed Y-up sources).
    pub fn mirror_z_position(point: [f32; 3]) -> [f32; 3] {
        [point[0], point[1], -point[2]]
    }
}

/// Normalizes a vector if finite and non-zero; otherwise returns `fallback`.
pub(crate) fn normalize_or(vector: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let length = (vector[0] * vector[0] + vector[1] * vector[1] + vector[2] * vector[2]).sqrt();
    if length.is_finite() && length > 1.0e-12 {
        [vector[0] / length, vector[1] / length, vector[2] / length]
    } else {
        fallback
    }
}

pub(crate) fn normalize(vector: [f32; 3]) -> [f32; 3] {
    normalize_or(vector, [0.0, 1.0, 0.0])
}