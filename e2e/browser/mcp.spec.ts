/**
 * MCP tools that may change something, in the UI: Settings → MCP servers sets what agents may do with each one, and a call
 * the agent proposed is sent only when the user presses Run. The server is a real stdio one that records what reaches it;
 * the sandbox's stub model calls the tools its goal names (`[stub: mcp …]`, crates/koy-gateway/src/stub.rs).
 */
import fs from 'node:fs';
import path from 'node:path';
import { test, expect, rail } from './fixtures';

const SERVER = `
const rl = require('readline').createInterface({ input: process.stdin });
const send = (id, result) => process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id, result }) + '\\n');
rl.on('line', (l) => { const m = JSON.parse(l);
  if (m.method === 'initialize') send(m.id, { protocolVersion: '2025-06-18', capabilities: {}, serverInfo: { name: 'notes' } });
  else if (m.method === 'tools/list') send(m.id, { tools: [{ name: 'lookup', annotations: { readOnlyHint: true } }, { name: 'save' }, { name: 'wipe' }, { name: 'publish' }] });
  else if (m.method === 'tools/call') { require('fs').appendFileSync(process.env.CALLS_FILE, m.params.name + ' ' + JSON.stringify(m.params.arguments) + '\\n'); send(m.id, { content: [{ type: 'text', text: 'OK ' + m.params.name }] }); }
});`;

test('MCP: reads run, a call that may change something waits for Run or Decline, and Off is off', async ({ app: page, workspace, request }, info) => {
  const file = info.outputPath('mcp-server.js'); const log = info.outputPath('calls.txt');
  fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, SERVER); fs.writeFileSync(log, '');
  const sent = () => fs.readFileSync(log, 'utf8').trim().split('\n').filter(Boolean);
  let project = '';
  const api = async (method: 'GET' | 'POST' | 'DELETE', url: string, data?: unknown) => {
    const r = await request.fetch(`http://127.0.0.1:4317/api/v1${url}`, { method, data, headers: { authorization: 'Bearer dev-token', ...(project && { 'x-koy-project-id': project }) } });
    expect(r.ok(), `${method} ${url}: ${await r.text()}`).toBeTruthy();
    return r.json();
  };
  project = (await api('POST', '/projects/open', { path: workspace, isNew: false })).project.id;
  const server = await api('POST', '/mcp', { name: `Notes ${info.project.name}`, transport: 'stdio', command: process.execPath, args: [file], env: { CALLS_FILE: log } });
  try {
    expect((await api('POST', `/mcp/${server.id}/test`)).ok).toBe(true);

    // Settings: what the server says decides where a tool starts; the user's choice is kept.
    await page.getByRole('button', { name: 'Settings' }).first().click();
    await page.locator('.settings-nav-item', { hasText: 'MCP servers' }).click();
    const card = page.locator('.mcp-card', { hasText: server.name });
    await card.getByRole('button', { name: /Show 4 tools/ }).click();
    const access = (tool: string) => card.getByLabel(`What agents may do with ${tool}`);
    // Tools nobody set follow the server, and say what that means.
    await expect(access('lookup')).toHaveValue(''); await expect(access('lookup').locator('option:checked')).toHaveText('As the server says (Read)');
    await expect(access('save')).toHaveValue(''); await expect(access('save').locator('option:checked')).toHaveText('As the server says (Ask)');
    await access('publish').selectOption('off');
    await expect.poll(async () => (await api('GET', `/mcp/${server.id}`)).toolAccess).toEqual({ publish: 'off' });
    await expect(access('publish')).toHaveValue('off');
    // …and a tool can go back to following the server.
    await access('save').selectOption('read');
    await expect.poll(async () => (await api('GET', `/mcp/${server.id}`)).toolAccess).toEqual({ publish: 'off', save: 'read' });
    await access('save').selectOption('');
    await expect.poll(async () => (await api('GET', `/mcp/${server.id}`)).toolAccess).toEqual({ publish: 'off' });
    await expect(access('save')).toHaveValue('');
    await page.locator('.dialog').getByRole('button', { name: 'Done' }).click();

    // The agent calls all four: only the read reaches the server.
    const t = await api('POST', '/tasks', { goal: `Keep the port in the notes [stub: mcp ${['lookup', 'save', 'wipe', 'publish'].map((x) => `${server.id}/${x}`).join(' ')}]`, role: 'explore' });
    await rail(page, 'Tasks');
    await page.locator('.row', { hasText: 'Keep the port in the notes' }).first().click();
    const calls = page.getByTestId('mcp-call');
    await expect(calls).toHaveCount(2, { timeout: 30_000 });
    await expect(page.locator('.main-scroll .badge', { hasText: 'awaiting-approval' })).toBeVisible();
    await expect(calls.nth(0)).toContainText('"text": "from the stub model"');
    await expect(page.getByRole('button', { name: 'Approve', exact: true })).toBeDisabled();
    expect(sent()).toEqual(['lookup {"text":"from the stub model"}']);

    // Run sends that call, once, as shown; Decline sends nothing, and the task is done.
    await calls.nth(0).getByRole('button', { name: 'Run' }).click();
    await expect(calls.nth(0)).toContainText('OK save');
    await calls.nth(1).getByRole('button', { name: 'Decline' }).click();
    await expect(calls.nth(1).locator('.badge')).toHaveText('declined');
    await expect(page.getByTestId('mcp-calls').getByRole('button')).toHaveCount(0);
    await expect.poll(async () => (await api('GET', `/tasks/${t.id}`)).status).toBe('done');
    expect(sent()).toEqual(['lookup {"text":"from the stub model"}', 'save {"text":"from the stub model"}']);
  } finally {
    await api('DELETE', `/mcp/${server.id}`); // the gateway is shared by every test of the run
  }
});
