//! P3 附件局部骨链：命名隔离、卸下清理、动作恢复和版本不接管。

use open3d::local_chain::{ChainJoint, LocalActionKey, LocalActionTrack, LocalChain, LocalChainState, MainJoint};

fn main_joints() -> Vec<MainJoint> {
    vec![
        MainJoint {
            name: "root".into(),
            parent: None,
            head: [0.0, 0.0, 0.0],
            tail: [0.0, 100.0, 0.0],
            up: [0.0, 0.0, 1.0],
        },
        MainJoint {
            name: "spine".into(),
            parent: Some("root".into()),
            head: [0.0, 100.0, 0.0],
            tail: [0.0, 200.0, 0.0],
            up: [0.0, 0.0, 1.0],
        },
        MainJoint {
            name: "head".into(),
            parent: Some("spine".into()),
            head: [0.0, 200.0, 0.0],
            tail: [0.0, 260.0, 0.0],
            up: [0.0, 0.0, 1.0],
        },
    ]
}

fn joint(name: &str, parent: Option<&str>, x: f32) -> ChainJoint {
    ChainJoint {
        name: name.into(),
        parent: parent.map(str::to_owned),
        head: [x, 200.0, 0.0],
        tail: [x + 40.0, 210.0, 0.0],
        up: [0.0, 0.0, 1.0],
    }
}

fn wing(owner: &str, version: u32) -> LocalChain {
    LocalChain {
        owner: owner.into(),
        capability: "back.wing".into(),
        version,
        parent_joint: "spine".into(),
        joints: vec![joint("upper", None, 0.0), joint("fore", Some("upper"), 40.0), joint("tip", Some("fore"), 80.0)],
    }
}

fn track(owner: &str, version: u32) -> LocalActionTrack {
    LocalActionTrack {
        owner: owner.into(),
        capability: "back.wing".into(),
        version,
        joint: "fore".into(),
        keys: vec![LocalActionKey { frame: 0, degrees: 0.0 }, LocalActionKey { frame: 12, degrees: 24.5 }],
    }
}

fn state() -> LocalChainState {
    LocalChainState::new(main_joints()).expect("main skeleton")
}

#[test]
fn left_and_right_chains_are_namespaced_without_touching_main_indices() {
    let mut state = state();
    let mut left = wing("wing.L", 1);
    left.joints[0].head[0] = -20.0;
    let right = wing("wing.R", 1);
    state.attach(left).expect("left wing");
    state.attach(right).expect("right wing");
    state.upsert_track(track("wing.L", 1)).expect("left track");
    state.upsert_track(track("wing.R", 1)).expect("right track");

    let resolved = state.resolve().expect("resolved");
    assert_eq!(resolved.main_count, 3);
    assert_eq!(resolved.joints[..3].iter().map(|joint| joint.name.as_str()).collect::<Vec<_>>(), ["root", "spine", "head"]);
    assert_eq!(resolved.joints[0].index, 0);
    assert_eq!(resolved.joints[2].index, 2);
    assert_eq!(resolved.joints[3].name, "wing.L/upper");
    assert_eq!(resolved.joints[3].owner.as_deref(), Some("wing.L"));
    assert_eq!(resolved.joints[3].parent.as_deref(), Some("spine"));
    assert_eq!(resolved.joints[4].parent.as_deref(), Some("wing.L/upper"));
    assert_eq!(resolved.joints[5].parent.as_deref(), Some("wing.L/fore"));
    let right_joint = resolved.joints.iter().find(|joint| joint.name == "wing.R/upper").expect("right upper");
    assert_eq!(right_joint.parent.as_deref(), Some("spine"));
    assert_ne!(resolved.joints[3].head[0], right_joint.head[0], "each side keeps its own local coordinates");
    assert_eq!(resolved.active_tracks, ["wing.L/fore", "wing.R/fore"]);
    assert!(resolved.dormant_tracks.is_empty());
}

#[test]
fn detaching_cleans_derived_joints_keeps_actions_and_reattaching_restores_them() {
    let mut state = state();
    state.attach(wing("wing", 1)).expect("wing");
    state.upsert_track(track("wing", 1)).expect("wing track");
    let attached = state.resolve().expect("attached");
    assert_eq!(attached.joints.len(), 6);
    assert_eq!(attached.active_tracks, ["wing/fore"]);

    let detached = state.detach("wing").expect("detach");
    assert!(detached.changed);
    assert_eq!(detached.removed_joints, ["wing/upper", "wing/fore", "wing/tip"]);
    let cleaned = state.resolve().expect("detached");
    assert_eq!(cleaned.joints.len(), 3, "no derived joint remains in the skeleton");
    assert_eq!(cleaned.joints.iter().map(|joint| joint.name.as_str()).collect::<Vec<_>>(), ["root", "spine", "head"]);
    assert!(cleaned.active_tracks.is_empty());
    assert_eq!(cleaned.dormant_tracks, ["wing/fore"]);
    assert_eq!(state.tracks().len(), 1, "the authored action track is still stored");
    assert_eq!(state.tracks()[0].keys[1].degrees, 24.5);
    assert!(state.detach("wing").is_err(), "detaching a missing chain is refused");

    // 重新挂上同版本、同能力的附件会恢复同一局部关节和原关键帧。
    let reattached = state.attach(wing("wing", 1)).expect("reattach");
    assert!(reattached.changed);
    assert_eq!(reattached.active_tracks, ["wing/fore"]);
    let restored = state.resolve().expect("restored");
    assert_eq!(restored.joints.len(), 6);
    assert_eq!(restored.joints[3].name, "wing/upper");
    assert_eq!(state.tracks()[0].keys[1].frame, 12);
}

#[test]
fn a_different_chain_version_does_not_take_over_a_same_named_track() {
    let mut state = state();
    state.upsert_track(track("wing", 1)).expect("wing track");
    let attached = state.attach(wing("wing", 2)).expect("version two chain");
    assert!(attached.changed);
    assert!(attached.active_tracks.is_empty(), "version one action does not bind to version two");
    assert_eq!(attached.dormant_tracks, ["wing/fore"]);
    let resolved = state.resolve().expect("resolved");
    assert_eq!(resolved.joints.len(), 6, "the version two chain still attaches");
    assert_eq!(resolved.joints[3].name, "wing/upper");

    // 同一轨道保留原版本范围；降回兼容版本才恢复。
    let compatible = state.attach(wing("wing", 1)).expect("version one chain");
    assert_eq!(compatible.active_tracks, ["wing/fore"]);
    assert!(compatible.dormant_tracks.is_empty());
}

#[test]
fn invalid_chains_and_duplicate_tracks_leave_the_previous_state_whole() {
    let mut state = state();
    state.attach(wing("wing", 1)).expect("wing");
    state.upsert_track(track("wing", 1)).expect("wing track");
    let before = state.clone();

    let mut missing_parent = wing("bad.parent", 1);
    missing_parent.parent_joint = "tail".into();
    assert!(state.attach(missing_parent).expect_err("missing main parent").to_string().contains("tail"));
    assert_eq!(state, before);

    let mut cycle = wing("cycle", 1);
    cycle.joints[0].parent = Some("tip".into());
    assert!(state.attach(cycle).expect_err("local cycle").to_string().contains("cycle"));
    assert_eq!(state, before);

    let mut duplicate = wing("duplicate", 1);
    duplicate.joints.push(joint("upper", None, 160.0));
    assert!(state.attach(duplicate).expect_err("duplicate joint").to_string().contains("twice"));
    assert_eq!(state, before);

    // 已存在同名派生关节时，挂接不覆盖原状态。
    let mut colliding_main = main_joints();
    colliding_main.push(MainJoint {
        name: "wing/upper".into(),
        parent: Some("spine".into()),
        head: [0.0, 200.0, 0.0],
        tail: [10.0, 220.0, 0.0],
        up: [0.0, 0.0, 1.0],
    });
    let mut colliding = LocalChainState::new(colliding_main).expect("colliding main");
    let collided_before = colliding.clone();
    let error = colliding.attach(wing("wing", 1)).expect_err("namespaced collision");
    assert!(error.to_string().contains("collides"), "{error}");
    assert_eq!(colliding, collided_before);

    // 同一 owner 以不同内容重新挂接是显式重建，旧派生链被替换。
    let rebuilt = state.attach(wing("wing", 2)).expect("rebuild same owner");
    assert!(rebuilt.changed);
    assert_eq!(state.attached()["wing"].version, 2);
    state = before.clone();

    let bad_track = LocalActionTrack {
        owner: "wing".into(),
        capability: "back.wing".into(),
        version: 1,
        joint: "fore".into(),
        keys: vec![LocalActionKey { frame: 12, degrees: 0.0 }, LocalActionKey { frame: 12, degrees: 10.0 }],
    };
    assert!(state.upsert_track(bad_track).expect_err("duplicate frame").to_string().contains("ascend"));
    assert_eq!(state, before);
}
