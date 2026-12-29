//! 头发小引擎纯代码内核：持久发根重绑、弧长重采样与长度锁区、发束层偏移与运动代理。
//!
//! 发根以头皮三角形角点 id 与重心坐标持久保存；拓扑重排或面序号变化时按同一组角点
//! 重绑重心坐标。发束中心线从三次贝塞尔导引按弧长重采样，长度锁区直接截断到锁定长度。

use geometry::{Quat, Vec3, add3, cross3, dot3, normalize3, scale3, sub3};
use media_mesh::surface::bezier_point;
use media_types::Error;

/// 头皮控制网格：顶点坐标与三角形顶点索引。
#[derive(Debug, Clone, PartialEq)]
pub struct HairScalpMesh {
    /// 顶点坐标，单位毫米。
    pub positions: Vec<Vec3>,
    /// 三角形顶点索引。
    pub triangles: Vec<[u32; 3]>,
}

/// 一个持久发根与导引发束。
#[derive(Debug, Clone, PartialEq)]
pub struct HairStrandRoot {
    /// 发束名，结果内唯一。
    pub name: String,
    /// 当前绑定的面序号；重绑时按三角形角点集合校验。
    pub face: u32,
    /// 期望绑定的三角形角点 id。
    pub triangle: [u32; 3],
    /// 重心坐标，与 `triangle` 角点顺序对应。
    pub barycentric: Vec3,
    /// 三个贝塞尔控制柄相对发根的头皮局部坐标（AB、法线×AB、法线）。
    pub guide: [Vec3; 3],
    /// 纵向采样段数，2..=512。
    pub steps: u32,
    /// 可选的长度锁区（毫米）；为空时保留全长发束。
    pub lock_length_mm: Option<f32>,
    /// 沿头皮法线的层偏移，单位毫米。
    pub layer_offset_mm: f32,
    /// 发根宽度方向（头皮局部坐标）。
    pub width_axis: Vec3,
    /// 发根与发梢的全宽，单位毫米。
    pub widths: [f32; 2],
    /// 沿切线方向的右手扭转总角度（度）。
    pub twist_degrees: f32,
    /// 分叉出的子发束数量，1..=8。
    pub splits: u32,
    /// 发梢处相邻子发束的横向间距，单位毫米。
    pub split_spread_mm: f32,
    /// 语义区域名（如头顶、刘海、侧发）。
    pub region: String,
    /// 叠压绘制顺序：数值小的先画（位于下层），相同值保持输入顺序。
    pub overlap_order: i32,
}

/// 两段运动代理链。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HairMotionProxy {
    /// 发根点。
    pub root: Vec3,
    /// 弧长中点。
    pub mid: Vec3,
    /// 发梢点。
    pub tip: Vec3,
}

/// 一根子发束的真实带状网格与中心线。
#[derive(Debug, Clone, PartialEq)]
pub struct HairRibbonMesh {
    /// 子发束序号，从 0 开始。
    pub child_index: u32,
    /// 该子发束的中心线。
    pub points: Vec<Vec3>,
    /// 带状网格顶点，按中心线每点左右两列排列。
    pub vertices: Vec<Vec3>,
    /// 带状网格三角形索引。
    pub faces: Vec<[u32; 3]>,
    /// 本体根区的单位法线，与三角形绕序一致。
    pub normals: Vec<Vec3>,
    /// 每顶点 UV：U 横跨发带宽（左 0、右 1），V 沿弧长归一化（根 0、梢 1）。
    pub uvs: Vec<[f32; 2]>,
    /// 中心线每点的单位发流方向（切线）。
    pub flow: Vec<Vec3>,
    /// 实际中心线弧长，单位毫米。
    pub arc_length_mm: f32,
    /// 两段运动代理。
    pub proxy: HairMotionProxy,
}

/// 一根发束的求值结果。
#[derive(Debug, Clone, PartialEq)]
pub struct HairStrandSample {
    /// 发束名。
    pub name: String,
    /// 区域名。
    pub region: String,
    /// 重绑后的面序号。
    pub face: u32,
    /// 重绑后的三角形角点顺序。
    pub triangle: [u32; 3],
    /// 重绑后的重心坐标。
    pub barycentric: Vec3,
    /// 主子发束的中心线点，数量为 `steps + 1`。
    pub points: Vec<Vec3>,
    /// 主子发束的实际中心线弧长，单位毫米。
    pub arc_length_mm: f32,
    /// 主子发束的两段运动代理。
    pub proxy: HairMotionProxy,
    /// 全部子发束（含未分叉时的 1 根主发束）的真实带状网格。
    pub children: Vec<HairRibbonMesh>,
}

/// 头发小引擎一次求值结果。
#[derive(Debug, Clone, PartialEq)]
pub struct HairEngineResult {
    /// 每根发束的结果，与输入顺序一致。
    pub strands: Vec<HairStrandSample>,
    /// 发束下标按叠压顺序（`overlap_order` 升序、同值按输入顺序）排列的绘制序列。
    pub render_order: Vec<u32>,
}

fn unit(v: Vec3, label: &str) -> Result<Vec3, Error> {
    normalize3(v)
        .filter(|n| (n[0] * n[0] + n[1] * n[1] + n[2] * n[2] - 1.0).abs() < 1e-4)
        .ok_or_else(|| Error::invalid_input(format!("hair engine: invalid {label}")))
}

fn scalp_frame(mesh: &HairScalpMesh, triangle: [u32; 3]) -> Result<(Vec3, Vec3, Vec3, Vec3, Vec3, Vec3), Error> {
    let mut positions = [[0.0; 3]; 3];
    for corner in 0..3 {
        let index = triangle[corner] as usize;
        let Some(position) = mesh.positions.get(index) else {
            return Err(Error::invalid_input(format!(
                "hair engine: triangle corner {} references missing scalp vertex {index}",
                corner
            )));
        };
        positions[corner] = *position;
    }
    let (a, b, c) = (positions[0], positions[1], positions[2]);
    let u = unit(sub3(b, a), "scalp edge")?;
    let normal = cross3(u, unit(sub3(c, a), "scalp edge")?);
    if normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2] < 1e-8 {
        return Err(Error::invalid_input("hair engine: collinear scalp triangle"));
    }
    let n = unit(normal, "scalp triangle")?;
    let v = cross3(n, u);
    Ok((a, b, c, u, v, n))
}

fn map_triangle(mesh: &HairScalpMesh, root: &HairStrandRoot) -> Result<(u32, [u32; 3], Vec3), Error> {
    let mut matches = Vec::new();
    for (index, triangle) in mesh.triangles.iter().enumerate() {
        let mut matched = true;
        for wanted in root.triangle {
            if !triangle.contains(&wanted) {
                matched = false;
                break;
            }
        }
        if matched {
            matches.push((index as u32, *triangle));
        }
    }
    if matches.is_empty() {
        return Err(Error::invalid_input(format!(
            "hair root `{}`: scalp triangle {:?} no longer exists",
            root.name, root.triangle
        ))
        .with_context("hair_root", root.name.clone()));
    }
    if matches.len() > 1 {
        return Err(Error::invalid_input(format!(
            "hair root `{}`: scalp triangle {:?} is ambiguous across {} faces",
            root.name,
            root.triangle,
            matches.len()
        ))
        .with_context("hair_root", root.name.clone()));
    }
    let (face, triangle) = matches[0];
    let mut remapped = [0.0f32; 3];
    for new_corner in 0..3 {
        let Some(old_corner) = root.triangle.iter().position(|&id| id == triangle[new_corner]) else {
            return Err(Error::invalid_input(format!(
                "hair root `{}`: triangle corner id {} is missing from rebound face",
                root.name, triangle[new_corner]
            )));
        };
        remapped[new_corner] = root.barycentric[old_corner];
    }
    Ok((face, triangle, remapped))
}

fn arc_table(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, samples: usize) -> (Vec<f32>, Vec<Vec3>) {
    let mut points = Vec::with_capacity(samples + 1);
    let mut lengths = Vec::with_capacity(samples + 1);
    let mut total = 0.0f32;
    let control = [p0, p1, p2, p3];
    let mut last = p0;
    for index in 0..=samples {
        let t = index as f32 / samples as f32;
        let point = bezier_point(control, t).unwrap_or(p0);
        if index > 0 {
            let delta = sub3(point, last);
            total += (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
        }
        points.push(point);
        lengths.push(total);
        last = point;
    }
    (lengths, points)
}

fn parameter_at_length(lengths: &[f32], length: f32) -> f32 {
    let last = lengths.len() - 1;
    if length <= 0.0 {
        return 0.0;
    }
    if length >= lengths[last] {
        return 1.0;
    }
    let mut low = 0usize;
    let mut high = last;
    while low + 1 < high {
        let mid = (low + high) / 2;
        if lengths[mid] <= length {
            low = mid;
        } else {
            high = mid;
        }
    }
    let span = lengths[high] - lengths[low];
    let fraction = if span > 1e-9 { (length - lengths[low]) / span } else { 0.0 };
    (low as f32 + fraction) / last as f32
}

fn ribbon_mesh(
    root_name: &str,
    child_index: u32,
    centerline: &[Vec3],
    side_axis: Vec3,
    widths: [f32; 2],
    twist_degrees: f32,
    lateral_mm: f32,
) -> Result<(Vec<Vec3>, Vec<[u32; 3]>, Vec<Vec3>, Vec<[f32; 2]>, Vec<Vec3>), Error> {
    let count = centerline.len();
    let mut tangents = Vec::with_capacity(count);
    for index in 0..count {
        let previous = centerline[index.saturating_sub(1)];
        let next = centerline[(index + 1).min(count - 1)];
        let tangent = unit(sub3(next, previous), "strand tangent")?;
        tangents.push(tangent);
    }
    let mut side = unit(
        sub3(side_axis, scale3(tangents[0], dot3(side_axis, tangents[0]))),
        "root width projection",
    )?;
    let mut vertices = Vec::with_capacity(count * 2);
    let mut faces = Vec::with_capacity((count - 1) * 2);
    let mut normals = Vec::with_capacity(count * 2);
    let mut uvs = Vec::with_capacity(count * 2);
    let mut cumulative = Vec::with_capacity(count);
    let mut total_arc = 0.0f32;
    for index in 0..count {
        if index > 0 {
            let delta = sub3(centerline[index], centerline[index - 1]);
            total_arc += (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
        }
        cumulative.push(total_arc);
    }
    let mut previous_tangent = tangents[0];
    let mut previous_angle = 0.0f32;
    for index in 0..count {
        let tangent = tangents[index];
        if index > 0 {
            let cross = cross3(previous_tangent, tangent);
            let w = 1.0 + dot3(previous_tangent, tangent);
            if w < 1e-5 {
                return Err(Error::invalid_input(format!(
                    "hair engine: strand `{root_name}` reverses between samples"
                )));
            }
            side = (Quat { w, x: cross[0], y: cross[1], z: cross[2] }).rotate(side);
            side = unit(
                sub3(side, scale3(tangent, dot3(side, tangent))),
                "transported width",
            )?;
        }
        previous_tangent = tangent;
        let along = index as f32 / (count - 1) as f32;
        let angle = along * twist_degrees;
        if (angle - previous_angle).abs() >= 90.0 {
            return Err(Error::invalid_input(format!(
                "hair engine: strand `{root_name}` twist per segment must be below 90 degrees"
            )));
        }
        previous_angle = angle;
        let roll = Quat::from_axis_angle(tangent, angle)
            .ok_or_else(|| Error::invalid_input(format!("hair engine: strand `{root_name}` has an invalid twist axis")))?;
        let direction = roll.rotate(side);
        let width = widths[0] * (1.0 - along) + widths[1] * along;
        let offset = scale3(direction, width * 0.5);
        let center = add3(centerline[index], scale3(direction, lateral_mm * along));
        let left = add3(center, scale3(offset, -1.0));
        let right = add3(center, offset);
        if left.iter().chain(right.iter()).any(|value| !value.is_finite()) {
            return Err(Error::invalid_input(format!("hair engine: strand `{root_name}` produced a non-finite vertex")));
        }
        let normal = unit(cross3(direction, tangent), "ribbon normal")?;
        let v = if total_arc > 1e-6 { cumulative[index] / total_arc } else { 0.0 };
        vertices.push(left);
        vertices.push(right);
        normals.push(normal);
        normals.push(normal);
        uvs.push([0.0, v]);
        uvs.push([1.0, v]);
        if index > 0 {
            let base = (index as u32 - 1) * 2;
            faces.push([base, base + 1, base + 2]);
            faces.push([base + 1, base + 3, base + 2]);
        }
    }
    let _ = child_index;
    Ok((vertices, faces, normals, uvs, tangents))
}

/// 重绑发根并求值中心线、长度锁区与两段运动代理。
///
/// 发根按三角形角点 id 集合匹配新头皮；重心坐标随角点顺序重排；同名发束拒绝。
pub fn evaluate_hair_engine(scalp: &HairScalpMesh, roots: &[HairStrandRoot]) -> Result<HairEngineResult, Error> {
    let mut seen = std::collections::BTreeSet::new();
    let mut strands = Vec::with_capacity(roots.len());
    let mut orders: Vec<(i32, u32)> = Vec::with_capacity(roots.len());
    for root in roots {
        if root.name.is_empty() {
            return Err(Error::invalid_input("hair engine: strand name is empty"));
        }
        if !seen.insert(root.name.as_str()) {
            return Err(Error::invalid_input(format!(
                "hair engine: strand `{}` is declared more than once",
                root.name
            )));
        }
        if !(2..=512).contains(&root.steps) {
            return Err(Error::invalid_input(format!(
                "hair engine: strand `{}` expected 2..=512 steps",
                root.name
            )));
        }
        if !root.layer_offset_mm.is_finite() {
            return Err(Error::invalid_input(format!(
                "hair engine: strand `{}` layer offset is not finite",
                root.name
            )));
        }
        if !root.widths[0].is_finite()
            || !root.widths[1].is_finite()
            || root.widths[0] <= 0.0
            || root.widths[1] <= 0.0
            || !root.twist_degrees.is_finite()
            || !root.split_spread_mm.is_finite()
            || !(1..=8).contains(&root.splits)
            || root.width_axis.iter().any(|value| !value.is_finite())
        {
            return Err(Error::invalid_input(format!(
                "hair engine: strand `{}` needs positive widths, finite twist/spread, 1..=8 splits and a finite width axis",
                root.name
            )));
        }
        if root.guide.iter().flatten().any(|value| !value.is_finite())
            || root.barycentric.iter().any(|value| !value.is_finite() || *value < 0.0)
        {
            return Err(Error::invalid_input(format!(
                "hair engine: strand `{}` guide or barycentric is invalid",
                root.name
            )));
        }
        let bary_sum: f32 = root.barycentric.iter().sum();
        if (bary_sum - 1.0).abs() > 1e-4 {
            return Err(Error::invalid_input(format!(
                "hair engine: strand `{}` barycentric must sum to one",
                root.name
            )));
        }
        let (face, triangle, barycentric) = map_triangle(scalp, root)?;
        let (a, b, c, u, v, n) = scalp_frame(scalp, triangle)?;
        let root_point = add3(
            a,
            add3(
                scale3(sub3(b, a), barycentric[1] / bary_sum),
                scale3(sub3(c, a), barycentric[2] / bary_sum),
            ),
        );
        let local = |[x, y, z]: Vec3| {
            add3(
                add3(scale3(u, x), scale3(v, y)),
                scale3(n, z + root.layer_offset_mm),
            )
        };
        let [p1, p2, p3] = root.guide.map(local);
        let p0 = add3(root_point, scale3(n, root.layer_offset_mm));
        let p1 = add3(root_point, p1);
        let p2 = add3(root_point, p2);
        let p3 = add3(root_point, p3);

        let dense = (root.steps as usize * 8).max(512);
        let (lengths, _) = arc_table(p0, p1, p2, p3, dense);
        let full_length = lengths[dense];
        if !full_length.is_finite() || full_length <= 1e-6 {
            return Err(Error::invalid_input(format!(
                "hair engine: strand `{}` guide has zero length",
                root.name
            )));
        }
        let target = match root.lock_length_mm {
            Some(lock) => {
                if !lock.is_finite() || lock <= 0.0 {
                    return Err(Error::invalid_input(format!(
                        "hair engine: strand `{}` lock length must be positive and finite",
                        root.name
                    )));
                }
                if lock > full_length + 1e-4 {
                    return Err(Error::invalid_input(format!(
                        "hair engine: strand `{}` lock length {lock} mm exceeds guide length {full_length} mm",
                        root.name
                    )));
                }
                lock.min(full_length)
            }
            None => full_length,
        };
        let control = [p0, p1, p2, p3];
        let mut points = Vec::with_capacity(root.steps as usize + 1);
        let mut arc_length_mm = 0.0f32;
        let mut last = p0;
        for index in 0..=root.steps {
            let wanted = target * index as f32 / root.steps as f32;
            let t = parameter_at_length(&lengths, wanted);
            let point = bezier_point(control, t)?;
            if index > 0 {
                let delta = sub3(point, last);
                arc_length_mm += (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
            }
            points.push(point);
            last = point;
        }
        let mid_index = root.steps as usize / 2;
        let proxy = HairMotionProxy {
            root: points[0],
            mid: points[mid_index],
            tip: points[root.steps as usize],
        };
        let side_axis = add3(
            add3(scale3(u, root.width_axis[0]), scale3(v, root.width_axis[1])),
            scale3(n, root.width_axis[2]),
        );
        let mut children = Vec::with_capacity(root.splits as usize);
        for child in 0..root.splits {
            let lateral = (child as f32 - (root.splits - 1) as f32 * 0.5) * root.split_spread_mm;
            let (vertices, faces, normals, uvs, flow) = ribbon_mesh(
                &root.name,
                child,
                &points,
                side_axis,
                root.widths,
                root.twist_degrees,
                lateral,
            )?;
            let child_points = vertices
                .chunks_exact(2)
                .map(|pair| scale3(add3(pair[0], pair[1]), 0.5))
                .collect();
            children.push(HairRibbonMesh {
                child_index: child,
                points: child_points,
                vertices,
                faces,
                normals,
                uvs,
                flow,
                arc_length_mm,
                proxy,
            });
        }
        orders.push((root.overlap_order, strands.len() as u32));
        strands.push(HairStrandSample {
            name: root.name.clone(),
            region: root.region.clone(),
            face,
            triangle,
            barycentric,
            points,
            arc_length_mm,
            proxy,
            children,
        });
    }
    orders.sort_by_key(|&(order, index)| (order, index));
    let render_order = orders.into_iter().map(|(_, index)| index).collect();
    Ok(HairEngineResult { strands, render_order })
}