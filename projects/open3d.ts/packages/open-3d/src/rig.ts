/**
 * Skeleton posing, linear skinning and a two-bone IK.
 *
 * Rest, bind and pose stay separate: joints are declared once by `head`, `tail`
 * and an `up` hint, a pose only rotates a joint about its own head, and skinning
 * is evaluated against the matrices the bind was made with. IK never stretches a
 * bone — an unreachable target reports how far short it fell.
 *
 * Lengths are millimetres and angles are degrees about an axis in the joint's own
 * rest space, whose `+Y` runs from head to tail.
 */
import type { Trs, Vec3 } from './document.js';
import { native } from './native.js';

/** One joint as an author declares it; parents are named, not numbered. */
export interface JointDeclaration {
    readonly name: string;
    /** Name of the parent joint; a root has none. */
    readonly parent?: string;
    readonly head: Vec3;
    readonly tail: Vec3;
    /** Up hint; it only has to stay off the bone axis. */
    readonly up: Vec3;
    /** One allowed turn about an axis in the joint's own rest space, in degrees. */
    readonly hinge?: { readonly axis: Vec3; readonly low: number; readonly high: number };
}

/** One turn about an axis in the joint's own rest space. */
export interface JointRotation {
    readonly joint: string;
    readonly axis: Vec3;
    readonly degrees: number;
}

/** One joint translation in its parent's local frame, in millimetres. */
export interface JointTranslation {
    readonly joint: string;
    readonly offset: Vec3;
}

/** Joints plus the pose to solve; an omitted pose is the rest pose. */
export interface SkeletonDeclaration {
    readonly joints: readonly JointDeclaration[];
    readonly rotations?: readonly JointRotation[];
    readonly translations?: readonly JointTranslation[];
}

/** One joint after the pose, in skeleton space. */
export interface PosedJoint {
    readonly name: string;
    readonly head: Vec3;
    readonly tail: Vec3;
    readonly length: number;
}

/** The posed skeleton. */
export interface PoseResult {
    readonly joints: readonly PosedJoint[];
    /** Names of the joints a hinge limited; empty when nothing was clamped. */
    readonly clamped?: readonly string[];
}

/** How a pose is solved. */
export interface PoseOptions {
    /** Clamp hinged joints to their range; defaults to true. */
    readonly clamp?: boolean;
}

/** One vertex's link to a joint; the links of one vertex sum to one. */
export interface Influence {
    readonly joint: string;
    readonly weight: number;
}

/** A skinning request; positions are in the node's local space. */
export interface DeformOptions extends SkeletonDeclaration {
    /** Clamp hinged joints to their range; defaults to true. */
    readonly clamp?: boolean;
    /** Node transform at bind time; it defaults to the identity. */
    readonly node?: Trs;
    readonly positions: readonly Vec3[];
    readonly influences: readonly (readonly Influence[])[];
}

/** The deformed positions, in the same local space. */
export interface DeformResult {
    readonly positions: readonly Vec3[];
}

/** The three points of a two-bone chain plus where it should reach. */
export interface InverseKinematicsOptions {
    readonly head: Vec3;
    /** Middle joint of the chain. */
    readonly joint: Vec3;
    /** Far end of the second bone. */
    readonly end: Vec3;
    readonly target: Vec3;
    /** Which side the middle joint bends towards. */
    readonly pole: Vec3;
}

/** What a two-bone solve produced. */
export interface InverseKinematicsSolution {
    readonly elbow: Vec3;
    readonly effector: Vec3;
    readonly reached: boolean;
    /** How far the effector fell short, in millimetres; zero when reached. */
    readonly residual: number;
}

/** Named easing curves a clip key can carry into itself. */
export type ClipEase =
    | 'linear'
    | 'in-out-cubic'
    | 'out-cubic'
    | 'out-quint'
    | 'in-out-sine'
    | 'out-expo'
    | 'in-expo'
    | 'in-out-quart'
    | 'out-back';

/** A cubic bezier from the previous key, in the same shape as CSS. */
export interface ClipCurve {
    readonly x1: number;
    readonly y1: number;
    readonly x2: number;
    readonly y2: number;
}

/** One key of a joint track: a turn about an axis at a frame. */
export interface ClipKey {
    /** Frame the key lands on; frames are whole and keys ascend. */
    readonly at: number;
    readonly axis: Vec3;
    readonly degrees: number;
    /** Ease from the previous key into this one; defaults to linear. */
    readonly ease?: ClipEase;
    /** Custom curve from the previous key, overriding `ease`. */
    readonly curve?: ClipCurve;
}

/** One joint's keys over a clip. */
export interface JointTrack {
    readonly joint: string;
    readonly keys: readonly ClipKey[];
}

/** One translation key: an offset from the joint's rest translation, in millimetres. */
export interface TranslationKey {
    /** Frame the key lands on; frames are whole and keys ascend. */
    readonly at: number;
    readonly offset: Vec3;
    /** Ease from the previous key into this one; defaults to linear. */
    readonly ease?: ClipEase;
    /** Custom curve from the previous key, overriding `ease`. */
    readonly curve?: ClipCurve;
}

/** One joint's translation offsets over a clip. */
export interface TranslationTrack {
    readonly joint: string;
    readonly keys: readonly TranslationKey[];
}

/** One weight key: a shape-key weight in `0..=1` at a frame. */
export interface WeightKey {
    /** Frame the key lands on; frames are whole and keys ascend. */
    readonly at: number;
    readonly weight: number;
    /** Ease from the previous key into this one; defaults to linear. */
    readonly ease?: ClipEase;
    /** Custom curve from the previous key, overriding `ease`. */
    readonly curve?: ClipCurve;
}

/** One shape key's weight over a clip, addressed by definition and morph name. */
export interface MorphTrack {
    /** Definition the shape key belongs to. */
    readonly definition: number;
    /** Morph name inside that definition. */
    readonly morph: string;
    readonly keys: readonly WeightKey[];
}

/** One placement's translation key: an offset from its rest position, in millimetres. */
export interface ObjectKey {
    /** Frame the key lands on; frames are whole and keys ascend. */
    readonly at: number;
    readonly offset: Vec3;
    /** Ease from the previous key into this one; defaults to linear. */
    readonly ease?: ClipEase;
    /** Custom curve from the previous key, overriding `ease`. */
    readonly curve?: ClipCurve;
}

/** One placement's translation offsets over a clip. */
export interface ObjectTrack {
    /** Placement name, which the document keeps unique. */
    readonly object: string;
    readonly keys: readonly ObjectKey[];
}

/** Where a clip sits on the project clock, and how it repeats there. */
export interface ClipWindow {
    /** First project frame in the window. */
    readonly start: number;
    /** Window length in frames; a stored clip's length must equal this. */
    readonly len: number;
    /** What happens after the window's own length has elapsed. */
    readonly loopMode?: ClipLoopMode;
}

/** What happens after one pass of a clip. */
export type ClipLoopMode = 'once' | 'repeat' | 'ping-pong';

/** Keyed joints, joint offsets and shape-key weights over a length in frames. */
export interface Clip {
    readonly name: string;
    /** Native affine payload returned by importFbxMotion. */
    readonly fbxMotionJson?: string;
    /** Native independent translation curves returned by importVmdMotion. */
    readonly vmdMotionJson?: string;
    /** Bound motion retaining source seconds, returned by importVrmaMotion. */
    readonly timedMotionJson?: string;
    /** Clip length in frames; a repeating clip returns to its first pose here. */
    readonly length: number;
    /** Hold the last key, repeat from the start, or retrace; defaults to once. */
    readonly loopMode?: ClipLoopMode;
    /** Where the clip sits on the project clock; absent means frame zero. */
    readonly window?: ClipWindow;
    readonly tracks: readonly JointTrack[];
    /** Joint offsets; a GLB export writes them as `translation` channels. */
    readonly translations?: readonly TranslationTrack[];
    /** Placement offsets; a GLB export writes them on the mesh nodes. */
    readonly objects?: readonly ObjectTrack[];
    /** Shape-key weights; a GLB export writes them as `weights` channels. */
    readonly morphs?: readonly MorphTrack[];
}

/** A skeleton, a clip and the frame to evaluate. */
export interface ClipSampleOptions {
    readonly joints: readonly JointDeclaration[];
    readonly clip: Clip;
    readonly frame: number;
    /** Clamp hinged joints to their range; defaults to true. */
    readonly clamp?: boolean;
}

/** What one sample produced. */
export interface ClipSampleResult {
    /** Turns at the sampled frame, ready to pass as `pose.rotations`. */
    readonly rotations: readonly JointRotation[];
    /** Names of the joints a hinge limited; empty when nothing was clamped. */
    readonly clamped?: readonly string[];
    readonly frame: number;
    readonly length: number;
    readonly loopMode: ClipLoopMode;
}

/** Poses a declared skeleton and answers every joint's head and tail. */
export function poseSkeleton(skeleton: SkeletonDeclaration, options: PoseOptions = {}): PoseResult {
    const request = { ...skeleton, clamp: options.clamp ?? true };
    return native.skeletalAnimationPose(request);
}

/** Deforms local positions with linear blend skinning under one pose. */
export function deformSkin(options: DeformOptions): DeformResult {
    return native.skeletalAnimationDeform(options);
}

/** Space in which a pose corrective's offsets are authored. */
export type PoseCorrectiveSpace = 'bind' | 'pose';

/** One angle-to-weight key of a joint-driven corrective curve. */
export interface PoseCorrectiveKey {
    readonly degrees: number;
    readonly weight: number;
}

/** One joint-angle driven corrective shape, applied once in its authored space. */
export interface PoseCorrective {
    readonly name: string;
    readonly joint: string;
    readonly axis: Vec3;
    readonly space: PoseCorrectiveSpace;
    readonly curve: readonly PoseCorrectiveKey[];
    readonly deltas: readonly Vec3[];
}

/** Skinning with optional joint-angle driven pose correctives. */
export interface CorrectedDeformOptions extends DeformOptions {
    readonly correctives?: readonly PoseCorrective[];
}

/** One evaluated corrective weight in declaration order. */
export interface PoseCorrectiveWeight {
    readonly name: string;
    readonly weight: number;
}

/** Deformed positions plus the corrective weights the pose applied. */
export interface CorrectedDeformResult {
    readonly positions: readonly Vec3[];
    readonly correctives: readonly PoseCorrectiveWeight[];
}

/** Deforms positions with skinning and applies joint-angle driven correctives once. */
export function deformSkinWithCorrectives(options: CorrectedDeformOptions): CorrectedDeformResult {
    return native.skeletalAnimationDeformWithCorrectives(options);
}

/** Solves a two-bone chain; an unreachable target keeps the bone lengths. */
export function solveTwoBone(chain: InverseKinematicsOptions): InverseKinematicsSolution {
    return native.skeletalAnimationInverseKinematics(chain);
}

/**
 * Samples a keyed clip at one frame and answers the turns it produced.
 *
 * The result is the same axis-and-angle shape a pose takes, so it can be handed
 * straight to `poseSkeleton`, `deformSkin` or a render's `pose`. Joints the clip
 * does not key stay at rest and are left out of `rotations`.
 */
export function sampleClip(options: ClipSampleOptions): ClipSampleResult {
    const request = { ...options, clamp: options.clamp ?? true };
    return native.skeletalAnimationSample(request);
}
