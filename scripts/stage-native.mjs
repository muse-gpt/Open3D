import { copyFileSync, existsSync, mkdirSync } from 'node:fs';
import { resolve } from 'node:path';

const TARGETS = {
    'win32-x64': { triple: 'x86_64-pc-windows-msvc', library: 'open3d_napi.dll' },
    'darwin-x64': { triple: 'x86_64-apple-darwin', library: 'libopen3d_napi.dylib' },
    'darwin-arm64': { triple: 'aarch64-apple-darwin', library: 'libopen3d_napi.dylib' },
    'linux-x64': { triple: 'x86_64-unknown-linux-gnu', library: 'libopen3d_napi.so' },
    'linux-arm64': { triple: 'aarch64-unknown-linux-gnu', library: 'libopen3d_napi.so' },
};

const args = process.argv.slice(2);
const argument = (name) => {
    const index = args.indexOf(name);
    return index >= 0 ? args[index + 1] : undefined;
};
const host = `${process.platform}-${process.arch}`;
const targetName = argument('--target') ?? process.env.OPEN3D_NATIVE_TARGET ?? host;
const target = TARGETS[targetName];
if (!target) {
    console.error(`unsupported native target ${targetName}; expected one of ${Object.keys(TARGETS).join(', ')}`);
    process.exit(1);
}

const platform = resolve(`projects/open3d.ts/platforms/open-3d-${targetName}`);
const targetDir = process.env.CARGO_TARGET_DIR ? resolve(process.env.CARGO_TARGET_DIR) : resolve('target');
const candidates = [
    resolve(targetDir, 'release', target.library),
    resolve(targetDir, target.triple, 'release', target.library),
];
const source = candidates.find((candidate) => existsSync(candidate));
if (!source) {
    console.error(`missing ${target.library} for ${targetName}, build the crate first; tried:\n${candidates.map((line) => `  - ${line}`).join('\n')}`);
    process.exit(1);
}

mkdirSync(platform, { recursive: true });
const destination = resolve(platform, `open-3d.${targetName}.node`);
copyFileSync(source, destination);
console.log(`staged ${destination}`);