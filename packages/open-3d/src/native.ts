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

export interface NativeBinding {
    version(): string;
    build(): BuildInfo;
    contractSurface(): ContractSurface;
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
