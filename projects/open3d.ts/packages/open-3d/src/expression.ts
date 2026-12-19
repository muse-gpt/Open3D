/**
 * Expression channel resolution: manual tracks override automatic drivers per
 * channel, emotion layers preserve, attenuate or block automatic sources, and
 * calibrated limits refuse impossible combinations.
 */
import { native } from './native.js';
import type {
    ExpressionCalibration,
    ExpressionCalibrationChannel,
    ExpressionChannelName,
    ExpressionEmotion,
    ExpressionForbidden,
    ExpressionPolicy,
    ExpressionResolveRequest,
    ExpressionResolvedChannel,
    ExpressionValue,
} from './native.js';

export type {
    ExpressionCalibration,
    ExpressionCalibrationChannel,
    ExpressionChannelName,
    ExpressionEmotion,
    ExpressionForbidden,
    ExpressionPolicy,
    ExpressionResolveRequest,
    ExpressionResolvedChannel,
    ExpressionValue,
};

/** Resolves one performance instant through calibrated channels. */
export function resolveExpressions(request: ExpressionResolveRequest): ExpressionResolvedChannel[] {
    return native.expressionResolve(request);
}
