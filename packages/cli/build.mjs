// Bundles the afliz CLI (with the SDK). Headless runs start the koy-gateway program (Rust) — see packages/sdk/src/headless.ts.
//   dist/afliz.cjs             — for this repository
//   dist/afliz-standalone.cjs  — `--standalone`: one self-contained file (Node 20+ only, nothing to install)
//   dist/afliz-release.cjs     — `--release`: self-contained AND production — no sandbox, stub model or demo data; this is
//                                the file attached to releases
import { build } from 'esbuild';
import { assertNoSandbox } from '../../scripts/production-build.mjs';
import { chmodSync, readFileSync } from 'node:fs';
const version = JSON.parse(readFileSync('../../package.json', 'utf8')).version;
const release = process.argv.includes('--release');
const standalone = release || process.argv.includes('--standalone');
const file = release ? 'afliz-release' : standalone ? 'afliz-standalone' : 'afliz';
await build({
  entryPoints: { [file]: 'src/afliz.ts' }, outdir: 'dist', outExtension: { '.js': '.cjs' }, bundle: true, platform: 'node', target: 'node20', format: 'cjs',
  banner: { js: '#!/usr/bin/env node' }, define: { AFLIZ_VERSION: JSON.stringify(version), AFLIZ_EDITION: JSON.stringify(release ? 'production' : 'development') }, minify: standalone,
  alias: { '@koy/sdk/headless': '../sdk/src/headless.ts', '@koy/sdk': '../sdk/src/index.ts' },
  logLevel: 'warning',
});
chmodSync(`dist/${file}.cjs`, 0o755);
if (release) assertNoSandbox(`dist/${file}.cjs`);
