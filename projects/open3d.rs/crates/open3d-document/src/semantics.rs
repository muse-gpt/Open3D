//! Neutral definition and use identities bound to Open3D documents.
//!
//! 网格、材质与骨架仍是 [`MeshDocument`] 的领域真相；本模块只记录每个
//! `Object` 的稳定使用身份及其引用的定义修订。`ObjectId` 是文档内句柄，
//! `UseId` 是跨复制、重绑、删除与重开保持稳定的身份，两者不互相替代。

use std::collections::BTreeMap;

use media_mesh::{DefinitionId, MeshDocument, ObjectId};
use media_semantics::{
    DefinitionCatalog, DefinitionKey, DefinitionRef, MigrationReport, UseId, UseRecord, UseTable,
    diagnose,
};
use media_types::Error;
use serde::{Deserialize, Serialize};

/// 一个 Open3D 定义修订的领域锚点：指向文档内的定义与名字。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Open3dPart {
    /// 文档内 `DefinitionId` 的原始值；只在本 `MeshDocument` 内有意义。
    pub definition_id: u32,
    /// 定义显示名；记录它只为诊断，不作为身份。
    pub name: String,
}

fn semantics_error(error: impl std::fmt::Display) -> Error {
    Error::invalid_input(format!("semantics: {error}"))
}

fn definition_key(definition: DefinitionId) -> Result<DefinitionKey, Error> {
    DefinitionKey::try_new(format!("definition/{}", definition.0)).map_err(semantics_error)
}

/// 文档旁挂的中立身份表：定义修订目录、使用表与 `ObjectId → UseId` 映射。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneSemantics {
    #[serde(default)]
    catalog: DefinitionCatalog<Open3dPart>,
    #[serde(default)]
    uses: UseTable,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    object_uses: BTreeMap<u32, UseId>,
}

impl SceneSemantics {
    /// 空身份表。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 是否尚未携带任何使用或映射。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.uses.is_empty() && self.object_uses.is_empty()
    }

    /// 不可变定义修订目录。
    #[must_use]
    pub fn catalog(&self) -> &DefinitionCatalog<Open3dPart> {
        &self.catalog
    }

    /// 使用表。
    #[must_use]
    pub fn uses(&self) -> &UseTable {
        &self.uses
    }

    /// 某个文档对象绑定的使用身份。
    #[must_use]
    pub fn object_use(&self, object: ObjectId) -> Option<UseId> {
        self.object_uses.get(&object.0).copied()
    }

    /// 某个文档对象的完整使用记录。
    #[must_use]
    pub fn use_record(&self, object: ObjectId) -> Option<&UseRecord> {
        let id = self.object_use(object)?;
        self.uses.get(id)
    }

    /// 把文档内定义发布为新的不可变修订。
    ///
    /// # Errors
    /// 定义不存在或修订溢出时返回 `invalid_input`。
    pub fn publish_definition(&mut self, document: &MeshDocument, definition: DefinitionId) -> Result<DefinitionRef, Error> {
        let entry = document
            .definition(definition)
            .ok_or_else(|| Error::invalid_input(format!("semantics: unknown definition {}", definition.0)))?;
        self.catalog
            .publish(definition_key(definition)?, Open3dPart { definition_id: definition.0, name: entry.name.clone() })
            .map_err(semantics_error)
    }

    /// 确保文档对象已有稳定使用身份；已绑定时幂等返回旧身份。
    ///
    /// 首次绑定会把对象的当前定义发布为修订 1；之后同一对象继续沿用原身份。
    ///
    /// # Errors
    /// 对象或定义不存在、身份或修订耗尽时返回 `invalid_input`。
    pub fn bind_object(&mut self, document: &MeshDocument, object: ObjectId) -> Result<UseId, Error> {
        if let Some(existing) = self.object_use(object) {
            if self.uses.get(existing).is_some() {
                return Ok(existing);
            }
        }
        let record = document
            .object(object)
            .ok_or_else(|| Error::invalid_input(format!("semantics: unknown object {}", object.0)))?;
        let definition_name = document
            .definition(record.definition)
            .ok_or_else(|| Error::invalid_input(format!("semantics: unknown definition {}", record.definition.0)))?
            .name
            .clone();
        let key = definition_key(record.definition)?;
        let reference = match self.catalog.latest(&key) {
            Some(latest) => {
                let pinned = DefinitionRef { key, revision: latest };
                match self.catalog.get(&pinned) {
                    Some(entry) if entry.content.definition_id == record.definition.0 && entry.content.name == definition_name => {
                        pinned
                    }
                    _ => self.publish_definition(document, record.definition)?,
                }
            }
            None => self.publish_definition(document, record.definition)?,
        };
        let id = self.uses.insert(record.name.clone(), None, reference).map_err(semantics_error)?;
        self.object_uses.insert(object.0, id);
        Ok(id)
    }

    /// 为复制出来的新对象分配新的使用身份，共享源对象的定义修订。
    ///
    /// # Errors
    /// 源对象未注册（先 [`SceneSemantics::bind_object`]）或目标已有使用身份时返回 `invalid_input`。
    pub fn duplicate_for_object(&mut self, source: ObjectId, target: ObjectId) -> Result<UseId, Error> {
        if self.object_uses.contains_key(&target.0) {
            return Err(Error::invalid_input(format!(
                "semantics: object {} already has a use identity",
                target.0
            )));
        }
        let source_use = self
            .object_use(source)
            .ok_or_else(|| Error::invalid_input(format!("semantics: object {} has no use identity", source.0)))?;
        let copy = self.uses.duplicate(source_use).map_err(semantics_error)?;
        self.object_uses.insert(target.0, copy);
        Ok(copy)
    }

    /// 只把该对象重绑到另一份文档定义的最新修订，其它共享旧修订的对象不变。
    ///
    /// 默认不改写 `MeshDocument` 里的 `Object.definition`：领域迁移在 A7 统一完成，
    /// 这里通过 [`SceneSemantics::effective_definition`] 给出一致读法。
    ///
    /// # Errors
    /// 对象未绑定、目标定义不存在或重绑失败时返回 `invalid_input`。
    pub fn rebind_object(&mut self, document: &MeshDocument, object: ObjectId, target: DefinitionId) -> Result<DefinitionRef, Error> {
        let use_id = self
            .object_use(object)
            .ok_or_else(|| Error::invalid_input(format!("semantics: object {} has no use identity", object.0)))?;
        let target_entry = document
            .definition(target)
            .ok_or_else(|| Error::invalid_input(format!("semantics: unknown definition {}", target.0)))?;
        let key = definition_key(target)?;
        let reference = match self.catalog.latest(&key) {
            Some(latest) => DefinitionRef { key: key.clone(), revision: latest },
            None => self.publish_definition(document, target)?,
        };
        let needs_publish = match self.catalog.get(&reference) {
            Some(entry) => entry.content.definition_id != target.0 || entry.content.name != target_entry.name,
            None => true,
        };
        if needs_publish {
            self.catalog
                .publish(key.clone(), Open3dPart { definition_id: target.0, name: target_entry.name.clone() })
                .map_err(semantics_error)?;
        }
        let revision = self.catalog.latest(&reference.key).expect("just published or present");
        let reference = DefinitionRef { key: reference.key, revision };
        self.uses.rebind(use_id, reference.clone()).map_err(semantics_error)?;
        Ok(reference)
    }

    /// 解除对象与其使用身份的映射并删除叶子使用；使用身份退休、不复用。
    ///
    /// # Errors
    /// 对象没有绑定或使用仍有子级时返回 `invalid_input`。
    pub fn remove_object(&mut self, object: ObjectId) -> Result<(), Error> {
        let use_id = self
            .object_uses
            .remove(&object.0)
            .ok_or_else(|| Error::invalid_input(format!("semantics: object {} has no use identity", object.0)))?;
        self.uses.remove(use_id).map_err(semantics_error)?;
        Ok(())
    }

    /// 该对象当前实际引用的文档定义：经使用表与定义修订目录解析，不读 `Object.definition`。
    ///
    /// # Errors
    /// 对象未绑定、使用或定义修订缺失时返回 `invalid_input`。
    pub fn effective_definition(&self, object: ObjectId) -> Result<DefinitionId, Error> {
        let use_id = self
            .object_use(object)
            .ok_or_else(|| Error::invalid_input(format!("semantics: object {} has no use identity", object.0)))?;
        let record = self
            .uses
            .get(use_id)
            .ok_or_else(|| Error::invalid_input(format!("semantics: use {use_id} is missing")))?;
        let entry = self.catalog.get(&record.definition).ok_or_else(|| {
            Error::invalid_input(format!(
                "semantics: use {use_id} points at missing definition {} revision {}",
                record.definition.key,
                record.definition.revision.get()
            ))
        })?;
        Ok(DefinitionId(entry.content.definition_id))
    }

    /// 检查使用是否指向存在的定义修订或已落后于最新修订；不改动任何表。
    #[must_use]
    pub fn diagnose(&self) -> MigrationReport {
        diagnose(&self.uses, &self.catalog)
    }

    /// JSON 扩展文本；空身份表返回 `None`，不写多余字段。
    pub(crate) fn to_json_text(&self) -> Result<Option<String>, Error> {
        if self.is_empty() {
            return Ok(None);
        }
        serde_json::to_string(self).map(Some).map_err(|error| Error::invalid_input(format!("semantics: {error}")))
    }

    /// 从文档 JSON 的 `semantics` 成员解析；缺失时为空表。
    pub(crate) fn from_json_value(value: Option<&serde_json::Value>) -> Result<Self, Error> {
        match value {
            Some(value) => serde_json::from_value(value.clone()).map_err(|error| Error::invalid_input(format!("semantics: {error}"))),
            None => Ok(Self::default()),
        }
    }
}