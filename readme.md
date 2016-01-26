# Open3D

Editable three-dimensional modelling and rigging, built on the neutral mesh
domain in [`boost.rs`](https://github.com/oovm/boost.rs). General modelling,
character sculpting and rigging share one source project; static export and the
runtime asset are derived from it.

The authoring basis is frozen before any verb exists: **millimetres**, **Y up**,
**+Z toward the viewer**, **right-handed**, every object stored in **local space
with an explicit pivot**, and **stable ids** for objects and mesh elements that
survive reordering. `contract()` reports that shape so a host can refuse an asset
it would misread.

- `crates/napi` — Node-API surface. Units, axes, winding and identity rules live
  upstream; this layer types and forwards.
- `crates/acceptance` — unit, axis, identity and mesh contract regressions.
- `packages/open-3d` — TypeScript authoring surface (`@wae/open-3d`).

User documentation lives on the site `/d/*` routes; this file only introduces the
repository and its entry points.

Use `importFbxMotion(project, { model, action, name })` to attach an original
FBX action to the project imported from its matching FBX model. The action
keeps its source clock and can be sampled with `project.evaluate({ clip: { name,
frame } })` or rendered with the same clip selection. Set `clip.fps` when the
frame is on a different project clock. This path supports one base layer and
a compatible linear skin; unsupported animation modes return a diagnostic.

## Build

```sh
cargo check --locked --workspace --all-targets
cargo test --locked -p open3d-acceptance
pnpm install && pnpm run typecheck
pnpm run build            # native addon (release) + TypeScript
```

The staged native package is Windows x64 only; other hosts still run the
workspace check and the acceptance suite.

## Licence

Apache-2.0 for code. The original template assets remain CC0.
