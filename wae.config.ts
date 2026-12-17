/**
 * WAE host configuration for Open3D.
 *
 * Pure literals only: WAE parses this file statically and never executes it.
 * Build order is fixed: native -> ts -> ui -> staging. The desktop workbench is
 * a single window; a second launch of the same project is refused so the live
 * session and its unsaved edits are never replaced.
 */
export default {
    native: {
        crate: 'open3d-napi',
        cdylib: 'open3d_napi',
        targets: [
            {
                platform: 'win32',
                arch: 'x64',
                triple: 'x86_64-pc-windows-msvc',
                package: '@wae/open-3d-win32-x64',
                nodeFile: 'open-3d.win32-x64.node',
                dir: 'projects/open3d.ts/platforms/open-3d-win32-x64',
            },
        ],
    },
    packages: [
        {
            name: '@wae/open-3d-win32-x64',
            dir: 'projects/open3d.ts/platforms/open-3d-win32-x64',
            os: ['win32'],
            cpu: ['x64'],
            main: 'open-3d.win32-x64.node',
        },
    ],
    build: {
        ts: { packages: ['@wae/open-3d'] },
        ui: { package: '@wae/open-3d-editor-ui' },
        stage: [
            {
                from: 'projects/open3d.ts/packages/open-3d-editor-ui/dist/static',
                to: 'projects/open3d.ts/packages/open-3d/dist/gui',
                clean: true,
            },
            {
                from: 'projects/open3d.ts/packages/open-3d-viewer-ui/dist/static',
                to: 'projects/open3d.ts/packages/open-3d/dist/gui-viewer',
                clean: true,
            },
        ],
        outputs: [
            'projects/open3d.ts/packages/open-3d/dist/cli.js',
            'projects/open3d.ts/packages/open-3d/dist/gui/index.html',
            'projects/open3d.ts/packages/open-3d/dist/gui-viewer/index.html',
        ],
    },
    window: { mode: 'single', secondLaunch: 'reject' },
};
