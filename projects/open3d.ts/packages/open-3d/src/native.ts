/**
 * Native binding loader for `@wae/open-3d`.
 */
import { createRequire } from 'node:module';
import os from 'node:os';

const require = createRequire(import.meta.url);

/** Build provenance of the addon that answered. */
export interface BuildInfo {
    version: string;
    sourceRev: string;
    dirty: boolean;
    /** Revision of the neutral geometry crate this binary compiled against. */
    geometryRev: string;
    profile: 'debug' | 'release';
}

/** The frozen basis a host must agree with before sending authoring work. */
export interface ContractSurface {
    schema: string;
    units: { name: string; perMetre: number };
    up: [number, number, number];
    forward: [number, number, number];
    right: [number, number, number];
    handedness: 'right';
    space: { stored: 'local'; pivot: 'explicit'; worldDerived: true };
    identity: { objects: 'stable-id'; elements: 'stable-id'; reorderStable: true };
    formats: { export: string[]; planned: string[] };
}

/** The object `docApply` answers on both bindings. */
export interface ApplyEnvelope {
    /** The applied document, in its persisted shape. */
    document: unknown;
    /** One answer per command, in command order. */
    results: Record<string, unknown>[];
    /** The change set the batch produced. */
    changes: unknown;
}

export interface NativeBinding {
    version(): string;
    build(): BuildInfo;
    contractSurface(): ContractSurface;
    /** Canonical JSON text of a fresh document. */
    docNew(): string;
    /** Applies a batch; answers `{ document, results, revision, changes }` as an object. */
    docApply(document: string, commands: string, request?: string): ApplyEnvelope;
    /** Reports what changed between two document revisions as JSON text. */
    docDiff(before: string, after: string): string;
    /** Gives restored content a newer revision; the request is `{ revision }`. */
    docStamp(document: string, request: string): string;
    /** Counts, ids and bounds as JSON text. */
    docSummary(document: string): string;
    /** Measured topology as JSON text; the request defaults to `{}`. */
    docDiagnose(document: string, request?: string): string;
    /** Live vertices of one definition as JSON text; the request is `{ definition }`. */
    docVertices(document: string, request: string): string;
    /** OBJ text of one definition or of the merged visible placements. */
    docExportObj(document: string, request?: string): string;
    /** Renders the document; answers `{ width, height, coveredPixels, images }` as JSON text. */
    docRender(document: string, request: string): string;
    /** Evaluates the document at one instant; answers joints, morphs and deformed vertices. */
    docEvaluate(document: string, request?: string): string;
    /** Checks the document at rest and at one instant; answers the health report. */
    docCheck(document: string, request?: string): string;
    /** Writes the visible scene as one binary glTF; answers `{ bytes, glb }`. */
    docExportGlb(document: string, request?: string): string;
    /** Picks the frontmost surface at one pixel; answers `{ x, y, hit }` JSON. */
    docPick(document: string, request: string): string;
    /** Opens the desktop workbench window; the options are JSON text. */
    openGui(options: string): string;
    /** Pumps window messages; answers a JSON array of page requests, or null when gone. */
    pumpEvents(): string | null;
    /** Posts one JSON reply back to the workbench page. */
    guiReply(message: string): void;
    /** Closes the workbench window and releases its session. */
    closeGui(): void;
    /** Whether a workbench window is currently open. */
    isGuiOpen(): boolean;
    /** Poses a declared skeleton; answers `{ joints }` as JSON text. */
    skeletalAnimationPose(request: string): string;
    /** Deforms local positions under a declared pose; answers `{ positions }`. */
    skeletalAnimationDeform(request: string): string;
    /** Solves a two-bone chain; answers `{ elbow, effector, reached, residual }`. */
    skeletalAnimationInverseKinematics(request: string): string;
    /** Samples a keyed clip; answers `{ rotations, clamped, frame, length }`. */
    skeletalAnimationSample(request: string): string;
    /** Transforms a batch of points and directions by one rigid frame. */
    transformRigid(request: string): string;
    /** Composes an outer rigid frame with a batch of inner frames. */
    composeRigid(request: string): string;
}

const PLATFORM_PACKAGE = '@wae/open-3d-win32-x64';

/** Specifiers to try: optional env override, then the platform package. */
export function nativeCandidates(): string[] {
    const override = process.env.OPEN3D_NATIVE;
    const packages = [PLATFORM_PACKAGE];
    return override ? [override, ...packages] : packages;
}

function load(): NativeBinding {
    const errors: string[] = [];
    for (const candidate of nativeCandidates()) {
        try {
            return require(candidate) as NativeBinding;
        }
        catch (error) {
            errors.push(`${candidate}: ${error instanceof Error ? error.message : String(error)}`);
        }
    }
    throw new Error(
        `Open3D native binding is not available for ${os.platform()}-${os.arch()}.\n` +
            `Set OPEN3D_NATIVE to a built .node file, or install ${PLATFORM_PACKAGE}.\n` +
            `Tried:\n${errors.map((line) => `  - ${line}`).join('\n')}`,
    );
}

export const native = load();
