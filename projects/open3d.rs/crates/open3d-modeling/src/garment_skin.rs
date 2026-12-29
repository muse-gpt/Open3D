//! 服装独立权重与骨骼形变：服装顶点使用自己的权重表跟随骨骼蒙皮，
//! 不继承身体皮肤权重；世界位置按绑定帧到当前帧的刚体变换线性混合。

use std::collections::BTreeMap;

use media_types::Error;

use crate::garment_geometry::FittedGarmentMesh;

/// 一根参与服装蒙皮的骨骼：绑定帧与当前帧均为世界空间刚体正交架。
#[derive(Debug, Clone, PartialEq)]
pub struct GarmentSkinBone {
    /// 骨骼名，权重按此名引用。
    pub name: String,
    /// 绑定姿态下的骨骼原点，单位毫米。
    pub bind_origin: [f32; 3],
    /// 绑定姿态下的骨骼正交轴，按行排列。
    pub bind_axes: [[f32; 3]; 3],
    /// 当前姿态下的骨骼原点，单位毫米。
    pub pose_origin: [f32; 3],
    /// 当前姿态下的骨骼正交轴，按行排列。
    pub pose_axes: [[f32; 3]; 3],
}

/// 服装顶点对一根骨骼的权重。
#[derive(Debug, Clone, PartialEq)]
pub struct GarmentSkinWeight {
    /// 目标骨骼名。
    pub bone: String,
    /// 权重，同一顶点各权重非负且和为 1。
    pub weight: f32,
}

/// 服装独立的蒙皮权重表。
#[derive(Debug, Clone, PartialEq)]
pub struct GarmentSkin {
    /// 参与蒙皮的骨骼。
    pub bones: Vec<GarmentSkinBone>,
    /// 按服装顶点下标排列的权重列表，长度等于服装顶点数。
    pub weights: Vec<Vec<GarmentSkinWeight>>,
}

/// 蒙皮后的服装几何读数。
#[derive(Debug, Clone, PartialEq)]
pub struct SkinnedGarmentMesh {
    /// 服装源 id。
    pub pattern: String,
    /// 服装源修订。
    pub pattern_revision: String,
    /// 身体拓扑 id。
    pub topology: String,
    /// 身体映射修订。
    pub body_revision: String,
    /// 蒙皮后的世界坐标顶点。
    pub vertices: Vec<[f32; 3]>,
    /// 与源一致的三角连接关系。
    pub triangles: Vec<[u32; 3]>,
    /// 每个顶点参与混合的权重之和，用于核对权重表未被静默归一化。
    pub weight_sums: Vec<f32>,
}

fn validate_frame(origin: [f32; 3], axes: [[f32; 3]; 3], label: &str, name: &str) -> Result<(), Error> {
    if origin.iter().any(|value| !value.is_finite()) || axes.iter().flatten().any(|value| !value.is_finite()) {
        return Err(Error::invalid_input(format!(
            "garment skin: bone `{name}` {label} frame is not finite"
        )));
    }
    for row in 0..3 {
        for column in 0..3 {
            let dot = (0..3).map(|k| axes[row][k] * axes[column][k]).sum::<f32>();
            let expected = if row == column { 1.0 } else { 0.0 };
            if (dot - expected).abs() > 1e-4 {
                return Err(Error::invalid_input(format!(
                    "garment skin: bone `{name}` {label} axes are not orthonormal"
                )));
            }
        }
    }
    let determinant = axes[0][0] * (axes[1][1] * axes[2][2] - axes[1][2] * axes[2][1])
        - axes[0][1] * (axes[1][0] * axes[2][2] - axes[1][2] * axes[2][0])
        + axes[0][2] * (axes[1][0] * axes[2][1] - axes[1][1] * axes[2][0]);
    if (determinant - 1.0).abs() > 1e-4 {
        return Err(Error::invalid_input(format!(
            "garment skin: bone `{name}` {label} frame must be right-handed (determinant {determinant})"
        )));
    }
    Ok(())
}

fn transform(bone: &GarmentSkinBone, point: [f32; 3]) -> [f32; 3] {
    let delta = [
        point[0] - bone.bind_origin[0],
        point[1] - bone.bind_origin[1],
        point[2] - bone.bind_origin[2],
    ];
    let local = [
        bone.bind_axes[0][0] * delta[0] + bone.bind_axes[0][1] * delta[1] + bone.bind_axes[0][2] * delta[2],
        bone.bind_axes[1][0] * delta[0] + bone.bind_axes[1][1] * delta[1] + bone.bind_axes[1][2] * delta[2],
        bone.bind_axes[2][0] * delta[0] + bone.bind_axes[2][1] * delta[1] + bone.bind_axes[2][2] * delta[2],
    ];
    [
        bone.pose_origin[0] + bone.pose_axes[0][0] * local[0] + bone.pose_axes[0][1] * local[1] + bone.pose_axes[0][2] * local[2],
        bone.pose_origin[1] + bone.pose_axes[1][0] * local[0] + bone.pose_axes[1][1] * local[1] + bone.pose_axes[1][2] * local[2],
        bone.pose_origin[2] + bone.pose_axes[2][0] * local[0] + bone.pose_axes[2][1] * local[1] + bone.pose_axes[2][2] * local[2],
    ]
}

/// 用服装自己的权重表对已贴合服装网格做线性混合骨骼蒙皮。
///
/// # Errors
/// 骨骼帧非正交/非右手系、权重数量与顶点数不符、权重为负/非有限、同一顶点重复骨骼、
/// 引用未声明骨骼或权重和不为 1 时拒绝。
pub fn skin_garment_mesh(fitted: &FittedGarmentMesh, skin: &GarmentSkin) -> Result<SkinnedGarmentMesh, Error> {
    let mut bones: BTreeMap<&str, &GarmentSkinBone> = BTreeMap::new();
    for bone in &skin.bones {
        if bone.name.is_empty() {
            return Err(Error::invalid_input("garment skin: bone name is empty"));
        }
        if bones.insert(bone.name.as_str(), bone).is_some() {
            return Err(Error::invalid_input(format!(
                "garment skin: bone `{}` is declared more than once",
                bone.name
            )));
        }
        validate_frame(bone.bind_origin, bone.bind_axes, "bind", &bone.name)?;
        validate_frame(bone.pose_origin, bone.pose_axes, "pose", &bone.name)?;
    }
    if skin.weights.len() != fitted.vertices.len() {
        return Err(Error::invalid_input(format!(
            "garment skin: `{}` has {} vertices but {} weight lists",
            fitted.pattern,
            fitted.vertices.len(),
            skin.weights.len()
        )));
    }
    let mut vertices = Vec::with_capacity(fitted.vertices.len());
    let mut weight_sums = Vec::with_capacity(fitted.vertices.len());
    for (index, (point, influences)) in fitted.vertices.iter().zip(&skin.weights).enumerate() {
        if influences.is_empty() {
            return Err(Error::invalid_input(format!(
                "garment skin: vertex {index} has no bone influence"
            )));
        }
        if influences.len() > 8 {
            return Err(Error::invalid_input(format!(
                "garment skin: vertex {index} has {} influences, at most 8 are supported",
                influences.len()
            )));
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut blended = [0.0f32; 3];
        let mut total = 0.0f32;
        for influence in influences {
            let Some(bone) = bones.get(influence.bone.as_str()) else {
                return Err(Error::invalid_input(format!(
                    "garment skin: vertex {index} references missing bone `{}`",
                    influence.bone
                )));
            };
            if !seen.insert(influence.bone.as_str()) {
                return Err(Error::invalid_input(format!(
                    "garment skin: vertex {index} lists bone `{}` more than once",
                    influence.bone
                )));
            }
            if !influence.weight.is_finite() || influence.weight < 0.0 {
                return Err(Error::invalid_input(format!(
                    "garment skin: vertex {index} bone `{}` weight must be finite and nonnegative",
                    influence.bone
                )));
            }
            let moved = transform(bone, *point);
            for axis in 0..3 {
                blended[axis] += moved[axis] * influence.weight;
            }
            total += influence.weight;
        }
        if (total - 1.0).abs() > 1e-4 {
            return Err(Error::invalid_input(format!(
                "garment skin: vertex {index} weights must sum to one (got {total})"
            )));
        }
        if blended.iter().any(|value| !value.is_finite()) {
            return Err(Error::invalid_input(format!(
                "garment skin: vertex {index} produced a non-finite position"
            )));
        }
        vertices.push(blended);
        weight_sums.push(total);
    }
    Ok(SkinnedGarmentMesh {
        pattern: fitted.pattern.clone(),
        pattern_revision: fitted.pattern_revision.clone(),
        topology: fitted.topology.clone(),
        body_revision: fitted.body_revision.clone(),
        vertices,
        triangles: fitted.triangles.clone(),
        weight_sums,
    })
}