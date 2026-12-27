# Open3D

Code-first 3D modelling, rigging and animation library with Rust and TypeScript APIs.
Modelling, skinning, morphs, clips and export run in Rust; the TypeScript package
`@wae/open-3d` exposes the typed authoring surface and binds to the native Node-API
addon (and a browser WebAssembly package).

Conventions: millimetres, Y up, +Z toward the viewer, right-handed basis, local
object pivots and stable vertex/object identifiers across saves.

## Install

```sh
pnpm add @wae/open-3d
```

The matching native package is installed automatically as an optional
dependency for `win32-x64`, `darwin-x64`, `darwin-arm64`, `linux-x64` and
`linux-arm64`. The browser runtime ships as `@wae/open-3d-unknown-wasm32`.

## Layout

- `projects/open3d.rs/crates/` — Rust domain crates (document, modeling, animation, viewport, exchange, audio, facade).
- `projects/open3d.rs/exports/` — Node-API and WebAssembly bindings.
- `projects/open3d.ts/packages/open-3d` — `@wae/open-3d` TypeScript SDK.
- `projects/open3d.ts/platforms/` — native and WebAssembly runtime packages.

## Build and test

Rust dependencies pin `nightly-2026-11-07` (see `rust-toolchain.toml`).

```sh
cargo check --locked --workspace --all-targets
cargo test --locked -p open3d-acceptance
pnpm install --frozen-lockfile
pnpm run build
pnpm run typecheck
pnpm run test
```

## License

Apache-2.0 (`License.md`).
