/**
 * Browser / wasm32 binding for Open3D.
 *
 * Exposes the same JSON protocol as `@wae/open-3d-win32-x64`: document batches,
 * summaries, rendering, picking, rig evaluation and rigid transforms. The wasm
 * module is initialized once per page; every call is synchronous afterwards.
 */
import init, {
    build,
    composeRigid,
    contractSurface,
    docApply,
    docCheck,
    docDiagnose,
    docDiff,
    docEvaluate,
    docExportGlb,
    docExportObj,
    docNew,
    docPick,
    docRender,
    docStamp,
    docSummary,
    docVertices,
    skeletalAnimationDeform,
    skeletalAnimationInverseKinematics,
    skeletalAnimationPose,
    skeletalAnimationSample,
    transformRigid,
    version,
} from "./lib/open3d_wasm.js";

const wasmUrl = new URL("./lib/open3d_wasm_bg.wasm", import.meta.url);

let ready = null;

/** Initializes the module once; later calls reuse the same instance. */
export function open3dWasm() {
    if (!ready) ready = init(wasmUrl).then(() => binding);
    return ready;
}

const binding = {
    version,
    build,
    contractSurface,
    docNew,
    docApply,
    docDiff,
    docStamp,
    docSummary,
    docDiagnose,
    docVertices,
    docExportObj,
    docRender,
    docEvaluate,
    docCheck,
    docPick,
    docExportGlb,
    skeletalAnimationPose,
    skeletalAnimationDeform,
    skeletalAnimationInverseKinematics,
    skeletalAnimationSample,
    transformRigid,
    composeRigid,
};

export default binding;
export {
    build,
    composeRigid,
    contractSurface,
    docApply,
    docCheck,
    docDiagnose,
    docDiff,
    docEvaluate,
    docExportGlb,
    docExportObj,
    docNew,
    docPick,
    docRender,
    docStamp,
    docSummary,
    docVertices,
    skeletalAnimationDeform,
    skeletalAnimationInverseKinematics,
    skeletalAnimationPose,
    skeletalAnimationSample,
    transformRigid,
    version,
};
