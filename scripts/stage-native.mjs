import { copyFileSync, existsSync, mkdirSync } from 'node:fs';
import { dirname, resolve } from 'node:path';

const platform = resolve('projects/open3d.ts/platforms/open-3d-win32-x64');
const targetDir = process.env.CARGO_TARGET_DIR ? resolve(process.env.CARGO_TARGET_DIR) : resolve('target');
const artifacts = [
    { source: resolve(targetDir, 'release/open3d_napi.dll'), target: resolve(platform, 'open-3d.win32-x64.node') },
];
for (const { source, target } of artifacts) {
    if (!existsSync(source)) {
        console.error(`missing ${source}, build the crate first`);
        process.exit(1);
    }
}
mkdirSync(platform, { recursive: true });
for (const { source, target } of artifacts) {
    copyFileSync(source, target);
    console.log(`staged ${target}`);
}
