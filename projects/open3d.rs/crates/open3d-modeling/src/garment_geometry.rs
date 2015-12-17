//! 服装几何适配：同一份服装网格源按语义区域与拟合包络生成实际顶点，测试从
//! 输出几何读回松量、层序和肩线变化，而不是信任拟合函数自己的报告。

use std::collections::BTreeMap;

use media_types::Error;

use crate::garment::{fit_garment, BodyFamily, BodyMap, FittedGarment, GarmentPattern};

/// 一份服装网格源中的顶点绑定：要么绑定语义锚点，要么绑定贴合区域环。
#[derive(Debug, Clone, PartialEq)]
pub struct GarmentMeshVertex {
    /// 绑定到拟合锚点名；为空时按区域包络求点。
    pub anchor: Option<String>,
    /// 绑定到贴合区域名；为空时按锚点偏移求点。
    pub region: Option<String>,
    /// 锚点局部偏移（毫米），或区域环上的方向分量与纵向偏移。
    pub local: [f32; 3],
    /// 所选层序；为空时取该区域最外层拟合。
    pub order: Option<u32>,
    /// 是否为内层壳；内层用 inner_mm，外层用 outer_mm。
    pub inner: bool,
}

/// 一份共享的服装网格源；所有身体族成员复用同一份顶点连接关系。
#[derive(Debug, Clone, PartialEq)]
pub struct GarmentMeshSource {
    /// 服装源 id。
    pub id: String,
    /// 服装源修订。
    pub revision: String,
    /// 目标族接口版本。
    pub interface_version: u32,
    /// 源顶点绑定。
    pub vertices: Vec<GarmentMeshVertex>,
    /// 三角形索引，验证连接关系在不同身体拓扑间保持同一份源。
    pub triangles: Vec<[u32; 3]>,
}

/// 按某具身体和共享版型派生出的真实服装几何。
#[derive(Debug, Clone, PartialEq)]
pub struct FittedGarmentMesh {
    /// 服装源 id。
    pub pattern: String,
    /// 服装源修订。
    pub pattern_revision: String,
    /// 身体拓扑 id。
    pub topology: String,
    /// 身体映射修订。
    pub body_revision: String,
    /// 派生后的实际世界坐标顶点。
    pub vertices: Vec<[f32; 3]>,
    /// 三角连接关系，与源保持一致。
    pub triangles: Vec<[u32; 3]>,
}

fn add_axes(anchor: [f32; 3], axes: [[f32; 3]; 3], local: [f32; 3]) -> [f32; 3] {
    let mut point = anchor;
    for axis in 0..3 {
        for component in 0..3 {
            point[component] += axes[axis][component] * local[axis];
        }
    }
    point
}

/// 把一份共享服装源拟合到一具身体上，产出可读回的真实几何顶点。
///
/// # Errors
/// 接口版本不匹配、顶点绑定缺失或三角形越界时拒绝。
pub fn fit_garment_mesh(
    family: &BodyFamily,
    body: &BodyMap,
    pattern: &GarmentPattern,
    source: &GarmentMeshSource,
) -> Result<FittedGarmentMesh, Error> {
    if source.interface_version != family.interface_version {
        return Err(Error::invalid_input(format!(
            "garment mesh `{}` targets interface version {}, family `{}` is version {}",
            source.id, source.interface_version, family.id, family.interface_version
        ))
        .with_context("garment", source.id.clone())
        .with_context("interface", source.interface_version.to_string()));
    }
    let fitted: FittedGarment = fit_garment(family, body, pattern)?;
    let anchors: BTreeMap<&str, &crate::garment::FittedAnchor> = fitted
        .anchors
        .iter()
        .map(|anchor| (anchor.name.as_str(), anchor))
        .collect();
    let mut regions: BTreeMap<&str, &crate::garment::FittedRegion> = BTreeMap::new();
    let mut layered_regions: BTreeMap<(&str, u32), &crate::garment::FittedRegion> = BTreeMap::new();
    for region in &fitted.regions {
        regions.insert(region.region.as_str(), region);
        layered_regions.insert((region.region.as_str(), region.order), region);
    }
    let mut vertices = Vec::with_capacity(source.vertices.len());
    for (index, vertex) in source.vertices.iter().enumerate() {
        if vertex.anchor.is_some() && vertex.region.is_some() {
            return Err(Error::invalid_input(format!(
                "garment mesh `{}` vertex {index} binds both an anchor and a region",
                source.id
            ))
            .with_context("garment", source.id.clone()));
        }
        if vertex.local.iter().any(|value| !value.is_finite()) {
            return Err(Error::invalid_input(format!(
                "garment mesh `{}` vertex {index} local offset must be finite",
                source.id
            ))
            .with_context("garment", source.id.clone()));
        }
        let point = if let Some(anchor_name) = &vertex.anchor {
            let Some(anchor) = anchors.get(anchor_name.as_str()) else {
                return Err(Error::invalid_input(format!(
                    "garment mesh `{}` vertex {index} needs missing anchor `{anchor_name}`",
                    source.id
                ))
                .with_context("garment", source.id.clone())
                .with_context("anchor", anchor_name.clone()));
            };
            add_axes(anchor.point, anchor.axes, vertex.local)
        }
        else if let Some(region_name) = &vertex.region {
            let Some(region) = body.regions.get(region_name) else {
                return Err(Error::invalid_input(format!(
                    "garment mesh `{}` vertex {index} needs missing body region `{region_name}`",
                    source.id
                ))
                .with_context("garment", source.id.clone())
                .with_context("region", region_name.clone()));
            };
            let fitted_region = match vertex.order {
                Some(order) => layered_regions.get(&(region_name.as_str(), order)).copied(),
                None => regions.get(region_name.as_str()).copied(),
            };
            let Some(fitted_region) = fitted_region else {
                return Err(Error::invalid_input(format!(
                    "garment mesh `{}` vertex {index} needs fitted region `{region_name}`",
                    source.id
                ))
                .with_context("garment", source.id.clone())
                .with_context("region", region_name.clone()));
            };
            let radius = if vertex.inner { fitted_region.inner_mm } else { fitted_region.outer_mm };
            let local = [vertex.local[0] * radius, vertex.local[1], vertex.local[2] * radius];
            add_axes(region.anchor, region.axes, local)
        }
        else {
            return Err(Error::invalid_input(format!(
                "garment mesh `{}` vertex {index} declares neither anchor nor region",
                source.id
            ))
            .with_context("garment", source.id.clone()));
        };
        vertices.push(point);
    }
    for (index, triangle) in source.triangles.iter().enumerate() {
        if triangle.iter().any(|vertex| *vertex as usize >= vertices.len()) {
            return Err(Error::invalid_input(format!(
                "garment mesh `{}` triangle {index} references a missing vertex",
                source.id
            ))
            .with_context("garment", source.id.clone()));
        }
        if triangle[0] == triangle[1] || triangle[1] == triangle[2] || triangle[0] == triangle[2] {
            return Err(Error::invalid_input(format!(
                "garment mesh `{}` triangle {index} is degenerate",
                source.id
            ))
            .with_context("garment", source.id.clone()));
        }
    }
    Ok(FittedGarmentMesh {
        pattern: source.id.clone(),
        pattern_revision: source.revision.clone(),
        topology: body.topology.clone(),
        body_revision: body.revision.clone(),
        vertices,
        triangles: source.triangles.clone(),
    })
}
