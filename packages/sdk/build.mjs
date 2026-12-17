// Builds the SDK release package: dist/koy-sdk-<version>.tgz (attached to each release; `npm install <url-or-file>`).
//   index.mjs / index.cjs        KoyClient — any JavaScript runtime with fetch (Node 20+, Deno, Bun, browsers)
//   headless.cjs / headless.mjs  startHeadless() — starts the koy-gateway program (Node 20+): KOY_GATEWAY_BIN, next to
//                                this file, or koy-gateway on PATH (each release attaches the binaries)
//   types/                       TypeScript declarations
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { build } from 'esbuild';
import { assertNoSandbox } from '../../scripts/production-build.mjs';

const root = path.resolve('../..');
const version = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8')).version;
const out = path.resolve('dist/package');
fs.rmSync('dist', { recursive: true, force: true }); fs.mkdirSync(out, { recursive: true });

// 1. The client: small, no Node-only code.
for (const [format, ext] of [['esm', 'mjs'], ['cjs', 'cjs']])
  await build({ entryPoints: ['src/index.ts'], outfile: `${out}/index.${ext}`, bundle: true, format, platform: 'neutral', target: 'es2022', logLevel: 'warning',
    mainFields: ['module', 'main'], external: ['zod'] });

// 2. The headless gateway launcher: CommonJS (plus an ESM entry that loads it).
await build({ entryPoints: ['src/headless.ts'], outfile: `${out}/headless.cjs`, bundle: true, format: 'cjs', platform: 'node', target: 'node20', minify: true,
  logLevel: 'warning', define: { 'process.env.KOY_SDK_VERSION': JSON.stringify(version) } });
assertNoSandbox(`${out}/headless.cjs`);
fs.writeFileSync(`${out}/headless.mjs`, "import { createRequire } from 'node:module';\nconst h = createRequire(import.meta.url)('./headless.cjs');\nexport const startHeadless = h.startHeadless;\n");

// 3. Types: the SDK's own declarations, with the shared schemas they use.
const tmp = path.resolve('dist/types-build');
fs.writeFileSync('dist/tsconfig.types.json', JSON.stringify({ extends: '../../../tsconfig.base.json',
  compilerOptions: { noEmit: false, declaration: true, emitDeclarationOnly: true, outDir: tmp, rootDir: path.join(root, 'packages'), types: ['node'],
    paths: { '@koy/shared': [path.join(root, 'packages/shared/src/index.ts')] } },
  files: [path.resolve('src/index.ts')] }));
execFileSync(process.execPath, [path.join(root, 'node_modules/typescript/bin/tsc'), '-p', 'dist/tsconfig.types.json'], { stdio: 'inherit' });
fs.cpSync(tmp, `${out}/types`, { recursive: true });
const sdkTypes = `${out}/types/sdk/src/index.d.ts`;
fs.writeFileSync(sdkTypes, fs.readFileSync(sdkTypes, 'utf8').replaceAll("'@koy/shared'", "'../../shared/src/index'"));
// ESM type files need explicit extensions on relative imports (TypeScript's node16 / nodenext resolution).
for (const f of fs.readdirSync(`${out}/types`, { recursive: true }).map(String).filter((x) => x.endsWith('.d.ts')).map((x) => `${out}/types/${x}`))
  fs.writeFileSync(f, fs.readFileSync(f, 'utf8').replace(/(from\s+|import\()(['"])(\.\.?\/[^'"]+?)(?<!\.js)\2/g, '$1$2$3.js$2'));
fs.writeFileSync(`${out}/index.d.ts`, "export * from './types/sdk/src/index.js';\n");
fs.writeFileSync(`${out}/headless.d.ts`, `import { KoyClient } from './index.js';
export interface HeadlessOptions { dataDir?: string; port?: number; host?: string; token?: string; version?: string; bin?: string }
export interface Headless { url: string; token: string; client: KoyClient; close(): Promise<void> }
/** Start a KOY gateway (the koy-gateway program, production: your models and keys, stored encrypted in dataDir, default ~/.koy/headless). */
export function startHeadless(o?: HeadlessOptions): Promise<Headless>;
`);

// 4. package.json, README, LICENSE → npm pack.
fs.writeFileSync(`${out}/package.json`, JSON.stringify({
  name: '@koy/sdk', version, description: 'KOY IDE SDK — a typed client for the KOY gateway, and a headless gateway for Node',
  license: 'SEE LICENSE IN LICENSE', author: 'Anh Luu Services Co. Ltd. <support@afliz.com>', homepage: 'https://github.com/https-afliz-com/koy-ide-releases',
  type: 'module', main: './index.cjs', module: './index.mjs', types: './index.d.ts', engines: { node: '>=20' },
  exports: { '.': { types: './index.d.ts', import: './index.mjs', require: './index.cjs' }, './headless': { types: './headless.d.ts', import: './headless.mjs', require: './headless.cjs' } },
  dependencies: { zod: '^4.1.0' },
}, null, 2) + '\n');
fs.copyFileSync(path.join(root, 'docs/SDK.md'), `${out}/README.md`);
fs.copyFileSync(path.join(root, 'LICENSE'), `${out}/LICENSE`);
fs.rmSync(tmp, { recursive: true, force: true }); fs.rmSync('dist/tsconfig.types.json');
execFileSync('npm', ['pack', out, '--pack-destination', path.resolve('dist')], { stdio: 'ignore' });
fs.renameSync(path.resolve(`dist/koy-sdk-${version}.tgz`), path.resolve(`dist/koy-sdk-${version}.tgz`));
console.log(`dist/koy-sdk-${version}.tgz`);
