//! 外观改动的贡献记录适配（architecture）。
//!
//! `Styling` 仍是 Open3D 的外观真相；每次材质、轮廓覆盖都先成为可停用、
//! 可移除、可重绑的 [`PatchContribution`]，再按提交顺序合成出新的 `Styling`。
//! 旧贡献被停用时，后来的贡献继续生效，冻结的旧 `Styling` 不变。
//! 作用位置只由贡献目标键给出，重绑目标即改变作用位置。

use media_semantics::{ChannelKey, ImpactSet, PatchContribution, PatchId, PatchTable, TargetKey};
use media_types::Error;

use crate::style::{MaterialStylePatch, OutlinePatch, Styling};

fn error_of(error: impl std::fmt::Display) -> Error {
    Error::invalid_input(format!("contributions: {error}"))
}

fn material_target(slot: u16) -> Result<TargetKey, Error> {
    TargetKey::try_new(format!("material:{slot}")).map_err(error_of)
}

fn group_target(definition: u32, group: &str) -> Result<TargetKey, Error> {
    TargetKey::try_new(format!("definition:{definition}/group:{group}")).map_err(error_of)
}

fn channel(name: &str) -> Result<ChannelKey, Error> {
    ChannelKey::try_new(name).map_err(error_of)
}

/// Open3D 外观贡献的领域载荷；目标键给出作用位置。
#[derive(Clone, Debug, PartialEq)]
pub enum AppearanceContribution {
    /// 某个材质槽的 cel 样式更新。
    Material {
        /// 现有 `MaterialStylePatch`，可停用、可重绑。
        patch: MaterialStylePatch,
    },
    /// 某材质槽的轮廓覆盖。
    MaterialOutline {
        /// `None` 清除该槽覆盖。
        patch: Option<OutlinePatch>,
    },
    /// 某定义下表面的轮廓覆盖。
    GroupOutline {
        /// `None` 清除该组覆盖。
        patch: Option<OutlinePatch>,
    },
    /// : 单个对象/材质槽的实例级样式覆盖（区域由该槽的 mask 贴图加权）。
    ObjectMaterial {
        /// 只作用于该对象槽的样式补丁。
        patch: MaterialStylePatch,
    },
}

fn object_material_target(object: u32, slot: u16) -> Result<TargetKey, Error> {
    TargetKey::try_new(format!("object:{object}/material:{slot}")).map_err(error_of)
}

fn parse_object_material(target: &TargetKey) -> Option<(u32, u16)> {
    let rest = target.as_str().strip_prefix("object:")?;
    let (object, slot) = rest.split_once("/material:")?;
    Some((object.parse().ok()?, slot.parse().ok()?))
}

fn parse_material(target: &TargetKey) -> Option<u16> {
    target.as_str().strip_prefix("material:")?.parse().ok()
}

fn parse_group(target: &TargetKey) -> Option<(u32, &str)> {
    let rest = target.as_str().strip_prefix("definition:")?;
    let (definition, group) = rest.split_once("/group:")?;
    if group.is_empty() {
        return None;
    }
    Some((definition.parse().ok()?, group))
}

/// 外观贡献表。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneContributions {
    table: PatchTable<AppearanceContribution>,
}

impl SceneContributions {
    /// 空贡献表。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 底层贡献表。
    #[must_use]
    pub fn table(&self) -> &PatchTable<AppearanceContribution> {
        &self.table
    }

    /// 追加一条材质样式贡献。
    ///
    /// # Errors
    /// 目标键或贡献分配失败时返回 `invalid_input`。
    pub fn add_material(&mut self, slot: u16, patch: MaterialStylePatch) -> Result<PatchId, Error> {
        self.table
            .add(material_target(slot)?, channel("material")?, AppearanceContribution::Material { patch })
            .map_err(error_of)
    }

    /// 追加一条材质轮廓覆盖贡献。
    ///
    /// # Errors
    /// 目标键或贡献分配失败时返回 `invalid_input`。
    pub fn add_material_outline(&mut self, slot: u16, patch: Option<OutlinePatch>) -> Result<PatchId, Error> {
        self.table
            .add(material_target(slot)?, channel("material-outline")?, AppearanceContribution::MaterialOutline { patch })
            .map_err(error_of)
    }

    /// 追加一条表面组轮廓覆盖贡献。
    ///
    /// # Errors
    /// 目标键或贡献分配失败时返回 `invalid_input`。
    pub fn add_group_outline(&mut self, definition: u32, group: &str, patch: Option<OutlinePatch>) -> Result<PatchId, Error> {
        self.table
            .add(group_target(definition, group)?, channel("group-outline")?, AppearanceContribution::GroupOutline { patch })
            .map_err(error_of)
    }

    /// 追加一条  实例级材质样式贡献；目标为对象 + 材质槽。
    ///
    /// # Errors
    /// 目标键或贡献分配失败时返回 `invalid_input`。
    pub fn add_object_material(&mut self, object: u32, slot: u16, patch: MaterialStylePatch) -> Result<PatchId, Error> {
        self.table
            .add(object_material_target(object, slot)?, channel("object-material")?, AppearanceContribution::ObjectMaterial { patch })
            .map_err(error_of)
    }

    /// 停用一条贡献；后续贡献继续生效。
    ///
    /// # Errors
    /// 未知身份返回 `invalid_input`。
    pub fn disable(&mut self, id: PatchId) -> Result<bool, Error> {
        self.table.disable(id).map_err(error_of)
    }

    /// 重新启用一条贡献。
    ///
    /// # Errors
    /// 未知身份返回 `invalid_input`。
    pub fn enable(&mut self, id: PatchId) -> Result<bool, Error> {
        self.table.enable(id).map_err(error_of)
    }

    /// 移除并返回完整贡献，供 [`SceneContributions::restore`] 撤销。
    ///
    /// # Errors
    /// 未知身份返回 `invalid_input`。
    pub fn remove(&mut self, id: PatchId) -> Result<PatchContribution<AppearanceContribution>, Error> {
        self.table.remove(id).map_err(error_of)
    }

    /// 按原身份、顺序与启停状态恢复。
    ///
    /// # Errors
    /// 身份或顺序冲突时返回 `invalid_input`。
    pub fn restore(&mut self, contribution: PatchContribution<AppearanceContribution>) -> Result<(), Error> {
        self.table.restore(contribution).map_err(error_of)
    }

    /// 把贡献重绑到另一目标键；下一次合成即作用于新位置。
    ///
    /// # Errors
    /// 未知身份返回 `invalid_input`。
    pub fn rebind(&mut self, id: PatchId, target: TargetKey) -> Result<TargetKey, Error> {
        self.table.rebind(id, target).map_err(error_of)
    }

    /// 与另一份贡献表比较，只报告有效结果变化的目标通道。
    #[must_use]
    pub fn diff(&self, before: &Self) -> ImpactSet {
        self.table.diff(&before.table)
    }

    /// 在冻结的基样式上按提交顺序合成全部启用贡献。
    ///
    /// # Errors
    /// 任一启用的样式/轮廓补丁非法或目标键不匹配时返回 `invalid_input`，基样式不被修改。
    pub fn apply(&self, base: &Styling) -> Result<(Styling, ImpactSet), Error> {
        let mut styling = base.clone();
        for contribution in self.table.enabled() {
            match &contribution.payload {
                AppearanceContribution::Material { patch } => {
                    let slot = parse_material(&contribution.target).ok_or_else(|| {
                        Error::invalid_input(format!("contributions: malformed material target `{}`", contribution.target.as_str()))
                    })?;
                    styling.apply_material_style(slot, patch)?;
                }
                AppearanceContribution::MaterialOutline { patch } => {
                    let slot = parse_material(&contribution.target).ok_or_else(|| {
                        Error::invalid_input(format!("contributions: malformed material target `{}`", contribution.target.as_str()))
                    })?;
                    styling.apply_material_outline(slot, patch.as_ref())?;
                }
                AppearanceContribution::GroupOutline { patch } => {
                    let (definition, group) = parse_group(&contribution.target).ok_or_else(|| {
                        Error::invalid_input(format!("contributions: malformed group target `{}`", contribution.target.as_str()))
                    })?;
                    styling.apply_group_outline(definition, group, patch.as_ref())?;
                }
                AppearanceContribution::ObjectMaterial { patch } => {
                    let (object, slot) = parse_object_material(&contribution.target).ok_or_else(|| {
                        Error::invalid_input(format!(
                            "contributions: malformed object material target `{}`",
                            contribution.target.as_str()
                        ))
                    })?;
                    let base = styling
                        .object_style(object, slot)
                        .cloned()
                        .unwrap_or_else(|| styling.style_for(slot));
                    let resolved = patch.apply(Some(&base))?;
                    resolved.validate()?;
                    // ：实例级窄峰同样需要 mask 才能按区域加权；诊断带上对象与槽。
                    if resolved.narrow_weight > 0.0 && styling.binding(slot, crate::style::TextureUsageStyle::Mask).is_none() {
                        return Err(Error::invalid_input(format!(
                            "contributions: object {object} slot {slot} narrowWeight needs a mask texture binding (usage mask)"
                        )));
                    }
                    styling.set_object_style(object, slot, resolved);
                }
            }
        }
        Ok((styling, self.table.active_impact()))
    }
}