// Nifty project configuration for publishing `@wae/open-3d` packages.
// Native and WebAssembly packages are listed before the main SDK so the SDK's
// optional platform dependency resolves from the registry on first release.
export default {
    publish: {
        packages: [
            "@wae/open-3d-win32-x64",
            "@wae/open-3d-unknown-wasm32",
            "@wae/open-3d",
        ],
    },
    trust: {
        npm: {
            repo: "muse-gpt/Open3D",
            file: "publish-npm.yml",
            environment: "NPM_PUBLISH",
        },
    },
};
