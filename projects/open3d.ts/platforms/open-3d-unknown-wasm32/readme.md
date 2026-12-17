# @wae/open-3d-unknown-wasm32

Browser / wasm32 binding for Open3D. It speaks the same JSON protocol as the
desktop Node-API package and shares one implementation through `open3d` and
`open3d-types`.

```js
import { open3dWasm } from "@wae/open-3d-unknown-wasm32";

const open3d = await open3dWasm();
const document = open3d.docNew();
const applied = open3d.docApply(document, JSON.stringify([{ kind: "add-boxy", name: "crate", size: [100, 100, 100] }]));
```

Artifacts are produced by `pnpm run build:wasm` from
`projects/open3d.rs/exports/open3d-wasm` and copied here. The module has no
file-system, window or Node-API dependency.
