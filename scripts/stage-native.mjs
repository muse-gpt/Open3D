import { copyFileSync, existsSync, mkdirSync } from 'node:fs';
import { dirname, resolve } from 'node:path';

const source = resolve('target/release/open3d_napi.dll');
const target = resolve('projects/open3d.ts/platforms/open-3d-win32-x64/open-3d.win32-x64.node');
if (!existsSync(source)) {
    console.error(`missing ${source}, build the crate first`);
    process.exit(1);
}
mkdirSync(dirname(target), { recursive: true });
copyFileSync(source, target);
console.log(`staged ${target}`);
