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
    WardrobeMigration,
    WardrobeNumberEntry,
    WardrobeOutfit,
    WardrobeProjectParam,
    WardrobeProjectPlan,
    WardrobeProjectRequest,
    WardrobeProjectVisibility,
    WardrobeReport,
    WardrobeStatus,
    WardrobeTargetDeclaration,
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
    WardrobeMigration,
    WardrobeNumberEntry,
    WardrobeOutfit,
    WardrobeProjectParam,
    WardrobeProjectPlan,
    WardrobeProjectRequest,
    WardrobeProjectVisibility,
    WardrobeReport,
    WardrobeStatus,
    WardrobeTargetDeclaration,
};

/** Evaluates one outfit over a capability catalog. */
export function evaluateOutfit(request: WardrobeEvaluateRequest): WardrobeReport {
    return native.wardrobeEvaluate(request);
}

/** Applies one outfit change atomically; incompatible targets publish nothing. */
export function applyOutfit(request: WardrobeApplyRequest): WardrobeCommit {
    return native.wardrobeApply(request);
}

/** Plans one project-bound outfit change from the target character record. */
export function planProjectOutfit(documentText: string, request: WardrobeProjectRequest): WardrobeProjectPlan {
    return native.wardrobeProjectPlan(documentText, request);
}
