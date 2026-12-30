/**
 * The modelling document authoring surface.
 *
 * A document is immutable here: `edit` returns a new one together with one
 * result per command, so a host never holds a half-applied model. Lengths are
 * millimetres, rotations are `[x, y, z, w]` unit quaternions, scale must be
 * positive, and a local transform composes as
 * `translation · pivot · rotation · scale · -pivot`.
 */
import { native } from './native.js';
import type { Clip, JointDeclaration, SkeletonDeclaration } from './rig.js';

/** A three-component vector; millimetres wherever it names a position. */
export type Vec3 = readonly [number, number, number];

/** A unit quaternion in `xyzw` order. */
export type Quaternion = readonly [number, number, number, number];

/** A local transform; every member defaults to its identity value. */
export interface Trs {
    readonly translation?: Vec3;
    readonly rotation?: Quaternion;
    readonly scale?: Vec3;
    readonly pivot?: Vec3;
}

/** Builds a unit quaternion from an axis and a turn in degrees, evaluated natively. */
export function quaternionFromAxisAngle(axis: Vec3, degrees: number): Quaternion {
    return native.rotationFromAxisAngle(axis, degrees);
}

/** Composes two unit quaternions applying `inner` first, evaluated natively. */
export function composeQuaternions(outer: Quaternion, inner: Quaternion): Quaternion {
    return native.composeRigid({ outer: { rotation: outer }, inners: [{ rotation: inner }] }).frames[0]!.rotation;
}

/** An axis-aligned box in the coordinate space it was asked in. */
export interface Bounds {
    readonly min: Vec3;
    readonly max: Vec3;
}

/** Counts and bounds of one definition, without pixels. */
export interface MeshPreview {
    readonly definition: number;
    readonly name: string;
    readonly vertices: number;
    readonly faces: number;
    readonly bounds: Bounds;
    /** Named face regions the host can offer as selections. */
    readonly groups: readonly string[];
    /** Face corners that already carry a texture coordinate. */
    readonly uvCorners: number;
    /** Edges marked as seams. */
    readonly seams: number;
    /** Layers in the modifier stack. */
    readonly modifiers: number;
    /** Faces after the stack is evaluated; the cage is unchanged. */
    readonly evaluatedFaces: number;
    /** Vertices after the stack is evaluated. */
    readonly evaluatedVertices: number;
    /** Whether the stack evaluates; when false the counts fall back to the cage. */
    readonly stackOk: boolean;
    /** Whether the definition carries per-vertex skin weights. */
    readonly skinned: boolean;
    /** Vertices with weights; zero when the definition is not skinned. */
    readonly weightedVertices: number;
    /** Shape keys on this definition. */
    readonly morphs: number;
}

/** One non-destructive operator on a definition. */
export type Modifier =
    | {
          readonly kind: 'bevel';
          readonly edges: readonly (readonly [number, number])[];
          readonly width: number;
          /** Only one segment is implemented: a chamfer, not a fillet. */
          readonly segments?: number;
      }
    | { readonly kind: 'mirror'; readonly axis: 'x' | 'y' | 'z'; readonly tolerance?: number }
    | { readonly kind: 'subdivide'; readonly levels?: number };

/** How a set of faces is named: explicit ids, a stored region, or a local box. */
export type FaceSelection =
    | { readonly kind: 'ids'; readonly ids: readonly number[] }
    | { readonly kind: 'group'; readonly name: string }
    | { readonly kind: 'bounds'; readonly min: Vec3; readonly max: Vec3 };

/** One vertex's link to a joint inside the host's skeleton. */
export interface SkinInfluence {
    /** Index into the skeleton the definition is bound to. */
    readonly joint: number;
    /** Weight in (0, 1]; the influences of one vertex sum to one. */
    readonly weight: number;
}

/** One vertex and the joints that carry it. */
export interface VertexWeights {
    readonly vertex: number;
    readonly influences: readonly SkinInfluence[];
}

/** One vertex's displacement inside a shape key. */
export interface VertexOffset {
    readonly vertex: number;
    readonly offset: Vec3;
}

/** Region a shape field is limited to, independent of its Gaussian falloff. */
export type ShapeFieldMask =
    | { readonly kind: 'all' }
    | { readonly kind: 'ids'; readonly ids: readonly number[] }
    | { readonly kind: 'bounds'; readonly min?: Vec3; readonly max?: Vec3 };

/** Where a shape field takes its weights from. */
export type ShapeFieldBasis = 'rest' | 'current';

/** Symmetry rule of a shape field. */
export type ShapeSymmetry = 'none' | 'mirror-x';

/**
 * One Gaussian displacement layer: peak one, per-axis standard deviation
 * `sigma` in millimetres and a separate full-weight `displacement`.
 */
export interface GaussianField {
    /** Local centre in millimetres. */
    readonly center: Vec3;
    /** Per-axis standard deviation in millimetres; each finite and greater than zero. */
    readonly sigma: Vec3;
    /** Displacement at weight one, in millimetres. */
    readonly displacement: Vec3;
    /** Region the field acts on; absent applies everywhere. */
    readonly mask?: ShapeFieldMask;
    /** Sample positions: batch start (`rest`, default) or just before this layer (`current`). */
    readonly basis?: ShapeFieldBasis;
    /** Weights at or below this threshold are dropped; default zero. */
    readonly threshold?: number;
    /** Mirror the field across the local X = 0 plane; default `none`. */
    readonly symmetry?: ShapeSymmetry;
}

/** A named shape key: per-vertex offsets scaled by a weight. */
export interface Morph {
    readonly name: string;
    /** Defaults to zero, which leaves the mesh untouched. */
    readonly weight?: number;
    /** Vertices this shape key moves; the rest stay put. */
    readonly offsets?: readonly VertexOffset[];
}

/** One live vertex of a definition, with its stable id. */
export interface DocumentVertex {
    readonly id: number;
    readonly position: Vec3;
}

/** One elliptical profile row: height, X/Z radii and Z centre offset, in millimetres. */
export interface ProfileRow {
    readonly y: number;
    readonly rx: number;
    readonly rz: number;
    readonly zc: number;
}

/** One cubic Bezier span of a piecewise curve chain; `weight` is its normalized share of the range. */
export interface BezierSpan {
    readonly points: readonly [Vec3, Vec3, Vec3, Vec3];
    readonly weight: number;
}

/** One bone segment in local millimetres attached to a skeleton joint. */
export interface BoneSegment {
    readonly joint: number;
    readonly head: Vec3;
    readonly tail: Vec3;
}

/** One command of a batch. Anything else is refused by the core. */
export type Command =
    | { readonly kind: 'add-boxy'; readonly name: string; readonly size: Vec3 }
    | {
          readonly kind: 'add-mesh';
          readonly name: string;
          /** Local positions in millimetres. */
          readonly positions: readonly Vec3[];
          /** Face loops as indexes into `positions`. */
          readonly faces: readonly (readonly number[])[];
      }
    | {
          readonly kind: 'loft';
          readonly name: string;
          /** Ordered rings, each with the same corner count and winding. */
          readonly sections: readonly (readonly Vec3[])[];
          /** A closed profile becomes a tube; an open one stays a sheet. */
          readonly closedProfile?: boolean;
          /** Caps both ends of a closed profile; defaults to true. */
          readonly capEnds?: boolean;
      }
    | {
          readonly kind: 'boolean';
          readonly operation: 'union' | 'subtract' | 'intersect';
          readonly operations: readonly ConstructionOperation[];
      }
    | {
          readonly kind: 'sweep';
          readonly name: string;
          readonly path: readonly Vec3[];
          /** Closed outline in profile space: x across, y up. */
          readonly profile: readonly (readonly [number, number])[];
          /** Roll reference; defaults to +Y. */
          readonly up?: Vec3;
          /** One scale per path point; omit for all one. */
          readonly scales?: readonly number[];
          /** One twist per path point, in degrees; omit for all zero. */
          readonly twist?: readonly number[];
          readonly capEnds?: boolean;
      }
    | {
          readonly kind: 'add-tube';
          readonly name: string;
          /** Path points in local millimetres. */
          readonly points: readonly Vec3[];
          /** Half width at each path point, in millimetres. */
          readonly radii: readonly number[];
          /** Section sides; defaults to eight. */
          readonly sides?: number;
          /** Second-axis ratio; defaults to one. */
          readonly aspect?: number;
          /** Roll reference; defaults to +Z. */
          readonly up?: Vec3;
          readonly capStart?: boolean;
          readonly capEnd?: boolean;
      }
    | {
          readonly kind: 'add-profile-grid';
          readonly name: string;
          /** Profile keys ordered by increasing height. */
          readonly profile: readonly ProfileRow[];
          /** Sampled row count; omit to use the keys themselves. */
          readonly rows?: number;
          /** Column angles in radians, measured from +Z toward +X. */
          readonly angles: readonly number[];
          /** Wrap the last column back to the first; defaults to true. */
          readonly closedU?: boolean;
          /** Cap both ends with pole centres; defaults to false. */
          readonly caps?: boolean;
          /** Pole offset along Y in millimetres; defaults to zero. */
          readonly capOffset?: number;
          /** Orient closed surfaces outward by signed volume; defaults to false. */
          readonly orient?: boolean;
      }
    | {
          readonly kind: 'add-ellipsoid';
          readonly name: string;
          readonly center: Vec3;
          readonly radii: Vec3;
          /** Latitude rings; defaults to ten. */
          readonly rows?: number;
          /** Longitude segments; defaults to sixteen. */
          readonly columns?: number;
      }
    | {
          /** Bake a static ribbon in a scalp control cage's local space, without creating a placement. */
          readonly kind: 'add-hair-card';
          readonly name: string;
          /** Source scalp definition. Regenerate the card after changes to the scalp. */
          readonly definition: number;
          readonly face: number;
          /** Ordered scalp triangle vertex ids and corresponding nonnegative root weights (sum = 1). */
          readonly triangle: readonly [number, number, number];
          readonly barycentric: Vec3;
          /** Cubic handles and tip as offsets from the root in mm. X follows AB, Z is the face normal. */
          readonly guide: readonly [Vec3, Vec3, Vec3];
          /** Root width direction in the same frame, independent of the camera. */
          readonly widthAxis: Vec3;
          /** Full widths at the root and tip in mm. V follows cumulative sampled length. */
          readonly widths: readonly [number, number];
          readonly twistDegrees: number;
          /** 2–512 segments. */
          readonly steps: number;
      }
    | {
          readonly kind: 'add-strand';
          readonly name: string;
          readonly p0: Vec3;
          readonly p1: Vec3;
          readonly p2: Vec3;
          readonly p3: Vec3;
          readonly steps: number;
          readonly width: number;
          readonly thickness: number;
          /** Start taper factor; defaults to 0.85. */
          readonly taperStart?: number;
          /** End taper factor; defaults to 0.04. */
          readonly taperEnd?: number;
          /** Roll reference; defaults to +X. */
          readonly up?: Vec3;
      }
    | {
          readonly kind: 'add-bezier-tube';
          readonly name: string;
          readonly p0: Vec3;
          readonly p1: Vec3;
          readonly p2: Vec3;
          readonly p3: Vec3;
          readonly steps: number;
          readonly radii: readonly number[];
          readonly sides?: number;
          readonly aspect?: number;
          readonly up?: Vec3;
          readonly capStart?: boolean;
          readonly capEnd?: boolean;
      }
    | {
          readonly kind: 'add-ruled-patch';
          readonly name: string;
          /** Leading boundary chain, sampled by weighted spans. */
          readonly leading: readonly BezierSpan[];
          /** Trailing boundary chain, sampled by weighted spans. */
          readonly trailing: readonly BezierSpan[];
          /** Samples along the chains, at least two. */
          readonly rows: number;
          /** Samples across the chord, at least two. */
          readonly columns: number;
          /** Middle displacement vector; omit for a flat sheet. */
          readonly billow?: Vec3;
          /** Span ramp that pins the billow at both ends; defaults to one. */
          readonly ramp?: number;
          /** Reverse face winding when the patch faces the other side. */
          readonly flip?: boolean;
      }
    | {
          readonly kind: 'add-ellipsoid-patch';
          readonly name: string;
          readonly center: Vec3;
          readonly radii: Vec3;
          /** Polar cone angle in radians. */
          readonly coneAngle: number;
          /** Rings between the pole and the rim. */
          readonly rings: number;
          /** Segments around the cap. */
          readonly segments: number;
      }
    | {
          readonly kind: 'add-ellipsoid-shell';
          readonly name: string;
          readonly center: Vec3;
          readonly outer: Vec3;
          readonly inner: Vec3;
          /** Start azimuth in radians. */
          readonly thetaMin: number;
          /** End azimuth in radians. */
          readonly thetaMax: number;
          readonly columns: number;
          readonly rows: number;
          readonly edgeHeight: number;
          readonly edgeSlope: number;
          readonly edgePower: number;
          readonly topElevation: number;
      }
    | {
          readonly kind: 'bridge';
          readonly definition: number;
          /** First ordered ring, by vertex id. */
          readonly a: readonly number[];
          /** Second ordered ring, same length and facing the first. */
          readonly b: readonly number[];
      }
    | {
          readonly kind: 'mark-seams';
          readonly definition: number;
          /** Explicit endpoint pairs. */
          readonly edges?: readonly (readonly [number, number])[];
          /** The boundary edges of a face region, so an outline needs no id list. */
          readonly edgesOf?: FaceSelection;
      }
    | {
          readonly kind: 'unwrap';
          readonly definition: number;
          /** Atlas padding in pixels at `resolution`. */
          readonly padding?: number;
          /** Resolution the padding and the overlap check are measured at. */
          readonly resolution?: number;
      }
    | {
          readonly kind: 'set-uvs';
          readonly definition: number;
          readonly samples: readonly UvSample[];
      }
    | { readonly kind: 'clear-uvs'; readonly definition: number }
    | {
          readonly kind: 'set-weights';
          readonly definition: number;
          /** One record per live vertex; the binding must cover all of them. */
          readonly weights: readonly VertexWeights[];
      }
    | { readonly kind: 'clear-weights'; readonly definition: number }
    | {
          readonly kind: 'paint-weights';
          readonly definition: number;
          /** Joint whose weight the stroke writes. */
          readonly joint: number;
          /** Brush centre, in local millimetres. */
          readonly point: Vec3;
          /** Reach of the stroke, in millimetres. */
          readonly radius: number;
          /** Target weight at the centre, from 0 to 1. */
          readonly weight: number;
      }
    | { readonly kind: 'morph-add'; readonly definition: number; readonly morph: Morph }
    | { readonly kind: 'morph-weight'; readonly definition: number; readonly name: string; readonly weight: number }
    | { readonly kind: 'morph-remove'; readonly definition: number; readonly name: string }
    | { readonly kind: 'modifier-add'; readonly definition: number; readonly modifier: Modifier }
    | { readonly kind: 'modifier-update'; readonly definition: number; readonly index: number; readonly modifier: Modifier }
    | { readonly kind: 'modifier-remove'; readonly definition: number; readonly index: number }
    | { readonly kind: 'modifier-reorder'; readonly definition: number; readonly from: number; readonly to: number }
    | { readonly kind: 'modifier-apply'; readonly definition: number; readonly index: number }
    | { readonly kind: 'place'; readonly name: string; readonly definition: number; readonly transform?: Trs }
    | { readonly kind: 'transform-object'; readonly object: number; readonly transform: Trs }
    | { readonly kind: 'show-object'; readonly object: number; readonly visible: boolean }
    | { readonly kind: 'extrude'; readonly definition: number; readonly point: Vec3; readonly distance: number; readonly tolerance?: number }
    | { readonly kind: 'inset'; readonly definition: number; readonly point: Vec3; readonly amount: number; readonly tolerance?: number }
    | { readonly kind: 'mirror'; readonly definition: number; readonly axis: 'x' | 'y' | 'z'; readonly tolerance?: number }
    | { readonly kind: 'weld'; readonly definition: number; readonly tolerance: number }
    | { readonly kind: 'add-material'; readonly name: string; readonly color: string }
    | {
          readonly kind: 'material-update';
          /** Existing material slot index. */
          readonly slot: number;
          /** New base colour; omit to keep the current colour. */
          readonly color?: string;
          /** Scalar metallic factor in `[0, 1]` multiplying any metallic-roughness map and driving specular; omit to keep. */
          readonly metallicFactor?: number;
          /** Scalar roughness factor in `[0, 1]` multiplying any metallic-roughness map and driving specular; omit to keep. */
          readonly roughnessFactor?: number;
          /** Tangent-space normal map XY strength; omit to keep. */
          readonly normalScale?: number;
      }
    | {
          readonly kind: 'set-material-style';
          /** Existing material slot index. */
          readonly slot: number;
          /** Partial style; absent members keep their current values. */
          readonly style: MaterialStylePatch;
      }
    | {
          readonly kind: 'set-object-material-style';
          /** Target object id (one instance among those sharing a definition). */
          readonly object: number;
          /** Material slot index. */
          readonly slot: number;
          /** Partial override merged over that object's current style; narrow peaks still need the slot's mask. */
          readonly style: MaterialStylePatch;
      }
    | {
          readonly kind: 'clear-object-material-style';
          /** Target object id whose override is removed. */
          readonly object: number;
          /** Material slot index. */
          readonly slot: number;
      }
    | {
          readonly kind: 'define-surface-region';
          /** Definition whose shared surface carries the region. */
          readonly definition: number;
          /** Region name, unique inside that surface. */
          readonly key: string;
          /** Material slot whose texture table supplies the mask. */
          readonly slot: number;
          /** Canonical usage whose mask selects the region; `mask` when omitted. */
          readonly maskUsage?: TextureUsage;
          /** Mask channel that gates the region: `r`, `g`, `b` or `a`. */
          readonly channel?: string;
      }
    | ({
          readonly kind: 'set-surface-patch';
          /** Patch identity `remove-surface-patch` clears later. */
          readonly id: string;
          /** Object the author was looking at; validated, not stored per-object. */
          readonly object: number;
          /** Definition the region belongs to. */
          readonly definition: number;
          /** Region the patch writes onto; it must already be defined. */
          readonly region: string;
      } & SurfaceResponsePatch)
    | {
          readonly kind: 'remove-surface-patch';
          /** Patch identity previously authored. */
          readonly id: string;
      }
    | {
          readonly kind: 'skeleton-set';
          /** Joint records in numbered order; parents are named, not numbered. */
          readonly joints: readonly JointDeclaration[];
      }
    | { readonly kind: 'skeleton-clear' }
    | {
          readonly kind: 'texture-add';
          readonly name: string;
          /** Media type; only `image/png` is written and that is the default. */
          readonly mediaType?: string;
          /** The file bytes as standard base64. */
          readonly data: string;
      }
    | {
          readonly kind: 'texture-assign';
          readonly slot: number;
          /** Texture index, or `null` to go back to the plain colour. */
          readonly texture: number | null;
          /** Which map to fill; base colour when omitted. */
          readonly usage?: TextureUsage;
      }
    | {
          readonly kind: 'clip-add';
          /** The clip, stored with joints by name and shape keys by definition. */
          readonly clip: Clip;
      }
    | { readonly kind: 'clip-remove'; readonly name: string }
    | {
          readonly kind: 'configure-audio';
          readonly numerator: number;
          readonly denominator: number;
          readonly sampleRate: number;
          readonly durationFrames: number;
      }
    | {
          readonly kind: 'audio-asset-add';
          readonly id: string;
          readonly revision?: number;
          /** Media type; defaults to `audio/wav`. */
          readonly mediaType?: string;
          /** The WAV file bytes as standard base64. */
          readonly data: string;
      }
    | { readonly kind: 'audio-asset-remove'; readonly id: string }
    | {
          readonly kind: 'audio-track-add';
          readonly id: string;
          readonly name: string;
          readonly trackKind: AudioTrackKind;
          readonly gain?: number;
          readonly muted?: boolean;
      }
    | {
          readonly kind: 'audio-track-update';
          readonly id: string;
          readonly name?: string;
          readonly gain?: number;
          readonly muted?: boolean;
      }
    | { readonly kind: 'audio-track-remove'; readonly id: string }
    | {
          readonly kind: 'audio-clip-add';
          readonly track: string;
          readonly id: string;
          readonly asset: string;
          readonly startFrame: number;
          readonly sourceIn: number;
          readonly sourceOut: number;
          readonly gain?: number;
          readonly fadeIn?: number;
          readonly fadeOut?: number;
          readonly locked?: boolean;
      }
    | {
          readonly kind: 'audio-clip-update';
          readonly track: string;
          readonly clip: string;
          readonly gain?: number;
          readonly fadeIn?: number;
          readonly fadeOut?: number;
          readonly locked?: boolean;
      }
    | { readonly kind: 'audio-clip-move'; readonly track: string; readonly clip: string; readonly startFrame: number }
    | {
          readonly kind: 'audio-clip-trim';
          readonly track: string;
          readonly clip: string;
          readonly startFrame?: number;
          readonly sourceIn?: number;
          readonly sourceOut?: number;
      }
    | {
          readonly kind: 'audio-clip-split';
          readonly track: string;
          readonly clip: string;
          readonly atFrame: number;
          readonly newClip: string;
      }
    | { readonly kind: 'audio-clip-remove'; readonly track: string; readonly clip: string }
    | { readonly kind: 'audio-insert-frames'; readonly atFrame: number; readonly frames: number }
    | { readonly kind: 'record-model'; readonly record: ModelRecord }
    | { readonly kind: 'forget-model'; readonly path: string }
    | {
          readonly kind: 'attach-model';
          readonly child: string;
          readonly host: string;
          readonly port: string;
          readonly capability?: string;
          readonly version?: number;
          readonly offset?: Trs;
      }
    | { readonly kind: 'detach-model'; readonly path: string }
    | { readonly kind: 'set-model-root'; readonly path: string; readonly transform: Trs }
    | {
          readonly kind: 'set-model-port';
          readonly path: string;
          readonly port: string;
          readonly capability: string;
          readonly version?: number;
      }
    | {
          readonly kind: 'construction-define';
          readonly name: string;
          /** JSON array of `{name,value,min,max,unit}` parameters. Build with `defineConstruction`. */
          readonly parameters: string;
          /** JSON array of construction operations. Build with `defineConstruction`. */
          readonly operations: string;
          readonly localOrigin?: string;
          readonly selectionSets?: string;
      }
    | {
          readonly kind: 'construction-set-parameter';
          readonly definition: number;
          readonly name: string;
          readonly value: number;
      }
    | {
          readonly kind: 'construction-set-selection-sets';
          readonly definition: number;
          /** JSON map of selection set names to strictly ascending operation indexes. */
          readonly selectionSets: string;
      }
    | {
          readonly kind: 'construction-remove-operation';
          readonly definition: number;
          readonly index: number;
      }
    | {
          readonly kind: 'construction-replace-operation';
          readonly definition: number;
          readonly index: number;
          /** JSON construction operation; build with `replaceConstructionOperation`. */
          readonly operation: string;
      }
    | { readonly kind: 'construction-remove'; readonly definition: number }
    | { readonly kind: 'deform-define'; readonly libraryJson: string }
    | { readonly kind: 'deform-set-value'; readonly parameter: string; readonly value: number }
    | { readonly kind: 'deform-reset' }
    | { readonly kind: 'hairstyle-define'; readonly assetJson: string }
    | { readonly kind: 'hairstyle-replace'; readonly assetJson: string }
    | { readonly kind: 'hairstyle-mount' }
    | { readonly kind: 'hairstyle-unmount' }
    | { readonly kind: 'remove-object'; readonly object: number }
    | { readonly kind: 'remove-definition'; readonly definition: number }
    | {
          readonly kind: 'assign-material';
          readonly definition: number;
          /** A local point inside the face to assign; give this or `by`. */
          readonly point?: Vec3;
          /** The faces to assign; give this or `point`. */
          readonly by?: FaceSelection;
          readonly slot: number;
          readonly tolerance?: number;
      }
    | { readonly kind: 'override-material'; readonly object: number; readonly slot: number; readonly material?: number | null }
    | { readonly kind: 'select-faces'; readonly definition: number; readonly by: FaceSelection }
    | { readonly kind: 'group-faces'; readonly definition: number; readonly name: string; readonly by: FaceSelection }
    | { readonly kind: 'ungroup-faces'; readonly definition: number; readonly name: string }
    | {
          readonly kind: 'bevel';
          readonly definition: number;
          /** How far each face retracts from a selected edge, in millimetres. */
          readonly width: number;
          /** Only one segment is implemented: a chamfer, not a fillet. */
          readonly segments?: number;
          /** Explicit endpoint pairs. */
          readonly edges?: readonly (readonly [number, number])[];
          /** The boundary edges of a face region, so a rim needs no id list. */
          readonly edgesOf?: FaceSelection;
      }
    | { readonly kind: 'world-point'; readonly object: number; readonly point: Vec3 }
    | {
          readonly kind: 'move-vertices';
          readonly definition: number;
          /** Live vertex ids moved by the shared `delta`. */
          readonly vertices?: readonly number[];
          /** Shared delta, or per-vertex strokes in `moves`; give exactly one. */
          readonly delta?: Vec3;
          readonly moves?: readonly { readonly vertex: number; readonly delta: Vec3 }[];
      }
    | {
          readonly kind: 'smooth-vertices';
          readonly definition: number;
          readonly vertices: readonly number[];
          readonly iterations?: number;
          readonly strength?: number;
      }
    | { readonly kind: 'delete-vertices'; readonly definition: number; readonly vertices: readonly number[] }
    | { readonly kind: 'sculpt-field'; readonly definition: number; readonly fields: readonly GaussianField[] }
    | {
          readonly kind: 'morph-field-add';
          readonly definition: number;
          readonly name: string;
          readonly weight?: number;
          readonly fields: readonly GaussianField[];
      }
    | {
          readonly kind: 'morph-rotate-add';
          readonly definition: number;
          readonly name: string;
          readonly pivot: Vec3;
          readonly axis: Vec3;
          readonly degrees: number;
          readonly weight?: number;
          readonly mask?: ShapeFieldMask;
      }
    | {
          readonly kind: 'auto-weights';
          readonly definition: number;
          /** Bone segments in local millimetres, grouped by joint. */
          readonly segments: readonly BoneSegment[];
          /** Distance bias in millimetres; must be greater than zero. */
          readonly bias: number;
          /** Inverse-distance power; must be greater than zero. */
          readonly power: number;
          /** Maximum influences per vertex; defaults to four. */
          readonly maxInfluences?: number;
          /** Normalized weight threshold; defaults to zero. */
          readonly threshold?: number;
          /** Maximum bone-segment distance in millimetres; farther joints are skipped. */
          readonly maxDistance?: number;
          /** Live vertex ids whose existing weights stay untouched. */
          readonly locked?: readonly number[];
      };

/** Commands that answer with the edited definition and its preview. */
export type DefinitionResultKind =
    | 'add-boxy'
    | 'add-mesh'
    | 'loft'
    | 'sweep'
    | 'add-tube'
    | 'add-profile-grid'
    | 'add-ruled-patch'
    | 'add-ellipsoid-patch'
    | 'add-ellipsoid-shell'
    | 'add-ellipsoid'
    | 'add-strand'
    | 'add-hair-card'
    | 'bridge'
    | 'clear-uvs'
    | 'set-weights'
    | 'clear-weights'
    | 'paint-weights'
    | 'morph-add'
    | 'morph-weight'
    | 'morph-remove'
    | 'extrude'
    | 'inset'
    | 'mirror'
    | 'weld'
    | 'move-vertices'
    | 'smooth-vertices'
    | 'delete-vertices';

/** A definition was created or edited. */
export interface DefinitionResult {
    readonly kind: DefinitionResultKind;
    readonly definition: number;
    readonly preview: MeshPreview;
    /** The face a point-addressed verb acted on, when there was one. */
    readonly face?: number;
    /** Vertices the binding now covers, for a weight write. */
    readonly weighted?: number;
    /** Vertices a brush stroke touched. */
    readonly painted?: number;
}

/** A placement was created, moved or hidden. */
export interface ObjectResult {
    readonly kind: 'place' | 'transform-object' | 'show-object';
    readonly object: number;
    readonly worldBounds?: Bounds;
    readonly visible?: boolean;
}

/** A material slot was created, recoloured or assigned to a face. */
export interface MaterialResult {
    readonly kind: 'add-material' | 'material-update' | 'assign-material';
    readonly slot: number;
    readonly name?: string;
    readonly color?: string;
    readonly definition?: number;
    readonly face?: number | null;
    /** Every face the assignment reached, in ascending id order. */
    readonly faces?: readonly number[];
}

/** One placement's material override after it was set or cleared. */
export interface MaterialOverrideResult {
    readonly kind: 'override-material';
    readonly object: number;
    readonly slot: number;
    /** Effective target slot, or `null` when the override was cleared. */
    readonly material: number | null;
}

/** A definition was chamfered along the edges it named. */
export interface BevelResult {
    readonly kind: 'bevel';
    readonly definition: number;
    /** How many edges the chamfer consumed. */
    readonly edges: number;
    readonly preview: MeshPreview;
}

/** A local point mapped into world space by one placement. */
export interface WorldPointResult {
    readonly kind: 'world-point';
    readonly object: number;
    readonly point: Vec3;
}

/** One face corner's texture coordinate. */
export interface UvSample {
    readonly face: number;
    readonly corner: number;
    readonly uv: readonly [number, number];
}

/** Seams were added to a definition. */
export interface SeamResult {
    readonly kind: 'mark-seams';
    readonly definition: number;
    readonly seams: number;
    readonly preview: MeshPreview;
}

/** Texture coordinates were written to a definition. */
export interface UvWriteResult {
    readonly kind: 'set-uvs';
    readonly definition: number;
    readonly corners: number;
    readonly preview: MeshPreview;
}

/** What one unwrap produced, in the same terms the core reports. */
export interface UnwrapResult {
    readonly kind: 'unwrap';
    readonly definition: number;
    readonly islands: number;
    readonly faces: number;
    /** Faces left without a complete set of coordinates. */
    readonly missing: readonly number[];
    /** Corners outside the unit square. */
    readonly outside: number;
    /** Faces whose normal opposes the island's dominant direction. */
    readonly flipped: readonly number[];
    /** Atlas cells claimed by more than one face at `resolution`. */
    readonly overlapCells: number;
    readonly resolution: number;
    readonly preview: MeshPreview;
}

/** The stack after one modifier command. */
export interface ModifierResult {
    readonly kind: 'modifier-add' | 'modifier-update' | 'modifier-remove' | 'modifier-reorder' | 'modifier-apply';
    readonly definition: number;
    /** How many layers the stack holds now. */
    readonly modifiers?: number;
    /** Where the added layer sits. */
    readonly index?: number;
    /** Which kind was removed. */
    readonly removed?: string;
    readonly from?: number;
    readonly to?: number;
    readonly preview: MeshPreview;
}

/** How a camera projects: a parallel band or a pinhole angle. */
export type Projection =
    | { readonly kind: 'orthographic'; readonly verticalSize: number }
    | { readonly kind: 'perspective'; readonly verticalFovDegrees: number };

/** Where a review camera stands, in millimetres. */
export interface RenderCamera {
    readonly eye: Vec3;
    readonly target: Vec3;
    /** Defaults to +Y; it only has to be non-parallel to the view. */
    readonly up?: Vec3;
    readonly projection: Projection;
    /** Closest distance that still projects; defaults to 1 mm. */
    readonly near?: number;
    /** Farthest distance that still projects; defaults to 100 m. */
    readonly far?: number;
}

/** One bone a review may draw, in world millimetres. */
export interface ReviewBone {
    readonly head: Vec3;
    readonly tail: Vec3;
}

/** One picture a render can produce. */
export type RenderPass = 'clay' | 'wire' | 'normals' | 'depth' | 'objectId' | 'checker' | 'material' | 'toon' | 'layeredSpecular' | 'bones' | 'weights';

/** Colours of the neutral clay pass; every member has a default. */
export interface RenderShade {
    readonly background?: Vec3;
    readonly clay?: Vec3;
    readonly light?: Vec3;
    readonly ambient?: number;
}

/** A pose applied to skinned definitions for one review picture. */
export interface RenderPose extends SkeletonDeclaration {
    /** Clamp hinged joints to their range; defaults to true. */
    readonly clamp?: boolean;
}

/** One render request: a camera, a frame and the passes to produce. */
/** A versioned GPU appearance preset. Store it apart from the project to repeat a view. */
export type RenderLook = Readonly<{
    version: 1 | 2;
    exposure?: number;
    toneMapping?: boolean;
    faceProtection?: number;
    bloom?: number;
} & ({
    kind: 'toon' | 'toon-default';
    bands?: 2 | 3 | 4 | 5;
    shadowTint?: Vec3;
    rim?: number;
    outline?: number;
} | {
    kind: 'korean' | 'korean-character' | 'semiRealistic' | 'semi-realistic-anime';
    highlightTint?: Vec3;
    broadRoughness?: number;
    narrowRoughness?: number;
    /** Broad weight is 1 minus this value. */
    narrowWeight?: number;
})>;

/** Common illumination kept fixed while comparing appearance presets. */
export interface RenderStudio {
    /** Half-width and half-height of the angular rectangular source; [0,0] is directional. */
    readonly lightExtent?: readonly [number, number];
    readonly keyStrength?: number;
    /** Reflected studio environment intensity for physical looks. */
    readonly environment?: number;
    /** V2 key-light self-shadowing; defaults to on for V2. */
    readonly shadows?: boolean;
}

/** A non-persistent observation contribution; it never changes document data. */
export interface RenderObservation {
    /** Requires the hardware D3D12 channel; it never falls back to CPU. */
    readonly backend?: 'gpu';
    /** GPU MSAA count. Defaults to 4; 1 is for comparison. */
    readonly samples?: 1 | 4;
    /** Uniform specular scale; omitted preserves authored values. */
    readonly specularScale?: number;
    /** When `passes` is omitted, the look selects toon, layeredSpecular or material. */
    readonly look?: RenderLook;
    readonly studio?: RenderStudio;
    /** V2 diagnostic PNG; contributions bypass beauty exposure, curve and post effects. */
    readonly diagnostic?: 'source-color' | 'base-color' | 'normal' | 'direct-diffuse'
        | 'indirect-diffuse' | 'broad-specular' | 'narrow-specular' | 'environment-specular'
        | 'visibility' | 'region-weight' | 'linear-hdr' | 'diffuse-normal';
}

/** Device evidence for a frame that really ran on hardware. */
export interface GpuRenderEvidence {
    readonly adapter: string;
    readonly samples: number;
    readonly draws: number;
    readonly gpuMicros?: number;
    /** GPU microseconds: raster/composite, resolve, post, readback copy. */
    readonly stages?: readonly [number, number, number, number];
    readonly readbackBytes: number;
    readonly layers: number;
    readonly hdr: boolean;
    readonly peak: number;
    readonly overOne: number;
    readonly prepareMs: number;
    readonly submitMs: number;
    readonly displayMs: number;
    readonly pngMs: number;
}

export interface RenderOptions {
    readonly camera: RenderCamera;
    readonly width: number;
    readonly height: number;
    /** Defaults to the clay pass alone. */
    readonly passes?: readonly RenderPass[];
    readonly shade?: RenderShade;
    /** Wire colour. */
    readonly line?: Vec3;
    /** Wire thickness in pixels, rounded and clamped to 1..=4. */
    readonly lineWidth?: number;
    /** Bones the `bones` pass draws over the body, through it on purpose. */
    readonly bones?: readonly ReviewBone[];
    /** Bone colour. */
    readonly bone?: Vec3;
    /** Bone thickness in pixels, rounded and clamped to 1..=4. */
    readonly boneWidth?: number;
    /** Joint whose weight the `weights` pass reads; defaults to joint 0. */
    readonly weightJoint?: number;
    /** Deforms skinned definitions for this picture alone; the document is untouched. */
    readonly pose?: RenderPose;
    /** A stored clip sampled at a project frame, mapped through its window. */
    readonly clip?: { readonly name: string; readonly frame: number; readonly fps?: number };
    /** Explicit depth range; the covered range is used when omitted. */
    readonly depthRange?: readonly [number, number];
    /** Hardware observation: appearance preset, studio rig, samples and diagnostics. */
    readonly observation?: RenderObservation;
}

/** The answer of one render call: raw PNG bytes per pass. */
export interface RenderAnswer {
    readonly width: number;
    readonly height: number;
    readonly coveredPixels: number;
    readonly revision: number;
    readonly images: Readonly<Record<string, Uint8Array>>;
    /** Present when the frame was drawn and read back on the GPU. */
    readonly gpu?: GpuRenderEvidence;
    /** Unclipped little-endian binary16 RGBA, interleaved by pixel, for `linear-hdr`. */
    readonly linearRgba16f?: Uint8Array;
}

/** What to evaluate: a declared pose, a stored clip at a project frame, or neither. */
export interface EvaluateRequest {
    /** A declared skeleton and its rotations; mutually exclusive with `clip`. */
    readonly pose?: RenderPose;
    /** A stored clip sampled at a project frame through its window. */
    readonly clip?: { readonly name: string; readonly frame: number; readonly fps?: number };
    /** Frames per second used for `timeSeconds`; defaults to 24. */
    readonly fps?: number;
}

/** One joint of an evaluation, in skeleton space, millimetres and radians. */
export interface EvaluatedJoint {
    readonly name: string;
    readonly parent: string | null;
    readonly head: Vec3;
    readonly tail: Vec3;
    readonly length: number;
    /** Local turn in `xyzw` order. */
    readonly rotation: Quaternion;
    /** Local translation offset in millimetres. */
    readonly translation: Vec3;
    /** World transform as a column-major 4×4 array, the layout glTF uses. */
    readonly world: readonly number[];
}

/** One shape key and the weight the evaluation actually used. */
export interface EvaluatedMorph {
    readonly definition: number;
    readonly morph: string;
    readonly weight: number;
}

/** One placement and its evaluated world-space geometry. */
export interface EvaluatedObject {
    readonly id: number;
    readonly name: string;
    readonly sourceDefinition: number;
    readonly visible: boolean;
    /** Definition the view assigned; present for visible placements. */
    readonly definition?: number;
    /** Rest placement transform plus any clip offset, column-major 4×4. */
    readonly transform?: readonly number[];
    /** Placement translation offset from the clip, in millimetres. */
    readonly offset?: Vec3;
    /** Deformed world-space vertices; absent for hidden placements. */
    readonly vertices?: readonly DocumentVertex[];
}

/** The complete state at one instant of one revision. */
export interface Evaluation {
    readonly revision: number;
    readonly frame: number | null;
    readonly fps: number;
    readonly timeSeconds: number | null;
    readonly joints: readonly EvaluatedJoint[];
    readonly morphs: readonly EvaluatedMorph[];
    readonly materials: DocumentSummary['materials'];
    readonly objects: readonly EvaluatedObject[];
}

/** A landmark vertex tracked by a health check, named by placement and vertex id. */
export interface AnchorSpec {
    readonly name: string;
    /** Placement name, unique inside the document. */
    readonly object: string;
    /** Live vertex id inside the placement's definition. */
    readonly vertex: number;
}

/** What to check: a declared pose, a stored clip at a project frame, or rest. */
export interface CheckRequest {
    readonly pose?: RenderPose;
    readonly clip?: { readonly name: string; readonly frame: number; readonly fps?: number };
    readonly anchors?: readonly AnchorSpec[];
    /** Allowed rest-pose binding drift in millimetres; defaults to 0.01. */
    readonly restToleranceMm?: number;
}

/** One pixel of a rendered frame to pick, using the same camera and pose as the picture. */
export interface PickRequest {
    readonly camera: RenderCamera;
    readonly width: number;
    readonly height: number;
    /** Pixel column counted from the left edge. */
    readonly x: number;
    /** Pixel row counted from the top edge. */
    readonly y: number;
    readonly pose?: RenderPose;
    readonly clip?: { readonly name: string; readonly frame: number; readonly fps?: number };
}

/** The frontmost surface found at a picked pixel. */
export interface PickHit {
    /** Stable placement id, so a host selects the scene-tree row. */
    readonly object: number;
    readonly name: string;
    /** Source definition the placement points at. */
    readonly definition: number;
    readonly viewDefinition?: number | null;
    readonly visible: boolean;
    /** Effective material slot after overrides. */
    readonly material: number;
    readonly depthMm: number;
    readonly normal: Vec3;
    /** Surface uv when the rasterised face carried coordinates, else null. */
    readonly uv: readonly [number, number] | null;
}

/** What one pixel pick answered. */
export interface PickResult {
    readonly x: number;
    readonly y: number;
    readonly width: number;
    readonly height: number;
    readonly hit: PickHit | null;
}

/** One check finding; only `error` findings make a report fail. */
export interface CheckFinding {
    readonly code: string;
    readonly severity: 'error' | 'warning';
    readonly message: string;
    /** Placement the finding points at, so a host can select it. */
    readonly object?: string;
    /** Definition id the finding points at. */
    readonly definition?: number;
    /** Joint name the finding points at. */
    readonly joint?: string;
}

/** Topology measurement of one definition cage. */
export interface TopologyCheck {
    readonly definition: number;
    readonly name: string;
    readonly closed: boolean;
    readonly boundaryEdges: number;
    readonly nonManifoldEdges: number;
    readonly degenerateFaces: number;
    readonly duplicateVertices: number;
    readonly danglingFaces: number;
    readonly surfaceArea: number;
    readonly signedVolume: number;
}

/** Weight statistics over every binding. */
export interface WeightsCheck {
    readonly skinnedDefinitions: number;
    readonly boundVertices: number;
    readonly maxSumError: number;
    readonly maxInfluences: number;
    readonly valid: boolean;
}

/** One shape key's coverage and validity. */
export interface MorphCheck {
    readonly definition: number;
    readonly name: string;
    readonly weight: number;
    readonly movedVertices: number;
    readonly valid: boolean;
}

/** Rest-pose binding restoration error in world millimetres. */
export interface RestCheck {
    readonly toleranceMm: number;
    readonly objects: number;
    readonly maxErrorMm: number;
    readonly maxErrorObject: string;
    readonly maxErrorVertex: number;
}

/** One joint outside its hinge range. */
export interface LimitCheck {
    readonly joint: string;
    readonly degrees: number;
    readonly low: number;
    readonly high: number;
}

/** Edge strain, face flips and collapsed faces in world millimetres. */
export interface StrainCheck {
    readonly objects: number;
    readonly maxStretch: number;
    readonly minStretch: number;
    readonly maxStretchObject: string;
    readonly maxStretchEdge: readonly [number, number];
    readonly minAreaMm2: number;
    readonly flippedFaces: number;
    readonly degenerateFaces: number;
}

/** One tracked anchor before and after the evaluated pose. */
export interface AnchorCheck {
    readonly name: string;
    readonly object: string;
    readonly vertex: number;
    readonly restMm: Vec3;
    readonly posedMm: Vec3;
    readonly displacementMm: number;
}

/** The health report of one revision at rest and at one instant. */
export interface CheckReport {
    readonly revision: number;
    readonly ok: boolean;
    readonly topology: readonly TopologyCheck[];
    readonly weights: WeightsCheck;
    readonly morphs: readonly MorphCheck[];
    readonly rest: RestCheck;
    readonly limits: readonly LimitCheck[];
    readonly strain: StrainCheck;
    readonly anchors: readonly AnchorCheck[];
    readonly findings: readonly CheckFinding[];
}

/** The images one render produced; each pass is a PNG the host writes itself. */
export class RenderImage {
    readonly width: number;
    readonly height: number;
    /** Pixels geometry reached. */
    readonly coveredPixels: number;
    /** Revision the picture was drawn from. */
    readonly revision: number;
    /** Device evidence when the picture came from the hardware channel. */
    readonly gpu: GpuRenderEvidence | undefined;
    /** Unclipped linear RGBA16F readback for the `linear-hdr` diagnostic. */
    readonly linearRgba16f: Uint8Array | undefined;
    private readonly images: Readonly<Record<string, Uint8Array>>;

    private constructor(answer: RenderAnswer) {
        this.width = answer.width;
        this.height = answer.height;
        this.coveredPixels = answer.coveredPixels;
        this.revision = answer.revision;
        this.images = answer.images;
        this.gpu = answer.gpu;
        this.linearRgba16f = answer.linearRgba16f;
    }

    /** Wraps the typed answer of one render call. */
    static from(answer: RenderAnswer): RenderImage {
        return new RenderImage(answer);
    }

    /** Which passes this render carries, in the order the core reports them. */
    passes(): RenderPass[] {
        return Object.keys(this.images) as RenderPass[];
    }

    /** PNG bytes of one pass; a pass that was not requested throws. */
    png(pass: RenderPass): Uint8Array {
        const bytes = this.images[pass];
        if (bytes === undefined) {
            throw new Error(`invalid_input: the render has no ${pass} pass`);
        }
        return Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    }
}

/** A tube sampled from a cubic Bezier centreline. */
export interface BezierTubeResult {
    readonly kind: 'add-bezier-tube';
    readonly definition: number;
    readonly preview: MeshPreview;
    /** Centreline samples from t = 0 to 1, in definition-local millimetres. */
    readonly samples: readonly Vec3[];
}

/** One layer of a shape field stack. */
export interface ShapeFieldLayer {
    readonly affected: number;
    readonly maxDisplacement: number;
}

/** What one shape field stack changed. */
export interface ShapeFieldResult {
    readonly kind: 'sculpt-field';
    readonly definition: number;
    /** Vertices moved across all layers. */
    readonly affected: number;
    /** Per-layer outcome, in execution order. */
    readonly layers: readonly ShapeFieldLayer[];
    readonly preview: MeshPreview;
}

/** A shape key baked from shape fields. */
export interface MorphFieldResult {
    readonly kind: 'morph-field-add';
    readonly definition: number;
    readonly index: number;
    /** Non-zero offsets stored in the key. */
    readonly offsets: number;
    readonly preview: MeshPreview;
}

/** A shape key baked from one rigid turn about a pivot. */
export interface MorphRotateResult {
    readonly kind: 'morph-rotate-add';
    readonly definition: number;
    readonly index: number;
    /** Non-zero offsets stored in the key. */
    readonly offsets: number;
    readonly preview: MeshPreview;
}

/** What one automatic binding pass produced. */
export interface AutoWeightsResult {
    readonly kind: 'auto-weights';
    readonly definition: number;
    readonly bound: number;
    readonly unbound: readonly number[];
    /** Locked vertices that kept their existing weights. */
    readonly locked: number;
    /** Influences removed by the threshold before the final normalization. */
    readonly trimmed: number;
    readonly preview: MeshPreview;
}

export type CommandResult =
    | DefinitionResult
    | BezierTubeResult
    | ObjectResult
    | MaterialResult
    | MaterialOverrideResult
    | SelectionResult
    | BevelResult
    | WorldPointResult
    | SeamResult
    | UvWriteResult
    | UnwrapResult
    | ModifierResult
    | SkeletonResult
    | TextureResult
    | TextureAssignResult
    | ClipResult
    | ClipRemoveResult
    | AudioConfigureResult
    | AudioAssetAddResult
    | AudioAssetRemoveResult
    | AudioTrackResult
    | AudioTrackRemoveResult
    | AudioClipResult
    | AudioClipSplitResult
    | AudioClipRemoveResult
    | AudioInsertFramesResult
    | RecordModelResult
    | ForgetModelResult
    | RemoveObjectResult
    | RemoveDefinitionResult
    | ShapeFieldResult
    | MorphFieldResult
    | MorphRotateResult
    | AutoWeightsResult
    | SurfaceRegionResult
    | SurfacePatchResult
    | SurfacePatchRemovedResult;

/** One stored clip after it was added. */
export interface ClipResult {
    readonly kind: 'clip-add';
    readonly name: string;
    /** Clips in the document now. */
    readonly clips: number;
}

/** One stored clip after it was removed. */
export interface ClipRemoveResult {
    readonly kind: 'clip-remove';
    readonly removed: string;
    /** Clips in the document now. */
    readonly clips: number;
}

/** Use label of one audio track. */
export type AudioTrackKind = 'dialogue' | 'sfx' | 'ambience' | 'music';

/** One audio clip on a timeline track. */
export interface AudioClipState {
    readonly track: string;
    readonly id: string;
    readonly asset: string;
    readonly startFrame: number;
    /** Absolute project sample where the clip starts under the endpoint rule. */
    readonly startSample: number;
    readonly sourceIn: number;
    readonly sourceOut: number;
    readonly gain: number;
    readonly fadeIn: number;
    readonly fadeOut: number;
    /** Locked clips keep their project frame across inserted pauses. */
    readonly locked: boolean;
}

/** One embedded audio asset and its measured shape. */
export interface AudioAssetState {
    readonly id: string;
    readonly revision: number;
    readonly mediaType: string;
    readonly bytes: number;
    readonly digest: string;
    readonly sampleRate: number;
    readonly frames: number;
}

/** One audio track with its clips. */
export interface AudioTrackState {
    readonly id: string;
    readonly name: string;
    readonly trackKind: AudioTrackKind;
    readonly gain: number;
    readonly muted: boolean;
    readonly clips: readonly AudioClipState[];
}

/** Timeline clock, embedded assets and tracks. */
export interface AudioState {
    readonly numerator: number;
    readonly denominator: number;
    readonly sampleRate: number;
    readonly durationFrames: number;
    readonly totalSamples: number;
    readonly assets: readonly AudioAssetState[];
    readonly tracks: readonly AudioTrackState[];
}

/** Mix window and temporary monitoring overrides. */
export interface AudioMixRequest {
    readonly startFrame?: number;
    readonly endFrame?: number;
    /** Temporary monitor gain, 0..=4; defaults to one. */
    readonly monitorGain?: number;
    /** Temporary solo track ids; empty listens to every unmuted track. */
    readonly soloTracks?: readonly string[];
}

/** One mixed window of interleaved stereo samples. */
export interface AudioMixResult {
    readonly sampleRate: number;
    readonly startSample: number;
    readonly endSample: number;
    readonly channels: number;
    readonly samples: Float32Array;
}

/** Peak bins of one embedded audio asset. */
export interface AudioWaveform {
    readonly sampleRate: number;
    readonly frames: number;
    readonly peaks: readonly number[];
}

/** The timeline audio clock was configured. */
export interface AudioConfigureResult {
    readonly kind: 'configure-audio';
    readonly numerator: number;
    readonly denominator: number;
    readonly sampleRate: number;
    readonly durationFrames: number;
    readonly totalSamples: number;
}

/** One audio asset was embedded. */
export interface AudioAssetAddResult {
    readonly kind: 'audio-asset-add';
    readonly id: string;
    readonly revision: number;
    readonly bytes: number;
    readonly sampleRate: number;
    readonly frames: number;
    readonly digest: string;
    readonly assets: number;
}

/** One audio asset was removed. */
export interface AudioAssetRemoveResult {
    readonly kind: 'audio-asset-remove';
    readonly removed: string;
    readonly assets: number;
}

/** One audio track after an edit. */
export interface AudioTrackResult {
    readonly kind: 'audio-track-add' | 'audio-track-update';
    readonly id: string;
    readonly name: string;
    readonly trackKind: AudioTrackKind;
    readonly gain: number;
    readonly muted: boolean;
    readonly clips: number;
}

/** One audio track was removed. */
export interface AudioTrackRemoveResult {
    readonly kind: 'audio-track-remove';
    readonly removed: string;
    readonly tracks: number;
}

/** One audio clip after an edit. */
export interface AudioClipResult extends AudioClipState {
    readonly kind: 'audio-clip-add' | 'audio-clip-update' | 'audio-clip-move' | 'audio-clip-trim';
}

/** One audio clip was split into two halves. */
export interface AudioClipSplitResult {
    readonly kind: 'audio-clip-split';
    readonly track: string;
    readonly left: AudioClipState;
    readonly right: AudioClipState;
}

/** One audio clip was removed. */
export interface AudioClipRemoveResult {
    readonly kind: 'audio-clip-remove';
    readonly track: string;
    readonly removed: string;
    readonly clips: number;
}

/** A silent pause was inserted into the project frames. */
export interface AudioInsertFramesResult {
    readonly kind: 'audio-insert-frames';
    readonly durationFrames: number;
    readonly totalSamples: number;
    readonly moved: number;
    /** Locked `track/clip` ids at or after the pause point whose frames stayed put. */
    readonly lockedClips: readonly string[];
}

/** One persisted model parameter: a finite number or a colour string. */
export interface ModelParamRecord {
    readonly name: string;
    readonly number?: number;
    readonly color?: string;
}

/** One persisted public port of a model instance. */
export interface ModelPortRecord {
    readonly name: string;
    readonly point: Vec3;
    readonly normal?: Vec3;
    readonly up?: Vec3;
    readonly rotation?: Quaternion;
    readonly capability?: string;
    readonly version?: number;
}

/** Persisted metadata of one placed model instance. */
export interface ModelRecord {
    readonly key: string;
    readonly path: string;
    readonly definitionKey: string;
    readonly params: readonly ModelParamRecord[];
    readonly ports: readonly ModelPortRecord[];
    readonly objects: readonly number[];
    readonly definitions: readonly number[];
    readonly root?: Trs;
    readonly host?: string;
    readonly port?: string;
    readonly portCapability?: string;
    readonly portVersion?: number;
    readonly offset?: Trs;
}

/** A model instance was attached to a host port. */
export interface AttachModelResult {
    readonly kind: 'attach-model';
    readonly child: string;
    readonly host: string;
    readonly port: string;
    readonly capability: string;
    readonly version: number;
}

/** A model instance was detached from its host. */
export interface DetachModelResult {
    readonly kind: 'detach-model';
    readonly path: string;
    readonly removed: boolean;
}

/** A persisted parametric construction was created or re-evaluated. */
export interface ConstructionResult {
    readonly kind: 'construction-define' | 'construction-set-parameter' | 'construction-set-selection-sets' | 'construction-remove-operation' | 'construction-replace-operation';
    readonly definition: number;
    readonly name: string;
    /** JSON array of the current parameters; parse with `constructionParameters`. */
    readonly parametersJson: string;
    readonly operations: number;
    readonly preview: MeshPreview;
}

/** A construction source was removed while its last mesh stayed static. */
export interface ConstructionRemovedResult {
    readonly kind: 'construction-remove';
    readonly definition: number;
    readonly removed: boolean;
    readonly preview: MeshPreview;
}

/** Result of saving or evaluating the project deformation library. */
export interface ProjectDeformCommandResult {
    readonly kind: 'deform-define' | 'deform-set-value' | 'deform-reset';
    /** JSON payload `{library, settings, evaluation}`; parse with `projectDeformState`. */
    readonly deformJson: string;
}

/** Result of saving, replacing, mounting or unmounting the project hairstyle. */
export interface ProjectHairstyleCommandResult {
    readonly kind: 'hairstyle-define' | 'hairstyle-replace' | 'hairstyle-mount' | 'hairstyle-unmount';
    /** JSON payload `{asset, mounted}`; parse with `projectHairstyleResultState`. */
    readonly hairstyleJson: string;
}

/** Limits and current value of one construction dimension. */
export interface ConstructionParameter {
    readonly name: string;
    readonly value: number;
    readonly min: number;
    readonly max: number;
    readonly unit?: string;
}

/** Linear expression `constant + sum(terms[name] * parameter)`. */
export interface LinearExpression {
    readonly constant?: number;
    readonly terms?: Readonly<Record<string, number>>;
}

/** One authored operation of a persistent construction. */
export type ConstructionOperation =
    | {
          readonly kind: 'box';
          readonly size: readonly [LinearExpression, LinearExpression, LinearExpression];
          readonly center?: readonly [LinearExpression, LinearExpression, LinearExpression];
      }
    | {
          readonly kind: 'cylinder';
          readonly radius: LinearExpression;
          readonly innerRadius?: LinearExpression;
          readonly height: LinearExpression;
          readonly center?: readonly [LinearExpression, LinearExpression, LinearExpression];
          readonly axis?: 'x' | 'y' | 'z';
          readonly segments?: number;
      }
    | {
          readonly kind: 'cutBoxThrough';
          readonly axis: 'x' | 'y' | 'z';
          readonly min: readonly [LinearExpression, LinearExpression];
          readonly max: readonly [LinearExpression, LinearExpression];
      }
    | {
          readonly kind: 'cutBoxBlind';
          readonly axis: 'x' | 'y' | 'z';
          readonly side: 'min' | 'max';
          readonly min: readonly [LinearExpression, LinearExpression];
          readonly max: readonly [LinearExpression, LinearExpression];
          readonly depth: LinearExpression;
      }
    | {
          readonly kind: 'cutCylinderBlind';
          readonly axis: 'x' | 'y' | 'z';
          readonly side: 'min' | 'max';
          readonly center?: readonly [LinearExpression, LinearExpression];
          readonly radius: LinearExpression;
          readonly depth: LinearExpression;
          readonly segments?: number;
      }
    | {
          readonly kind: 'cutCylinderThrough';
          readonly axis: 'x' | 'y' | 'z';
          readonly center?: readonly [LinearExpression, LinearExpression];
          readonly radius: LinearExpression;
          readonly segments?: number;
      }
    | {
          readonly kind: 'intersectBox';
          readonly size: readonly [LinearExpression, LinearExpression, LinearExpression];
          readonly center?: readonly [LinearExpression, LinearExpression, LinearExpression];
      }
    | {
          readonly kind: 'chamfer';
          readonly width: LinearExpression;
          readonly segments?: 1;
          /** Evaluated-mesh vertex id pairs; omit to chamfer every edge. */
          readonly edges?: readonly (readonly [number, number])[];
      };

/** Builds the low-level `construction-define` command from structured input. */
export function defineConstruction(input: {
    readonly name: string;
    readonly parameters: readonly ConstructionParameter[];
    readonly operations: readonly ConstructionOperation[];
    readonly localOrigin?: readonly [LinearExpression, LinearExpression, LinearExpression];
    readonly selectionSets?: Readonly<Record<string, readonly number[]>>;
}): Command {
    return {
        kind: 'construction-define',
        name: input.name,
        parameters: JSON.stringify(input.parameters),
        operations: JSON.stringify(input.operations),
        ...(input.localOrigin ? { localOrigin: JSON.stringify(input.localOrigin) } : {}),
        ...(input.selectionSets ? { selectionSets: JSON.stringify(input.selectionSets) } : {}),
    };
}

/** Replaces the named selection sets of a construction and validates indexes. */
export function setConstructionSelectionSets(input: {
    readonly definition: number;
    readonly selectionSets: Readonly<Record<string, readonly number[]>>;
}): Command {
    return {
        kind: 'construction-set-selection-sets',
        definition: input.definition,
        selectionSets: JSON.stringify(input.selectionSets),
    };
}

/** Replaces one authored construction operation and re-evaluates it. */
export function replaceConstructionOperation(input: {
    readonly definition: number;
    readonly index: number;
    readonly operation: ConstructionOperation;
}): Command {
    return {
        kind: 'construction-replace-operation',
        definition: input.definition,
        index: input.index,
        operation: JSON.stringify(input.operation),
    };
}

/** Parses the current parameters of a construction result. */
export function constructionParameters(result: ConstructionResult): ConstructionParameter[] {
    return JSON.parse(result.parametersJson) as ConstructionParameter[];
}

/** A model instance root or port contract was updated. */
export interface ModelPathResult {
    readonly kind: 'set-model-root' | 'set-model-port';
    readonly path: string;
}

/** One model instance record was written or replaced. */
export interface RecordModelResult {
    readonly kind: 'record-model';
    readonly path: string;
    readonly models: number;
}

/** One model instance record removal was answered. */
export interface ForgetModelResult {
    readonly kind: 'forget-model';
    readonly path: string;
    readonly removed: boolean;
    readonly models: number;
}

/** A placement was removed. */
export interface RemoveObjectResult {
    readonly kind: 'remove-object';
    readonly object: number;
    readonly name: string;
}

/** A definition was removed. */
export interface RemoveDefinitionResult {
    readonly kind: 'remove-definition';
    readonly definition: number;
    readonly name: string;
}

/** One embedded texture after it was stored. */
export interface TextureResult {
    readonly kind: 'texture-add';
    /** Texture index inside the document. */
    readonly texture: number;
    readonly name: string;
    /** Decoded byte count, so a host can confirm the payload arrived whole. */
    readonly bytes: number;
}

/** Which map a material slot fills with a texture. */
export type TextureUsage = 'base' | 'normal' | 'metallic-roughness';

/** Product shading class used by `set-material-style`. */
export type ShadingClass = 'classic' | 'skin' | 'hair' | 'cloth' | 'metal' | 'eye';

/**
 * Partial material style patch. All numeric fields are authored values; the
 * rendering math stays native. Surface styles add the dual-lobe and wetness controls.
 */
export interface MaterialStylePatch {
    readonly class?: ShadingClass;
    readonly bands?: readonly number[];
    readonly bandGains?: readonly number[];
    readonly shadowTint?: readonly [number, number, number];
    readonly rimColor?: readonly [number, number, number];
    readonly rimStrength?: number;
    readonly rimPower?: number;
    readonly specularColor?: readonly [number, number, number];
    readonly specularStrength?: number;
    readonly specularPower?: number;
    readonly emission?: readonly [number, number, number];
    readonly emissionStrength?: number;
    readonly backlight?: number;
    readonly backlightColor?: readonly [number, number, number];
    readonly transparencyCutoff?: number;
    readonly maskFloor?: number;
    readonly doubleSided?: boolean;
    readonly faceShadow?: number;
    readonly faceSoftness?: number;
    readonly faceProtect?: number;
    readonly bangStrength?: number;
    readonly hairAniso?: number;
    readonly hairSecondary?: number;
    readonly hairOffset?: number;
    readonly hairRoot?: number;
    readonly hairTip?: number;
    readonly hairTransmission?: number;
    readonly eyeSecondary?: boolean;
    /** Enable the Boost dual-lobe physical specular budget. */
    readonly physicalSpecular?: boolean;
    /** Narrow-lobe roughness (0.04..=1); the broad lobe keeps the base roughness. */
    readonly narrowRoughness?: number;
    /** Narrow-lobe weight (0..=1); requires a `mask` texture binding per slot. */
    readonly narrowWeight?: number;
    /** Runtime wetness overlay (0..=1), independent of authored gloss. */
    readonly wetness?: number;
    /** Shared surface name declared in `Styling.surfaces`. */
    readonly surface?: string;
}

/**
 * Local response values one surface patch writes inside its mask.
 * Absent members keep the region's own value; the hardware contract ranges are
 * enforced natively.
 */
export interface SurfaceResponsePatch {
    /** Linear base colour replacement inside the mask. */
    readonly baseColor?: readonly [number, number, number];
    /** Broad-lobe roughness replacement (0.04..=1). */
    readonly roughness?: number;
    /** Specular scale multiplier inside the mask (0..=4). */
    readonly specularScale?: number;
    /** Narrow-lobe roughness replacement (0.04..=1). */
    readonly narrowRoughness?: number;
    /** Narrow-lobe weight replacement (0..=1). */
    readonly narrowWeight?: number;
    /** Face protection weight (0..=1). */
    readonly faceProtection?: number;
    /** Linear diffuse RGB gain inside the mask. */
    readonly diffuseTint?: readonly [number, number, number];
    /** Diffuse normal blend (0..=1). */
    readonly diffuseNormalBlend?: number;
}

/** A surface region after it was declared on a definition's shared surface. */
export interface SurfaceRegionResult {
    readonly kind: 'define-surface-region';
    readonly definition: number;
    /** Shared surface the region was written onto. */
    readonly surface: string;
    readonly region: string;
}

/** One surface patch after it wrote local response values. */
export interface SurfacePatchResult {
    readonly kind: 'set-surface-patch';
    readonly id: string;
    readonly surface: string;
    readonly region: string;
}

/** The answer of clearing one surface patch. */
export interface SurfacePatchRemovedResult {
    readonly kind: 'remove-surface-patch';
    readonly id: string;
    /** Whether any region carried that patch. */
    readonly removed: boolean;
}

/** Which texture a material slot points at now, or `null` for none. */
export interface TextureAssignResult {
    readonly kind: 'texture-assign';
    readonly slot: number;
    readonly texture: number | null;
    /** The map that changed, echoed so a batch can be read without its commands. */
    readonly usage: TextureUsage;
}

/** The document skeleton after a change. */
export interface SkeletonResult {
    readonly kind: 'skeleton-set' | 'skeleton-clear';
    /** Joints in the skeleton now. */
    readonly joints: number;
    /** Author-facing records in numbered order; a clear answers none. */
    readonly records?: readonly JointDeclaration[];
}

/** A selection answered with the faces it names, in ascending id order. */
export interface SelectionResult {
    readonly kind: 'select-faces' | 'group-faces' | 'ungroup-faces';
    readonly definition: number;
    readonly faces: readonly number[];
    /** Present when the command stored a named region. */
    readonly name?: string;
    readonly preview?: MeshPreview;
    /** Present when the command removed a named region. */
    readonly removed?: boolean;
}

export interface DocumentCounts {
    readonly definitions: number;
    readonly objects: number;
    readonly visibleObjects: number;
    readonly vertices: number;
    readonly faces: number;
    readonly materials: number;
    /** Embedded textures; a material may point at one. */
    readonly textures: number;
    /** Clips stored in the document. */
    readonly clips: number;
    /** Joints of the document skeleton; zero when it has none. */
    readonly joints: number;
}

export interface DocumentObjectSummary {
    readonly id: number;
    readonly name: string;
    readonly definition: number;
    readonly visible: boolean;
    /** Per-placement material slot overrides, in ascending source slot order. */
    readonly materialOverrides: readonly { readonly slot: number; readonly material: number }[];
    readonly worldBounds: Bounds;
}

export interface DocumentSummary {
    readonly schema: string;
    /** Revision the document was saved at. */
    readonly revision: number;
    readonly counts: DocumentCounts;
    readonly previews: readonly MeshPreview[];
    /** Materials; a map is absent when the slot has no texture in that usage. */
    readonly materials: readonly {
        readonly name: string;
        readonly color: string;
        readonly texture?: number | null;
        readonly normalTexture?: number | null;
        readonly metallicRoughnessTexture?: number | null;
    }[];
    /** Names of the clips the document stores, in insertion order. */
    readonly clips: readonly string[];
    readonly objects: readonly DocumentObjectSummary[];
    /** Persisted model instance records in write order. */
    readonly models: readonly ModelRecord[];
    readonly worldBounds: Bounds;
}

export interface DiagnoseRequest {
    /** Restrict the measurement to one definition. */
    readonly definition?: number;
    /** Distance below which two vertices count as the same point, in millimetres. */
    readonly tolerance?: number;
    /** Measure the evaluated mesh (the default) or the control cage. */
    readonly stage?: 'control' | 'evaluated';
}

export interface MeshDiagnosis {
    readonly definition: number;
    readonly name: string;
    readonly closed: boolean;
    readonly boundaryEdges: readonly { readonly a: number; readonly b: number }[];
    readonly nonManifoldEdges: readonly { readonly a: number; readonly b: number }[];
    readonly degenerateFaces: readonly number[];
    readonly duplicateVertices: readonly (readonly number[])[];
    readonly danglingFaces: readonly number[];
    readonly surfaceArea: number;
    readonly signedVolume: number;
    readonly bounds: Bounds;
}

export interface DiagnoseReport {
    readonly tolerance: number;
    readonly closed: boolean;
    readonly meshes: readonly MeshDiagnosis[];
}

export interface ExportRequest {
    /** Export this definition in local space; omit to merge every visible placement. */
    readonly definition?: number;
    /** Optional `o` name line. */
    readonly name?: string;
    /** Coordinate digits; six keeps a millimetre mesh exact enough to re-read. */
    readonly precision?: number;
    /** Export the evaluated mesh (the default) or the control cage. */
    readonly stage?: 'control' | 'evaluated';
}

/** Options of one binary glTF export. */
export interface GlbOptions {
    /** Stored in `asset.generator`. */
    readonly generator?: string;
    /** Frames per second used to turn key frames into glTF seconds; defaults to 24. */
    readonly fps?: number;
    /** Clips baked into the file; each one needs the document skeleton. */
    readonly animations?: readonly Clip[];
    /** Names of clips stored in the document to bake as well. */
    readonly clips?: readonly string[];
}

/** How one authoring feature is affected by a binary glTF export. */
export type GlbLossDisposition = 'baked' | 'dropped' | 'omitted';

/** One explicit bake, drop or omission of a binary glTF export. */
export interface GlbLoss {
    /** Stable machine code such as `modifier-baked` or `clip-not-baked`. */
    readonly code: string;
    /** Whether the feature was baked, dropped or omitted. */
    readonly disposition: GlbLossDisposition;
    /** Affected definition, object, clip or model path. */
    readonly target: string;
    /** Human-readable explanation. */
    readonly detail: string;
}

/** Binary glTF bytes with the explicit list of baked, dropped and omitted features. */
export interface GlbExportResult {
    /** Byte length of `glb`. */
    readonly bytes: number;
    /** Complete self-contained GLB bytes. */
    readonly glb: Uint8Array;
    /** Authoring features folded into the file or left outside glTF. */
    readonly losses: readonly GlbLoss[];
}

/** Static exchange formats written by `exportStatic`. */
export type StaticExportFormat = 'stl' | 'ply' | 'off' | 'obj' | 'dae' | 'gltf' | '3mf' | 'x3d' | 'usda' | 'usdz';

/** One explicit bake, drop or omission of a static export. */
export interface StaticExportLoss {
    /** Stable machine code such as `animations-omitted`. */
    readonly code: string;
    /** Affected document, definition, material or placement. */
    readonly target: string;
    /** Human-readable explanation. */
    readonly detail: string;
}

/** One static export together with sidecar resources and losses. */
export interface StaticExportResult {
    /** Format that produced these bytes. */
    readonly format: StaticExportFormat;
    /** Byte length of `data`. */
    readonly bytes: number;
    /** Complete file bytes; USDA is UTF-8 text. */
    readonly data: Uint8Array;
    /** Sidecar resources keyed by the exact URI the file references. */
    readonly resources: Readonly<Record<string, Uint8Array>>;
    /** Features baked, dropped or left outside the target format. */
    readonly losses: readonly StaticExportLoss[];
}

/** Whether an entity relative to an earlier revision was added, removed or rewritten. */
export type PresenceChange = 'added' | 'removed' | 'changed';

/** Why a shared definition changed. `name` alone never affects geometry or pixels. */
export type DefinitionChangeReason =
    | 'added'
    | 'removed'
    | 'name'
    | 'geometry'
    | 'topology'
    | 'face-material'
    | 'face-groups'
    | 'uv'
    | 'modifiers'
    | 'weights'
    | 'morphs';

/** Why one placement changed. */
export type ObjectChangeReason = 'added' | 'removed' | 'name' | 'definition' | 'transform' | 'visibility' | 'material-override';

/** Stable element ids added to or removed from one kind of element. */
export interface IdDelta {
    readonly before: number;
    readonly after: number;
    readonly kept: number;
    readonly added: readonly number[];
    readonly removed: readonly number[];
}

/** Control-cage topology change; present only when element ids or face loops changed. */
export interface TopologyDelta {
    readonly vertices: IdDelta;
    readonly faces: IdDelta;
}

/** One directly written definition. */
export interface DefinitionChange {
    readonly id: number;
    readonly kind: PresenceChange;
    readonly reasons: readonly DefinitionChangeReason[];
    /** Name after the edit, or before it when the definition was removed. */
    readonly name: string;
    readonly topology?: TopologyDelta;
}

/** One directly written placement. */
export interface ObjectChange {
    readonly id: number;
    readonly kind: PresenceChange;
    readonly reasons: readonly ObjectChangeReason[];
    /** Name after the edit, or before it when the placement was removed. */
    readonly name: string;
}

export interface MaterialChange {
    readonly slot: number;
    readonly name: string;
    readonly change: PresenceChange;
}

export interface TextureChange {
    readonly index: number;
    readonly name: string;
    readonly change: PresenceChange;
}

export interface ClipChange {
    readonly name: string;
    readonly change: PresenceChange;
}

/**
 * The complete invalidation set of one edit, compared against the state it was
 * based on.
 *
 * `definitions` and `objects` list direct writes; `affected` is every placement
 * whose evaluated geometry or appearance may differ, including placements that
 * share an edited definition and were not themselves rewritten. Document-level
 * changes (materials, textures, skeleton, clips) are reported separately so a
 * host can decide what to drop without guessing from an empty list.
 */
export interface ChangeSet {
    readonly definitions: readonly DefinitionChange[];
    readonly objects: readonly ObjectChange[];
    /** Placements to refresh or drop: direct writes plus instances they reach. */
    readonly affected: readonly number[];
    readonly materials: readonly MaterialChange[];
    readonly textures: readonly TextureChange[];
    /** Present when the document skeleton was added, removed or rewritten. */
    readonly skeleton?: PresenceChange;
    readonly clips: readonly ClipChange[];
    /** Present when the timeline audio changed. */
    readonly audio?: PresenceChange;
    /** Present when the persisted model instance records changed. */
    readonly models?: PresenceChange;
    /** Styling scope of the same edit; present on reports produced by this build. */
    readonly styling?: StylingChange;
}

/** One `(object, slot)` pair whose sparse material override changed. */
export interface ObjectStyleChange {
    readonly object: number;
    readonly slot: number;
}

/** Styling scope of one edit, compared category by category. */
export interface StylingChange {
    readonly materialSlots: readonly number[];
    readonly objectStyles: readonly ObjectStyleChange[];
    readonly surfaces: boolean;
    readonly bindings: boolean;
    readonly outline: boolean;
    readonly materialOutlines: boolean;
    readonly groupOutlines: boolean;
    readonly normals: boolean;
    readonly display: boolean;
}

/** Which result shape each command kind answers with. */
export interface CommandResultMap {
    'add-boxy': DefinitionResult;
    'add-mesh': DefinitionResult;
    'loft': DefinitionResult;
    'sweep': DefinitionResult;
    'add-tube': DefinitionResult;
    'add-profile-grid': DefinitionResult;
    'add-ruled-patch': DefinitionResult;
    'add-ellipsoid-patch': DefinitionResult;
    'add-ellipsoid-shell': DefinitionResult;
    'add-ellipsoid': DefinitionResult;
    'add-strand': DefinitionResult;
    'add-hair-card': DefinitionResult;
    'add-bezier-tube': BezierTubeResult;
    'bridge': DefinitionResult;
    'mark-seams': SeamResult;
    'unwrap': UnwrapResult;
    'set-uvs': UvWriteResult;
    'clear-uvs': DefinitionResult;
    'set-weights': DefinitionResult;
    'clear-weights': DefinitionResult;
    'paint-weights': DefinitionResult;
    'morph-add': DefinitionResult;
    'morph-weight': DefinitionResult;
    'morph-remove': DefinitionResult;
    'modifier-add': ModifierResult;
    'modifier-update': ModifierResult;
    'modifier-remove': ModifierResult;
    'modifier-reorder': ModifierResult;
    'modifier-apply': ModifierResult;
    'place': ObjectResult;
    'transform-object': ObjectResult;
    'show-object': ObjectResult;
    'extrude': DefinitionResult;
    'inset': DefinitionResult;
    'mirror': DefinitionResult;
    'weld': DefinitionResult;
    'add-material': MaterialResult;
    'material-update': MaterialResult;
    'skeleton-set': SkeletonResult;
    'skeleton-clear': SkeletonResult;
    'texture-add': TextureResult;
    'texture-assign': TextureAssignResult;
    'clip-add': ClipResult;
    'clip-remove': ClipRemoveResult;
    'configure-audio': AudioConfigureResult;
    'audio-asset-add': AudioAssetAddResult;
    'audio-asset-remove': AudioAssetRemoveResult;
    'audio-track-add': AudioTrackResult;
    'audio-track-update': AudioTrackResult;
    'audio-track-remove': AudioTrackRemoveResult;
    'audio-clip-add': AudioClipResult;
    'audio-clip-update': AudioClipResult;
    'audio-clip-move': AudioClipResult;
    'audio-clip-trim': AudioClipResult;
    'audio-clip-split': AudioClipSplitResult;
    'audio-clip-remove': AudioClipRemoveResult;
    'audio-insert-frames': AudioInsertFramesResult;
    'record-model': RecordModelResult;
    'forget-model': ForgetModelResult;
    'attach-model': AttachModelResult;
    'detach-model': DetachModelResult;
    'set-model-root': ModelPathResult;
    'set-model-port': ModelPathResult;
    'construction-define': ConstructionResult;
    'construction-set-parameter': ConstructionResult;
    'construction-set-selection-sets': ConstructionResult;
    'construction-remove-operation': ConstructionResult;
    'construction-replace-operation': ConstructionResult;
    'construction-remove': ConstructionRemovedResult;
    'deform-define': ProjectDeformCommandResult;
    'deform-set-value': ProjectDeformCommandResult;
    'deform-reset': ProjectDeformCommandResult;
    'hairstyle-define': ProjectHairstyleCommandResult;
    'hairstyle-replace': ProjectHairstyleCommandResult;
    'hairstyle-mount': ProjectHairstyleCommandResult;
    'hairstyle-unmount': ProjectHairstyleCommandResult;
    'define-surface-region': SurfaceRegionResult;
    'set-surface-patch': SurfacePatchResult;
    'remove-surface-patch': SurfacePatchRemovedResult;
    'remove-object': RemoveObjectResult;
    'remove-definition': RemoveDefinitionResult;
    'assign-material': MaterialResult;
    'override-material': MaterialOverrideResult;
    'select-faces': SelectionResult;
    'group-faces': SelectionResult;
    'ungroup-faces': SelectionResult;
    'bevel': BevelResult;
    'world-point': WorldPointResult;
    'move-vertices': DefinitionResult;
    'smooth-vertices': DefinitionResult;
    'delete-vertices': DefinitionResult;
    'sculpt-field': ShapeFieldResult;
    'morph-field-add': MorphFieldResult;
    'morph-rotate-add': MorphRotateResult;
    'auto-weights': AutoWeightsResult;
}

/** The result shape one command kind answers with. */
export type CommandResultOf<K extends Command['kind']> = K extends keyof CommandResultMap ? CommandResultMap[K] : CommandResult;

/** Results of a command tuple, narrowed per command kind. */
export type CommandResults<C extends readonly Command[]> = {
    readonly [I in keyof C]: C[I] extends { readonly kind: infer K extends Command['kind'] } ? CommandResultOf<K> : never;
};

/** The outcome of one atomic batch. */
export interface Commit<C extends readonly Command[] = readonly Command[]> {
    readonly document: ModelDocument;
    /** One result per command, in command order, typed by each command kind. */
    readonly results: CommandResults<C>;
    /** What the batch changed relative to the document it was applied to. */
    readonly changed: ChangeSet;
}

/** Options of one atomic batch. */
export interface EditOptions {
    /**
     * Revision the caller believes it is editing, or the opaque project
     * credential it was planned against (`Project.credential`).
     *
     * A bare number is refused as `stale_revision` when the document has moved
     * on or when a rollback made that revision number ambiguous; a credential
     * also binds the project identity, session generation, monotonic serial
     * and live candidate, so an expired plan can never become valid again.
     */
    readonly base?: number | { readonly project: string; readonly generation: number; readonly serial: number; readonly revision: number; readonly candidate: string | null };
    /**
     * Cancels the batch before it starts. An aborted signal is refused as
     * `cancelled` and leaves the document and its revision untouched.
     */
    readonly signal?: AbortSignal;
}

/**
 * One modelling document: shared definitions, placements and material slots.
 *
 * The class holds the canonical JSON text only, so two instances are equal
 * exactly when their models are, and a caller can save the text anywhere.
 */
export class ModelDocument {
    /** Canonical JSON text of the document. */
    readonly text: string;
    /** Revision the document was saved at; every accepted batch moves it once. */
    readonly revision: number;

    private constructor(text: string) {
        this.text = text;
        this.revision = readRevision(text);
    }

    /** A fresh document: one neutral material, no geometry. */
    static create(): ModelDocument {
        return new ModelDocument(native.docNew());
    }

    /** Opens document text and refuses anything this build cannot read. */
    static open(text: string): ModelDocument {
        native.docSummary(text);
        return new ModelDocument(text);
    }

    /**
     * Applies a batch atomically.
     *
     * A failing command throws and leaves this document untouched, so a host
     * can keep the previous revision. Ids of anything created are in the
     * results, in command order. Passing `base` makes the batch conditional on
     * the revision the caller read.
     */
    edit<const C extends readonly Command[]>(commands: C, options: EditOptions = {}): Commit<C> {
        if (options.signal?.aborted) {
            throw new Error('cancelled: the edit was aborted before it started');
        }
        // Commands travel as decoded values and the answer keeps the canonical
        // document as text, so no host-side JSON parsing or re-stringifying is
        // needed and Node and the browser take the same path. A credential is
        // validated by the owning Project; a bare document only sees its revision.
        const base = typeof options.base === 'number' ? options.base : options.base?.revision;
        const envelope = base === undefined
            ? native.docApply(this.text, commands)
            : native.docApply(this.text, commands, { base });
        // The core answers positional records; stamping each answer with the
        // command kind it came from lets a caller narrow results without casts.
        const results = envelope.results.map((result, index) => ({ ...result, kind: commands[index]!.kind })) as unknown as CommandResults<C>;
        return { document: new ModelDocument(envelope.document), results, changed: envelope.changes as ChangeSet };
    }

    /**
     * Reports what changed between an earlier document and this one.
     *
     * The answer is the same change set a batch carries, so undo, redo and
     * comparisons across a reopen agree on what must be refreshed.
     */
    changesSince(earlier: ModelDocument): ChangeSet {
        return native.docDiff(earlier.text, this.text) as ChangeSet;
    }

    /** Ids, names, counts, previews and world bounds. */
    summary(): DocumentSummary {
        return native.docSummary(this.text) as DocumentSummary;
    }

    /** Measures the topology of one definition or of all of them. */
    diagnose(request: DiagnoseRequest = {}): DiagnoseReport {
        return native.docDiagnose(this.text, request) as DiagnoseReport;
    }

    /**
     * The live vertices of one definition, in local millimetres.
     *
     * A host that binds weights needs the same stable ids the commands answer
     * with, not positions it would have to match by eye.
     */
    vertices(definition: number): readonly DocumentVertex[] {
        return native.docVertices(this.text, { definition }).vertices;
    }

    /** Static OBJ text of one definition, or of every visible placement merged. */
    exportObj(request: ExportRequest = {}): string {
        return native.docExportObj(this.text, request);
    }

    /**
     * Writes every visible placement as one binary glTF.
     *
     * Positions and node translations are metres, rotations and scales are
     * untouched, and per-corner UVs are flipped because glTF's origin is top-left.
     * The bytes are self-contained: no external buffer, image or texture.
     */
    exportGlb(options: GlbOptions = {}): Uint8Array {
        return this.exportGlbReport(options).glb;
    }

    /**
     * Writes every visible placement as one binary glTF together with the
     * explicit bake, drop and omission table of authoring features that glTF
     * cannot carry, such as modifier stacks, dropped shape keys, hidden
     * placements, unrequested clips and model instance state.
     */
    exportGlbReport(options: GlbOptions = {}): GlbExportResult {
        const answer = native.docExportGlb(this.text, options);
        return {
            bytes: answer.bytes,
            glb: Buffer.from(answer.glb.buffer, answer.glb.byteOffset, answer.glb.byteLength),
            losses: answer.losses as GlbLoss[],
        };
    }

    /**
     * Writes the visible scene in one native static exchange format.
     *
     * Object transforms are baked into world millimetres. STL, PLY and OFF
     * carry geometry and base colour only; OBJ returns an MTL library and
     * textures as sidecar resources, COLLADA carries objects, materials, UVs,
     * normals and textures in one XML file, glTF JSON returns an external
     * `scene.bin` plus textures, 3MF stores objects, per-face colours, diffuse
     * textures and UVs in one OPC ZIP package, X3D writes an XML scene with
     * materials, textures as sidecars, UVs and normals, and USDA/USDZ carry materials,
     * UVs and diffuse textures (USDZ stores everything in one ZIP package).
     */
    exportStatic(format: StaticExportFormat): Uint8Array {
        return this.exportStaticReport(format).data;
    }

    /**
     * Writes the visible scene in one static format together with sidecar
     * resources and the explicit bake, drop and omission table.
     */
    exportStaticReport(format: StaticExportFormat): StaticExportResult {
        const answer = native.docExportStatic(this.text, format);
        const resources: Record<string, Uint8Array> = {};
        for (const entry of answer.resources) {
            resources[entry.path] = Buffer.from(entry.data.buffer, entry.data.byteOffset, entry.data.byteLength);
        }
        return {
            format: answer.format as StaticExportFormat,
            bytes: answer.bytes,
            data: Buffer.from(answer.data.buffer, answer.data.byteOffset, answer.data.byteLength),
            resources,
            losses: answer.losses as StaticExportLoss[],
        };
    }

    /**
     * Renders this revision through one camera.
     *
     * Depth is millimetres along the view axis and only visible placements
     * contribute, so a picture can be checked against the model instead of
     * trusted as a screenshot. The caller writes the bytes wherever it wants.
     */
    render(options: RenderOptions): RenderImage {
        return RenderImage.from(native.docRender(this.text, options));
    }

    /**
     * Evaluates this revision at one instant: joint world transforms, effective
     * morph weights, placement transforms and deformed world-space vertices.
     *
     * A `pose` and a `clip` are mutually exclusive; neither asks for the rest
     * state. The document is never rewritten, so the revision stays put.
     */
    evaluate(options: EvaluateRequest = {}): Evaluation {
        return native.docEvaluate(this.text, options) as Evaluation;
    }

    /**
     * Checks this revision at rest and at one instant: topology, weights,
     * shape keys, rest binding restoration, hinge limits, edge strain, face
     * flips and tracked anchor displacement.
     */
    check(options: CheckRequest = {}): CheckReport {
        return native.docCheck(this.text, options) as CheckReport;
    }

    /**
     * Picks the frontmost surface at one pixel of a rendered frame.
     *
     * The camera, size, pose or clip must match the picture being inspected;
     * the answer names the stable placement id, effective material slot, depth
     * and normal, or `hit: null` on an empty pixel. Picking never edits the
     * document and never writes a temporary vertex index back to the cage.
     */
    pick(request: PickRequest): PickResult {
        return native.docPick(this.text, request) as PickResult;
    }

    /** Persisted model instance records in write order. */
    models(): readonly ModelRecord[] {
        return this.summary().models;
    }

    /** Timeline audio state, or `null` before the timeline is configured. */
    audioState(): AudioState | null {
        return (native.audioState(this.text).state as AudioState | null) ?? null;
    }

    /** Mixes a project frame window into interleaved stereo samples. */
    mixAudio(request: AudioMixRequest = {}): AudioMixResult {
        const answer = native.audioMix(this.text, request);
        return {
            sampleRate: answer.sampleRate,
            startSample: answer.startSample,
            endSample: answer.endSample,
            channels: answer.channels,
            samples: new Float32Array(answer.samples),
        };
    }

    /** Exports the timeline audio with persistent mute, gain and fades as PCM16 WAV bytes. */
    exportAudioWav(): Uint8Array {
        return native.audioExportWav(this.text).wav;
    }

    /** Summarizes one embedded asset's waveform into fixed peak bins. */
    audioWaveform(asset: string, bins: number): AudioWaveform {
        return native.audioWaveform(this.text, asset, bins);
    }
}

/** A fresh document; the same value as {@link ModelDocument.create}. */
export function createDocument(): ModelDocument {
    return ModelDocument.create();
}

/** Revision carried by a document text; a document written before revisions reads as zero. */
function readRevision(text: string): number {
    const revision = (JSON.parse(text) as { revision?: unknown }).revision;
    return typeof revision === 'number' ? revision : 0;
}
