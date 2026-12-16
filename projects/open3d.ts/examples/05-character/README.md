# Winged character blockout

C0/C1 proportion study with 43 editable boxes. Default body scale: 1650 mm.
+Y is up, +Z is forward, +X is the character left. The official reference
guides the silhouette; auxiliary views inform proportions. Hidden wing and
tail roots are estimates. References stay outside the example.

On Windows x64 with Node 24, pnpm 10 and the Rust build prerequisites, start
at the repository root:

    pnpm install --frozen-lockfile
    pnpm run build
    Set-Location projects/open3d.ts/examples/05-character
    pnpm install --ignore-workspace --lockfile=false
    pnpm run check

The example uses the SDK package root and needs no resolver or native override.
The check writes out/character-blockout.json and verifies save/reopen, feet on
the ground, adjustable wing span, and independent chest and pelvis offsets.
buildBlockout accepts heightMm, wingReach, chestOffsetMm and pelvisOffsetMm.
These parameters rebuild the model. There is no live rig, skinning or rendering.
