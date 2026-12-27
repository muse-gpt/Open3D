// Nifty project configuration for publishing `@wae/open-3d` packages.
// Every non-private workspace package publishes: the five platform native
// packages, the WebAssembly package and the SDK main package.
export default {
    trust: {
        npm: {
            repo: "muse-gpt/Open3D",
            file: "publish-npm.yml",
            environment: "NPM_PUBLISH",
        },
    },
};