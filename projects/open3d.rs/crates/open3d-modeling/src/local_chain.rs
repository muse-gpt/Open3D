//! 附件局部骨链规则：主骨架只在末尾追加局部关节，按实例路径隔离命名，
//! 卸下时清理派生关节并让相关动作轨道休眠，兼容版本重新挂上后恢复原动作。
//!
//! 本模块不处理蒙皮、矩阵或渲染，只维护主骨索引语义和可恢复的造型动作。

use std::collections::{BTreeMap, BTreeSet};

use media_types::Error;

/// 主骨架中的一个关节，索引由在列表中的位置固定。
#[derive(Debug, Clone, PartialEq)]
pub struct MainJoint {
    /// 关节名，主骨架内唯一。
    pub name: String,
    /// 父关节名；根关节为空。
    pub parent: Option<String>,
    /// 中性头部位置，单位毫米。
    pub head: [f32; 3],
    /// 中性尾部位置，单位毫米。
    pub tail: [f32; 3],
    /// 上方向提示。
    pub up: [f32; 3],
}

/// 附件声明的一个局部关节，父关节可以是声明的主关节或本附件内关节。
#[derive(Debug, Clone, PartialEq)]
pub struct ChainJoint {
    /// 附件内局部关节名，不直接进入主骨架命名空间。
    pub name: String,
    /// 父关节局部名；为空时挂到附件声明的父关节。
    pub parent: Option<String>,
    /// 局部的头部位置，单位毫米。
    pub head: [f32; 3],
    /// 局部的尾部位置，单位毫米。
    pub tail: [f32; 3],
    /// 局部上方向提示。
    pub up: [f32; 3],
}

/// 一个附件实例声明的局部骨链。
#[derive(Debug, Clone, PartialEq)]
pub struct LocalChain {
    /// 附件实例路径，同时作为局部命名空间。
    pub owner: String,
    /// 该附件提供或声明的能力名。
    pub capability: String,
    /// 接口版本；动作轨道按此版本决定是否恢复。
    pub version: u32,
    /// 必须存在于主骨架中的父关节名。
    pub parent_joint: String,
    /// 局部关节声明，顺序决定追加顺序。
    pub joints: Vec<ChainJoint>,
}

/// 局部动作轨道上的一个关键帧。
#[derive(Debug, Clone, PartialEq)]
pub struct LocalActionKey {
    /// 项目帧号。
    pub frame: u32,
    /// 绕自身轴的转角，单位度。
    pub degrees: f32,
}

/// 绑定到附件局部关节的造型动作轨道。
#[derive(Debug, Clone, PartialEq)]
pub struct LocalActionTrack {
    /// 所属附件实例路径。
    pub owner: String,
    /// 轨道绑定的能力名。
    pub capability: String,
    /// 轨道绑定的接口版本。
    pub version: u32,
    /// 附件内的局部关节名。
    pub joint: String,
    /// 关键帧；卸下后仍保留在本状态中。
    pub keys: Vec<LocalActionKey>,
}

impl LocalActionTrack {
    /// 轨道稳定标识，由附件路径和局部关节名组成。
    #[must_use]
    pub fn id(&self) -> String {
        format!("{}/{}", self.owner, self.joint)
    }
}

/// 解析后的一个关节，主关节在前，附件局部关节按实例顺序追加在后。
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedJoint {
    /// 在解析骨架中的序号；主关节保持原索引。
    pub index: usize,
    /// 完整关节名；局部关节带实例路径前缀。
    pub name: String,
    /// 未加命名空间的局部关节名；主关节与 `name` 相同。
    pub local_name: String,
    /// 所属附件实例路径；主关节为空。
    pub owner: Option<String>,
    /// 完整父关节名。
    pub parent: Option<String>,
    /// 局部头部位置，单位毫米。
    pub head: [f32; 3],
    /// 局部尾部位置，单位毫米。
    pub tail: [f32; 3],
    /// 局部上方向提示。
    pub up: [f32; 3],
}

/// 当前挂接状态解析出的骨架和轨道激活情况。
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedLocalSkeleton {
    /// 主骨架关节数；局部关节只追加在它之后。
    pub main_count: usize,
    /// 主关节和当前已挂接的局部关节。
    pub joints: Vec<ResolvedJoint>,
    /// 当前激活的轨道标识。
    pub active_tracks: Vec<String>,
    /// 因卸下或版本不匹配而休眠的轨道标识。
    pub dormant_tracks: Vec<String>,
}

/// 挂上一段局部骨链后的变化报告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainAttach {
    /// 附件实例路径。
    pub owner: String,
    /// 是否替换了原有派生链。
    pub changed: bool,
    /// 当前激活的轨道标识。
    pub active_tracks: Vec<String>,
    /// 仍休眠的轨道标识。
    pub dormant_tracks: Vec<String>,
}

/// 卸下一段局部骨链后的变化报告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainDetach {
    /// 附件实例路径。
    pub owner: String,
    /// 是否确实移除了已挂接链。
    pub changed: bool,
    /// 被清理的派生关节名。
    pub removed_joints: Vec<String>,
    /// 卸下后休眠的轨道标识。
    pub dormant_tracks: Vec<String>,
}

/// 主骨架与挂接附件局部链的驻留规则状态。
#[derive(Debug, Clone, PartialEq)]
pub struct LocalChainState {
    main_joints: Vec<MainJoint>,
    attached: BTreeMap<String, LocalChain>,
    tracks: Vec<LocalActionTrack>,
}

impl LocalChainState {
    /// 用一份主骨架创建状态；主骨索引此后保持不变。
    ///
    /// # Errors
    /// 关节名为空或重复、父关节缺失或存在循环时拒绝。
    pub fn new(main_joints: Vec<MainJoint>) -> Result<Self, Error> {
        validate_main(&main_joints)?;
        Ok(Self { main_joints, attached: BTreeMap::new(), tracks: Vec::new() })
    }

    /// 只读主骨架声明。
    #[must_use]
    pub fn main_joints(&self) -> &[MainJoint] {
        &self.main_joints
    }

    /// 当前挂接的局部骨链，按附件路径排序。
    #[must_use]
    pub fn attached(&self) -> &BTreeMap<String, LocalChain> {
        &self.attached
    }

    /// 已保存的全部局部动作轨道，包括休眠中的轨道。
    #[must_use]
    pub fn tracks(&self) -> &[LocalActionTrack] {
        &self.tracks
    }

    /// 写入或替换一条局部动作轨道；轨道属于造型而不是派生数据。
    ///
    /// # Errors
    /// 字段为空、版本为零或关键帧帧号重复、倒退时拒绝。
    pub fn upsert_track(&mut self, track: LocalActionTrack) -> Result<(), Error> {
        if track.owner.trim().is_empty() || track.capability.trim().is_empty() || track.joint.trim().is_empty() {
            return Err(Error::invalid_input("local action track needs an owner, capability and joint"));
        }
        if track.version == 0 {
            return Err(Error::invalid_input("local action track version must be a positive integer"));
        }
        let mut last: Option<u32> = None;
        for key in &track.keys {
            if !key.degrees.is_finite() {
                return Err(Error::invalid_input(format!(
                    "local action track `{}` has a non-finite angle at frame {}",
                    track.id(),
                    key.frame
                )));
            }
            if let Some(previous) = last
                && key.frame <= previous
            {
                return Err(Error::invalid_input(format!(
                    "local action track `{}` frames must strictly ascend, got {} after {previous}",
                    track.id(),
                    key.frame
                )));
            }
            last = Some(key.frame);
        }
        if let Some(existing) = self.tracks.iter_mut().find(|entry| entry.id() == track.id()) {
            *existing = track;
        }
        else {
            self.tracks.push(track);
        }
        Ok(())
    }

    /// 挂上或替换一段附件局部骨链，主骨架与已保存动作不变。
    ///
    /// # Errors
    /// 父关节不在主骨架、关节重名、局部循环、命名冲突或版本非法时整笔拒绝。
    pub fn attach(&mut self, chain: LocalChain) -> Result<ChainAttach, Error> {
        validate_chain(&chain)?;
        if !self.main_joints.iter().any(|joint| joint.name == chain.parent_joint) {
            return Err(Error::invalid_input(format!(
                "local chain `{}` declares missing main parent joint `{}`",
                chain.owner, chain.parent_joint
            ))
            .with_context("model", chain.owner.clone())
            .with_context("joint", chain.parent_joint.clone()));
        }
        let changed = self.attached.get(&chain.owner) != Some(&chain);
        let mut candidate = self.clone();
        candidate.attached.insert(chain.owner.clone(), chain.clone());
        // 用解析结果校验命名冲突，确保失败时原状态完全不变。
        let resolved = candidate.resolve()?;
        if !changed {
            return Ok(ChainAttach {
                owner: chain.owner,
                changed: false,
                active_tracks: resolved.active_tracks,
                dormant_tracks: resolved.dormant_tracks,
            });
        }
        self.attached.insert(chain.owner.clone(), chain.clone());
        Ok(ChainAttach {
            owner: chain.owner,
            changed: true,
            active_tracks: resolved.active_tracks,
            dormant_tracks: resolved.dormant_tracks,
        })
    }

    /// 卸下一段附件局部骨链；派生关节清理，造型动作轨道保留并休眠。
    ///
    /// # Errors
    /// 未挂接过该附件路径时返回 `invalid_input`。
    pub fn detach(&mut self, owner: &str) -> Result<ChainDetach, Error> {
        let Some(chain) = self.attached.remove(owner) else {
            return Err(Error::invalid_input(format!("local chain `{owner}` is not attached")).with_context("model", owner.to_owned()));
        };
        let removed_joints = chain.joints.iter().map(|joint| format!("{owner}/{}", joint.name)).collect();
        let resolved = self.resolve()?;
        Ok(ChainDetach {
            owner: owner.to_owned(),
            changed: true,
            removed_joints,
            dormant_tracks: resolved.dormant_tracks,
        })
    }

    /// 解析当前主骨架与已挂接局部链，并报告每条轨道的激活或休眠状态。
    ///
    /// # Errors
    /// 派生关节名与主关节或其他附件冲突、父引用缺失时拒绝。
    pub fn resolve(&self) -> Result<ResolvedLocalSkeleton, Error> {
        validate_main(&self.main_joints)?;
        let mut names: BTreeSet<String> = self.main_joints.iter().map(|joint| joint.name.clone()).collect();
        let mut joints = Vec::new();
        for (index, joint) in self.main_joints.iter().enumerate() {
            joints.push(ResolvedJoint {
                index,
                name: joint.name.clone(),
                local_name: joint.name.clone(),
                owner: None,
                parent: joint.parent.clone(),
                head: joint.head,
                tail: joint.tail,
                up: joint.up,
            });
        }
        for (owner, chain) in &self.attached {
            validate_chain(chain)?;
            if !self.main_joints.iter().any(|joint| joint.name == chain.parent_joint) {
                return Err(Error::invalid_input(format!(
                    "local chain `{owner}` declares missing main parent joint `{}`",
                    chain.parent_joint
                ))
                .with_context("model", owner.clone())
                .with_context("joint", chain.parent_joint.clone()));
            }
            let local_names: BTreeSet<&str> = chain.joints.iter().map(|joint| joint.name.as_str()).collect();
            for joint in &chain.joints {
                let full_name = format!("{owner}/{}", joint.name);
                if !names.insert(full_name.clone()) {
                    return Err(Error::invalid_input(format!(
                        "local joint `{full_name}` collides with an existing main or attachment joint"
                    ))
                    .with_context("model", owner.clone())
                    .with_context("joint", joint.name.clone()));
                }
                let parent = match &joint.parent {
                    Some(local_parent) => {
                        if !local_names.contains(local_parent.as_str()) {
                            return Err(Error::invalid_input(format!(
                                "local joint `{full_name}` names missing local parent `{local_parent}`"
                            ))
                            .with_context("model", owner.clone())
                            .with_context("joint", joint.name.clone()));
                        }
                        format!("{owner}/{local_parent}")
                    }
                    None => chain.parent_joint.clone(),
                };
                let index = joints.len();
                joints.push(ResolvedJoint {
                    index,
                    name: full_name,
                    local_name: joint.name.clone(),
                    owner: Some(owner.clone()),
                    parent: Some(parent),
                    head: joint.head,
                    tail: joint.tail,
                    up: joint.up,
                });
            }
        }
        let mut active_tracks = Vec::new();
        let mut dormant_tracks = Vec::new();
        for track in &self.tracks {
            let active = self.attached.get(&track.owner).is_some_and(|chain| {
                chain.capability == track.capability
                    && chain.version == track.version
                    && chain.joints.iter().any(|joint| joint.name == track.joint)
            });
            if active {
                active_tracks.push(track.id());
            }
            else {
                dormant_tracks.push(track.id());
            }
        }
        Ok(ResolvedLocalSkeleton {
            main_count: self.main_joints.len(),
            joints,
            active_tracks,
            dormant_tracks,
        })
    }
}

fn validate_main(joints: &[MainJoint]) -> Result<(), Error> {
    let mut by_name: BTreeMap<&str, &MainJoint> = BTreeMap::new();
    for joint in joints {
        if joint.name.trim().is_empty() {
            return Err(Error::invalid_input("main skeleton joint needs a name"));
        }
        if by_name.insert(joint.name.as_str(), joint).is_some() {
            return Err(Error::invalid_input(format!("main skeleton joint `{}` is declared twice", joint.name))
                .with_context("joint", joint.name.clone()));
        }
        if !finite_point(joint.head) || !finite_point(joint.tail) || !finite_point(joint.up) {
            return Err(Error::invalid_input(format!("main skeleton joint `{}` has a non-finite point", joint.name))
                .with_context("joint", joint.name.clone()));
        }
    }
    validate_cycles(by_name.iter().map(|(name, joint)| (*name, joint.parent.as_deref())), "main skeleton")?;
    Ok(())
}

fn validate_chain(chain: &LocalChain) -> Result<(), Error> {
    if chain.owner.trim().is_empty() || chain.capability.trim().is_empty() || chain.parent_joint.trim().is_empty() {
        return Err(Error::invalid_input("local chain needs an owner, capability and parent joint"));
    }
    if chain.version == 0 {
        return Err(Error::invalid_input(format!(
            "local chain `{}` version must be a positive integer",
            chain.owner
        ))
        .with_context("model", chain.owner.clone()));
    }
    if chain.joints.is_empty() {
        return Err(Error::invalid_input(format!("local chain `{}` declares no local joints", chain.owner))
            .with_context("model", chain.owner.clone()));
    }
    let mut local: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    for joint in &chain.joints {
        if joint.name.trim().is_empty() {
            return Err(Error::invalid_input(format!("local chain `{}` has a joint without a name", chain.owner)));
        }
        if !finite_point(joint.head) || !finite_point(joint.tail) || !finite_point(joint.up) {
            return Err(Error::invalid_input(format!(
                "local joint `{}/{}` has a non-finite point",
                chain.owner, joint.name
            ))
            .with_context("model", chain.owner.clone())
            .with_context("joint", joint.name.clone()));
        }
        if local.insert(joint.name.as_str(), joint.parent.as_deref()).is_some() {
            return Err(Error::invalid_input(format!(
                "local chain `{}` declares joint `{}` twice",
                chain.owner, joint.name
            ))
            .with_context("model", chain.owner.clone())
            .with_context("joint", joint.name.clone()));
        }
    }
    for (name, parent) in &local {
        if let Some(parent) = parent
            && !local.contains_key(*parent)
        {
            return Err(Error::invalid_input(format!(
                "local joint `{}/{}` names missing local parent `{parent}`",
                chain.owner, name
            ))
            .with_context("model", chain.owner.clone())
            .with_context("joint", (*name).to_owned()));
        }
    }
    validate_cycles(local.into_iter(), &format!("local chain `{}`", chain.owner))?;
    Ok(())
}

fn validate_cycles<'a>(parents: impl Iterator<Item = (&'a str, Option<&'a str>)>, label: &str) -> Result<(), Error> {
    let parents: BTreeMap<&str, Option<&str>> = parents.collect();
    for start in parents.keys() {
        let mut seen = BTreeSet::new();
        let mut cursor = Some(*start);
        while let Some(name) = cursor {
            if !seen.insert(name) {
                return Err(Error::invalid_input(format!("{label} joint `{name}` is part of a parent cycle"))
                    .with_context("joint", name.to_owned()));
            }
            cursor = parents.get(name).copied().flatten();
        }
    }
    Ok(())
}

fn finite_point(point: [f32; 3]) -> bool {
    point.iter().all(|value| value.is_finite())
}
