/**
 * Attachment-local bone chains over the native rules: main joints keep their
 * indices, local joints are namespaced by instance path, detaching cleans
 * derived joints while stored action tracks sleep until a compatible chain
 * attaches again.
 */
import { native } from './native.js';
import type {
    LocalChain,
    LocalChainApplyResult,
    LocalChainMainJoint,
    LocalChainOperation,
    LocalChainResolved,
    LocalChainState,
    LocalChainTrack,
} from './native.js';

export type {
    LocalChain,
    LocalChainApplyResult,
    LocalChainJoint,
    LocalChainKey,
    LocalChainMainJoint,
    LocalChainOperation,
    LocalChainResolved,
    LocalChainResolvedJoint,
    LocalChainState,
    LocalChainTrack,
} from './native.js';

/** Creates an empty local chain state around one main skeleton. */
export function createLocalChainState(mainJoints: readonly LocalChainMainJoint[]): LocalChainState {
    return { mainJoints: [...mainJoints], attached: [], tracks: [] };
}

/** Resolves main and attachment local joints with active and sleeping tracks. */
export function resolveLocalChains(state: LocalChainState): LocalChainResolved {
    return native.localChainResolve(state);
}

/** Applies one attach, detach or track write and answers the next state. */
export function applyLocalChain(state: LocalChainState, operation: LocalChainOperation): LocalChainApplyResult {
    return native.localChainApply({ state, operation });
}

/** Stateful session wrapper for authoring local chains and their action tracks. */
export class LocalChainSession {
    private state: LocalChainState;

    constructor(mainJoints: readonly LocalChainMainJoint[]) {
        this.state = createLocalChainState(mainJoints);
    }

    /** Most recently published state; further calls start from it. */
    get snapshot(): LocalChainState {
        return this.state;
    }

    /** Resolves the current state without changing it. */
    resolve(): LocalChainResolved {
        return resolveLocalChains(this.state);
    }

    /** Attaches or rebuilds one attachment chain in one step. */
    attach(chain: LocalChain): LocalChainApplyResult {
        return this.apply({ kind: 'attach', chain });
    }

    /** Detaches one attachment chain, cleaning derived joints and sleeping its tracks. */
    detach(owner: string): LocalChainApplyResult {
        return this.apply({ kind: 'detach', owner });
    }

    /** Stores or replaces one local action track without attaching its chain. */
    upsertTrack(track: LocalChainTrack): LocalChainApplyResult {
        return this.apply({ kind: 'upsert-track', track });
    }

    private apply(operation: LocalChainOperation): LocalChainApplyResult {
        const result = applyLocalChain(this.state, operation);
        this.state = result.state;
        return result;
    }
}
