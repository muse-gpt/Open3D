/**
 * Wardrobe capability rules evaluated natively: three-state compatibility,
 * combinations, layered envelopes and one-step atomic outfit changes.
 */
import { native } from './native.js';
import type {
    WardrobeApplyRequest,
    WardrobeCapability,
    WardrobeCatalog,
    WardrobeChange,
    WardrobeCommit,
    WardrobeDiagnostic,
    WardrobeEntry,
    WardrobeEvaluateRequest,
    WardrobeEvidence,
    WardrobeFit,
    WardrobeGarment,
    WardrobeInteraction,
    WardrobeNumberEntry,
    WardrobeOutfit,
    WardrobeReport,
    WardrobeStatus,
} from './native.js';

export type {
    WardrobeApplyRequest,
    WardrobeCapability,
    WardrobeCatalog,
    WardrobeChange,
    WardrobeCommit,
    WardrobeDiagnostic,
    WardrobeEntry,
    WardrobeEvaluateRequest,
    WardrobeEvidence,
    WardrobeFit,
    WardrobeGarment,
    WardrobeInteraction,
    WardrobeNumberEntry,
    WardrobeOutfit,
    WardrobeReport,
    WardrobeStatus,
};

/** Evaluates one outfit over a capability catalog. */
export function evaluateOutfit(request: WardrobeEvaluateRequest): WardrobeReport {
    return native.wardrobeEvaluate(request);
}

/** Applies one outfit change atomically; incompatible targets publish nothing. */
export function applyOutfit(request: WardrobeApplyRequest): WardrobeCommit {
    return native.wardrobeApply(request);
}
