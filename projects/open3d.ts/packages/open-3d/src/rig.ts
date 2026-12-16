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

/** Joints plus the pose to solve; an omitted pose is the rest pose. */
export interface SkeletonDeclaration {
    readonly joints: readonly JointDeclaration[];
    readonly rotations?: readonly JointRotation[];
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
export interface IkOptions {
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
export interface IkSolution {
    readonly elbow: Vec3;
    readonly effector: Vec3;
    readonly reached: boolean;
    /** How far the effector fell short, in millimetres; zero when reached. */
    readonly residual: number;
}

/** Poses a declared skeleton and answers every joint's head and tail. */
export function poseSkeleton(skeleton: SkeletonDeclaration, options: PoseOptions = {}): PoseResult {
    const request = { ...skeleton, clamp: options.clamp ?? true };
    return JSON.parse(native.rigPose(JSON.stringify(request))) as PoseResult;
}

/** Deforms local positions with linear blend skinning under one pose. */
export function deformSkin(options: DeformOptions): DeformResult {
    return JSON.parse(native.rigDeform(JSON.stringify(options))) as DeformResult;
}

/** Solves a two-bone chain; an unreachable target keeps the bone lengths. */
export function solveTwoBone(chain: IkOptions): IkSolution {
    return JSON.parse(native.rigIk(JSON.stringify(chain))) as IkSolution;
}
