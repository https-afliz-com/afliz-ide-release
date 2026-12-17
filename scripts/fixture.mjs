// Stub workspace for the sandbox and e2e tests: a tiny, committed Git project.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const FILES = {
  'README.md': '# Sandbox project\n\nStub data for the KOY sandbox. Safe to break — `npm run sandbox:reset` recreates it.\n',
  'package.json': JSON.stringify({ name: 'koy-sandbox-project', version: '1.0.0', private: true, type: 'module', scripts: { test: 'node --test' } }, null, 2) + '\n',
  'src/math.js': 'export function add(a, b) {\n  return a + b;\n}\n',
  'src/greet.js': "export function greet(name) {\n  return `Hello, ${name}!`;\n}\n",
  'test/math.test.js': "import test from 'node:test';\nimport assert from 'node:assert/strict';\nimport { add } from '../src/math.js';\n\ntest('add', () => assert.equal(add(2, 3), 5));\n",
};

export function createWorkspace(dir) {
  fs.rmSync(dir, { recursive: true, force: true });
  for (const [rel, body] of Object.entries(FILES)) {
    fs.mkdirSync(path.dirname(path.join(dir, rel)), { recursive: true });
    fs.writeFileSync(path.join(dir, rel), body);
  }
  const git = (...a) => execFileSync('git', a, { cwd: dir, stdio: 'ignore' });
  git('init', '-q', '-b', 'main');
  git('config', 'user.email', 'sandbox@koy.local'); git('config', 'user.name', 'KOY Sandbox');
  git('add', '-A'); git('commit', '-q', '-m', 'Sandbox fixture');
  return dir;
}
