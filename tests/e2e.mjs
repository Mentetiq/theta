import { launchProcess } from './process.mjs';
import fs from 'node:fs';
import path from 'node:path';
import assert from 'node:assert/strict';
import { chromium } from 'playwright-core';
import { startMockServer } from './mock-llm-server.mjs';

const thetaRoot = path.resolve(import.meta.dirname, '..');

const outDir = path.join(thetaRoot, 'tests', '.data', 'e2e');
const dataDir = path.join(outDir, 'profile');
const workspace = path.join(outDir, 'workspace');
const shots = path.join(outDir, 'shots');
fs.rmSync(outDir, { recursive: true, force: true });
fs.mkdirSync(dataDir, { recursive: true });
fs.mkdirSync(path.join(workspace, 'src'), { recursive: true });
fs.mkdirSync(shots, { recursive: true });
fs.writeFileSync(path.join(workspace, 'README.md'), '# Rust Fixture\n\nThis is a test workspace for Theta Rust.\n\n- fast\n- offline\n');
fs.writeFileSync(path.join(workspace, 'src', 'hello.js'), "export const hello = (name) => `Hello, ${name}!`;\n");
// A real project-level Agent Skill discovered from the workspace.
const projectSkillDir = path.join(workspace, '.agents', 'skills', 'project-helper');
fs.mkdirSync(path.join(projectSkillDir, 'references'), { recursive: true });
fs.writeFileSync(
  path.join(projectSkillDir, 'SKILL.md'),
  '---\nname: project-helper\ndescription: Project helper skill\n---\n\nPROJECT_HELPER_MARKER: проверяй проект перед ответом.\n',
);
fs.writeFileSync(path.join(projectSkillDir, 'references', 'notes.md'), 'PROJECT_NOTES_MARKER\n');

const mock = await startMockServer(0);
const port = 9345;
const profileDir = process.env.THETA_PROFILE || 'release';
const builtExe = path.join(thetaRoot, 'target', profileDir, 'theta.exe');
const portableExe = path.join(thetaRoot, 'Theta.exe');
const exe = fs.existsSync(builtExe) ? builtExe : portableExe;
if (!fs.existsSync(exe)) {
  console.error(`Theta executable not found (${builtExe} or ${portableExe}). Run "cargo build --release" first.`);
  process.exit(1);
}
const stderrFile = path.join(outDir, 'stderr.log');
const out = fs.openSync(stderrFile, 'w');
const child = launchProcess(exe, [], {
  cwd: thetaRoot,
  env: {
    ...process.env,
    THETA_USER_DATA: dataDir,
    THETA_WORKSPACE: workspace,
    THETA_NO_AUTOIMPORT: '1',
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}`,
  },
  stdio: ['ignore', out, out],
});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let browser = null;
let page = null;
const consoleErrors = [];

async function waitFor(fn, timeout = 20000, label = 'condition') {
  const t = Date.now();
  while (Date.now() - t < timeout) {
    try { if (await fn()) return; } catch {}
    await sleep(120);
  }
  throw new Error('Timed out waiting for ' + label);
}

try {
  let version = null;
  const started = Date.now();
  while (Date.now() - started < 30000) {
    try {
      const res = await fetch(`http://127.0.0.1:${port}/json/version`);
      if (res.ok) { version = await res.json(); break; }
    } catch {}
    await sleep(300);
  }
  if (!version) throw new Error('CDP endpoint did not open');
  browser = await chromium.connectOverCDP(`http://127.0.0.1:${port}`);
  const ctx = browser.contexts()[0];
  for (let i = 0; i < 60 && !page; i++) {
    page = ctx.pages().find((p) => !p.url().startsWith('devtools://')) ?? null;
    if (!page) await sleep(250);
  }
  if (!page) throw new Error('No page');
  page.on('console', (m) => { if (m.type() === 'error') consoleErrors.push(m.text()); });
  page.on('pageerror', (e) => consoleErrors.push(e.message));
  await page.waitForSelector('.composer-input', { timeout: 30000 });
  await page.waitForTimeout(500);
  console.log('✓ UI loaded:', await page.title());

  async function shot(name) { await page.screenshot({ path: path.join(shots, name + '.png') }); }
  async function waitIdle(timeout = 60000) {
    await page.waitForFunction(() => !document.querySelector('[data-testid="stop-button"]') && Boolean(document.querySelector('[data-testid="send-button"]')), null, { timeout });
  }
  async function waitAssistantContains(text, timeout = 30000) {
    await page.waitForFunction((needle) => {
      const els = [...document.querySelectorAll('.assistant-msg .assistant-content')];
      return els.length > 0 && (els[els.length - 1].textContent ?? '').includes(needle);
    }, text, { timeout });
  }
  async function sendText(text) {
    const inp = page.locator('[data-testid="composer-input"]');
    await inp.fill(text);
    // Ensure React's controlled value is committed in WebView2 before pressing Enter.
    await inp.press('x');
    await inp.press('Backspace');
    await page.waitForTimeout(180);
    await page.keyboard.press('Enter');
  }
  async function newSession() {
    await ensureSidebar();
    await page.locator('[data-testid="new-session"]').click();
    await page.waitForTimeout(160);
  }
  async function ensureSidebar() {
    const collapsed = await page.evaluate(() => {
      const el = document.querySelector('.sidebar');
      if (!el) return true;
      const r = el.getBoundingClientRect();
      return r.width < 20 || r.right <= 2;
    });
    if (collapsed) {
      await page.locator('[data-testid="sidebar-toggle"]').click();
      await page.waitForTimeout(300);
    }
  }
  async function latestSession() {
    return page.evaluate(async () => { const l = await window.theta.sessions.list(); return l.length ? window.theta.sessions.get(l[0].id) : null; });
  }
  function readSettings() { return JSON.parse(fs.readFileSync(path.join(dataDir, 'settings.json'), 'utf8')); }

  // 1. Provider setup via API (raw invoke not exposed -> use window.theta.settings.saveProvider)
  await page.evaluate(async (url) => {
    await window.theta.settings.saveProvider({
      name: 'Mock AI', kind: 'openai', baseUrl: url, apiKey: 'sk-rust-secret-12345', transport: 'auto', source: 'manual',
      models: [{ id: 'theta-mock', name: 'Theta Mock', contextLimit: 64000 }],
    });
  }, mock.url);
  await page.reload();
  await page.waitForSelector('.composer-input', { timeout: 30000 });
  await page.waitForTimeout(500);
  assert.match(await page.locator('.model-picker-label').innerText(), /Theta Mock/);
  console.log('✓ provider saved and active after reload');

  // 2. Simple chat
  await sendText('Привет, Theta');
  await waitAssistantContains('Эхо мок-сервера: «Привет, Theta».');
  await waitIdle();
  assert.equal(await page.locator('.assistant-content').last().innerText().then((t) => t.includes('Привет, Theta')), true);
  await shot('01-chat');
  const s1 = await latestSession();
  assert.equal(s1.messages.length, 2);
  assert.ok(s1.messages[1].usage && s1.messages[1].usage.totalTokens > 0);
  console.log('✓ simple chat streaming + persistence + usage');

  // 3. TOOLS scenario: approvals, file edits, changes, command
  await newSession();
  await sendText('TOOLS_SCENARIO: выполни полный сценарий с файлами');
  await page.waitForSelector('[data-decision="once"]', { timeout: 30000 });
  const created = path.join(workspace, 'notes', 'theta-created.txt');
  assert.equal(fs.existsSync(created), true, 'write_file should create the file before command approval');
  assert.match(await page.locator('.tool-approval').innerText(), /Get-Content notes\/theta-created\.txt/);
  await shot('02-approval');
  await page.locator('[data-decision="once"]').click();
  await waitAssistantContains('Проверка командой: успешно', 30000);
  await waitIdle();
  assert.equal(await page.locator('.tool-card').count(), 5);
  assert.match(fs.readFileSync(created, 'utf8'), /Привет, Theta!/);
  const toolsSession = await latestSession();
  assert.equal(toolsSession.changes.length, 2);
  const editChange = toolsSession.changes.find((c) => c.kind === 'edit');
  const createChange = toolsSession.changes.find((c) => c.kind === 'create');
  assert.ok(editChange && createChange);
  const reverted = await page.evaluate(async ([sid, cid]) => window.theta.changes.revert(sid, cid), [toolsSession.id, editChange.id]);
  assert.ok(reverted.changes.find((c) => c.id === editChange.id).reverted);
  assert.match(fs.readFileSync(created, 'utf8'), /Привет, мир!/);
  const reverted2 = await page.evaluate(async ([sid, cid]) => window.theta.changes.revert(sid, cid), [toolsSession.id, createChange.id]);
  assert.equal(fs.existsSync(created), false);
  assert.equal(reverted2.changes.filter((c) => c.reverted).length, 2);
  await shot('03-tools-done');
  console.log('✓ tool loop (read/list/write/edit/command), approvals and change reverts');

  // 4. Real Agent Skills: SKILL.md discovery, create on disk, @mention pin, load_skill + resources
  await openSettings('skills');
  await page.waitForSelector('.skill-card[data-skill-name="project-helper"]', { timeout: 8000 });
  assert.match(await page.locator('.skill-card[data-skill-name="project-helper"]').innerText(), /references\/notes\.md/);
  assert.match(await page.locator('.skill-card[data-skill-name="project-helper"]').innerText(), /project/i);
  // Bundled rust-qua skill is installed by default into Theta's skills folder.
  await page.waitForSelector('.skill-card[data-skill-name="rust-qua"]', { timeout: 8000 });
  assert.match(await page.locator('.skill-card[data-skill-name="rust-qua"]').innerText(), /Theta|project/i);
  const rustQuaMd = path.join(dataDir, 'skills', 'rust-qua', 'SKILL.md');
  assert.ok(fs.existsSync(rustQuaMd), 'bundled rust-qua skill should be seeded on disk');
  assert.match(fs.readFileSync(rustQuaMd, 'utf8'), /name: rust-qua/);
  // Default UI language is English.
  await page.waitForSelector('[data-testid="skill-search"]', { timeout: 8000 });
  assert.match(await page.locator('.pane-scroll').innerText(), /Skills/);
  assert.match(await page.locator('.pane-scroll').innerText(), /Real Agent Skills/);
  // Search in skills filters cards by name/description.
  await page.locator('[data-testid="skill-search"]').fill('project-helper');
  await page.waitForTimeout(200);
  let visibleSkillNames = await page.locator('.skill-card[data-skill-name]').evaluateAll((els) => els.filter((e) => e.style.display !== 'none').map((e) => e.getAttribute('data-skill-name')));
  assert.deepEqual(visibleSkillNames, ['project-helper']);
  await page.locator('[data-testid="skill-search"]').fill('');
  await page.waitForTimeout(150);
  await page.locator('[data-testid="add-skill"]').click();
  await page.waitForSelector('[data-testid="skill-editor"]');
  await page.locator('[data-testid="skill-name"]').fill('release-check');
  await page.locator('[data-testid="skill-description"]').fill('Чек-лист релиза');
  await page.locator('[data-testid="skill-instructions"]').fill('RELEASE_CHECK_MARKER: проверь сборку и тесты.');
  await page.locator('[data-testid="skill-save"]').click();
  await page.waitForSelector('.skill-card[data-skill-name="release-check"]', { timeout: 5000 });
  const skillMd = path.join(dataDir, 'skills', 'release-check', 'SKILL.md');
  assert.ok(fs.existsSync(skillMd), 'SKILL.md must be written on disk');
  assert.match(fs.readFileSync(skillMd, 'utf8'), /name: release-check/);
  fs.mkdirSync(path.join(dataDir, 'skills', 'release-check', 'references'), { recursive: true });
  fs.writeFileSync(path.join(dataDir, 'skills', 'release-check', 'references', 'checklist.md'), 'RELEASE_REFERENCE_MARKER\n');
  await page.locator('[data-testid="refresh-skills"]').click();
  await page.waitForSelector('.skill-card[data-skill-name="release-check"] .skill-file-chip', { timeout: 5000 });

  // Delete (archive) the bundled rust-qua skill: it moves to the archive instead of disappearing.
  const rustQuaCard = page.locator('.skill-card[data-skill-name="rust-qua"]');
  await rustQuaCard.locator('[data-testid="delete-skill"]').click();
  await rustQuaCard.locator('.provider-confirm .btn-danger').click();
  await page.waitForSelector('[data-testid="archived-skill-card"][data-skill-name="rust-qua"]', { timeout: 10000 });
  await waitFor(() => !fs.existsSync(rustQuaMd), 5000, 'rust-qua moved out of skills dir');
  assert.ok(fs.existsSync(path.join(dataDir, 'skills-archive', 'rust-qua', 'SKILL.md')), 'rust-qua archived on disk');
  assert.ok(readSettings().hiddenSkills.includes('rust-qua'));
  // Search in the archive.
  assert.match(await page.locator('[data-testid="skill-archive"]').innerText(), /Archive/i);
  assert.match(await page.locator('[data-testid="skill-archive"]').innerText(), /Install/i);
  await page.locator('[data-testid="archive-search"]').fill('rust-qua');
  await page.waitForTimeout(150);
  const archiveVisible = await page.locator('[data-testid="archived-skill-card"]').evaluateAll((els) => els.filter((e) => e.style.display !== 'none').map((e) => e.getAttribute('data-skill-name')));
  assert.deepEqual(archiveVisible, ['rust-qua']);
  await page.locator('[data-testid="archive-search"]').fill('');
  await page.waitForTimeout(100);
  await shot('04b-skills-archive');

  // One-click install from the archive returns rust-qua to the active skills list.
  await page.locator('[data-testid="archived-skill-card"][data-skill-name="rust-qua"] [data-testid="install-archived-skill"]').click();
  await page.waitForSelector('.skill-card[data-skill-name="rust-qua"]', { timeout: 10000 });
  assert.ok(fs.existsSync(rustQuaMd), 'rust-qua installed back to skills dir');
  assert.equal(readSettings().hiddenSkills.includes('rust-qua'), false);
  await page.waitForTimeout(300);
  await shot('04-skills');
  await closeSettings();

  await newSession();
  await page.locator('[data-testid="composer-input"]').fill('@rel');
  await page.waitForSelector('[data-testid="mention-skill-release-check"]', { timeout: 5000 });
  await page.locator('[data-testid="mention-skill-release-check"]').click();
  await page.waitForSelector('.skill-chip');
  await page.locator('[data-testid="composer-input"]').fill('SKILL_PIN проверка закреплённого навыка @release-check');
  await page.keyboard.press('Enter');
  await waitAssistantContains('Закреплённый навык: да.');
  await waitIdle();
  assert.equal(await page.locator('.user-skill-tag').count(), 1);

  await newSession();
  await sendText('SKILL_LOAD проверка загрузки навыка');
  await waitAssistantContains('Навык загружен: да.');
  await waitIdle();
  assert.equal(await page.locator('.tool-card').count(), 2);
  const loaded = await latestSession();
  const loadMsgs = loaded.messages.filter((m) => m.role === 'tool' && m.name === 'load_skill');
  assert.ok(loadMsgs[0]?.result.includes('RELEASE_CHECK_MARKER'));
  assert.ok(loadMsgs[1]?.result.includes('RELEASE_REFERENCE_MARKER'));
  console.log('✓ skills: real SKILL.md discovery, create on disk, @mention pin, load_skill with bundled resource');

  // 5. Edit message
  await page.locator('.user-msg [data-testid="edit-message"]').last().click();
  await page.waitForSelector('[data-testid="edit-message-input"]');
  await page.locator('[data-testid="edit-message-input"]').fill('EDITED_PROMPT: изменённый запрос');
  await page.locator('[data-testid="edit-save"]').click();
  await waitAssistantContains('Эхо мок-сервера: «EDITED_PROMPT: изменённый запрос».');
  await waitIdle();
  assert.equal(await page.locator('.tool-card').count(), 0);
  assert.match(await page.locator('.chat-header-title').innerText(), /EDITED.PROMPT/);
  const edited = await latestSession();
  assert.equal(edited.messages.length, 2);
  console.log('✓ edit user message and regenerate');

  // 6. Queue
  await newSession();
  await sendText('SLOW_STREAM: очередь сообщений');
  await page.waitForSelector('[data-testid="stop-button"]', { timeout: 10000 });
  // Wait until the first send has fully settled and the composer cleared.
  await page.waitForFunction(() => document.querySelector('[data-testid="composer-input"]')?.value === '', null, { timeout: 5000 });
  const queuedInput = page.locator('[data-testid="composer-input"]');
  await queuedInput.click();
  await page.keyboard.type('QUEUED_MESSAGE: второе');
  await page.waitForTimeout(200);
  await page.keyboard.press('Enter');
  await page.waitForSelector('[data-testid="queue-strip"]');
  await waitFor(async () => (await page.locator('[data-testid="queue-item"]').count()) === 1, 5000, 'queue item');
  await shot('05-queue');
  await page.waitForFunction(() => {
    const els = [...document.querySelectorAll('.assistant-msg .assistant-content')];
    return els.length >= 2 && (els[els.length - 1].textContent ?? '').includes('Эхо мок-сервера: «QUEUED_MESSAGE: второе».');
  }, null, { timeout: 60000 });
  await waitIdle();
  await page.waitForSelector('[data-testid="queue-strip"]', { state: 'detached', timeout: 5000 });
  assert.equal(await page.locator('.user-msg .user-text').count(), 2);
  console.log('✓ queued message auto-sent after current run');

  // 7. MCP server
  const mcpCmd = `node "${path.join(thetaRoot, 'tests', 'mock-mcp-server.mjs')}"`;
  const probe = await page.evaluate(async (cmd) => window.theta.settings.probeMcpServer({ name: 'Тестовый MCP', transport: 'stdio', command: cmd }), mcpCmd);
  assert.equal(probe.ok, true, 'MCP probe: ' + JSON.stringify(probe));
  assert.equal(probe.tools.length, 1);
  assert.equal(probe.tools[0].name, 'echo_text');
  await page.evaluate(async (cmd) => window.theta.settings.saveMcpServer({ name: 'Тестовый MCP', transport: 'stdio', command: cmd, enabled: true }), mcpCmd);
  assert.equal(readSettings().mcpServers.length, 1);
  await page.reload();
  await page.waitForSelector('.composer-input', { timeout: 30000 });
  await page.waitForTimeout(500);
  await openSettings('servers');
  await page.waitForSelector('.mcp-card[data-mcp-name="Тестовый MCP"]');
  await shot('06-servers');
  await closeSettings();
  await newSession();
  await sendText('MCP_SCENARIO проверка сервера');
  await page.waitForSelector('[data-decision="once"]', { timeout: 30000 });
  assert.match(await page.locator('.tool-card.status-awaiting-approval').innerText(), /MCP/i);
  await page.locator('[data-decision="once"]').click();
  await waitAssistantContains('MCP-инструмент ответил: да.', 30000);
  await waitIdle();
  const mcpSess = await latestSession();
  const mcpMsg = mcpSess.messages.find((m) => m.role === 'tool' && String(m.name).startsWith('mcp__'));
  assert.ok(mcpMsg && mcpMsg.result.includes('MCP_ECHO:ping'), 'MCP tool result: ' + JSON.stringify(mcpMsg));
  console.log('✓ MCP probe, save, approval and tool call');

  // 8. Settings UI & export/import APIs
  await openSettings('interface');
  await page.locator('[data-testid="chat-width-wide"]').click();
  await page.waitForSelector('.app[data-chat-width="wide"]', { timeout: 5000 });
  await page.locator('[data-testid="font-size-small"]').click();
  await page.waitForSelector('.app[data-font-size="small"]', { timeout: 5000 });
  // Fixed dark palettes force dark rendering even when the appearance mode is light.
  await page.locator('[data-testid="color-theme-dracula"]').click();
  await page.waitForSelector('.app[data-color-theme="dracula"][data-theme="dark"]', { timeout: 5000 });
  const draculaBg = await page.evaluate(() => getComputedStyle(document.querySelector('.app')).getPropertyValue('--bg').trim());
  assert.equal(draculaBg, '#282a36');
  await page.locator('[data-testid="color-theme-theta"]').click();
  await page.waitForSelector('.app[data-color-theme="theta"][data-theme="light"]', { timeout: 5000 });
  await shot('07-interface');
  // Interface: default language is English; the language selector switches languages instantly.
  await page.waitForSelector('[data-testid="language-select"]', { timeout: 8000 });
  assert.equal(await page.locator('[data-testid="language-select"]').inputValue(), 'en');
  assert.match(await page.locator('.settings-side').innerText(), /Interface/);
  assert.match(await page.locator('.settings-side').innerText(), /Skills/);
  await page.locator('[data-testid="language-select"]').selectOption('de');
  await waitFor(async () => (await page.locator('.settings-side').innerText()).includes('Schnittstelle'), 5000, 'German UI');
  await waitFor(() => readSettings().language === 'de', 5000, 'language de saved');
  await page.locator('[data-testid="language-select"]').selectOption('ru');
  await waitFor(async () => (await page.locator('.settings-side').innerText()).includes('Интерфейс'), 5000, 'Russian UI');
  await page.locator('[data-testid="language-select"]').selectOption('en');
  await waitFor(async () => (await page.locator('.settings-side').innerText()).includes('Interface'), 5000, 'English UI');
  // Check a non-Latin language renders too.
  await page.locator('[data-testid="language-select"]').selectOption('zh');
  await waitFor(async () => /[\u4e00-\u9fff]/.test(await page.locator('.settings-side').innerText()), 5000, 'Chinese UI');
  assert.equal(await page.locator('html').getAttribute('lang'), 'zh');
  await page.locator('[data-testid="language-select"]').selectOption('en');
  await waitFor(async () => (await page.locator('.settings-side').innerText()).includes('Interface'), 5000, 'English UI restored');
  await page.locator('[data-testid="settings-tab-bridges"]').click();
  await page.waitForSelector('[data-testid="bridge-card"]');
  // Custom CLI bridge: create via UI, probe, use as a model, then verify provider sync.
  await page.locator('[data-testid="add-custom-bridge"]').click();
  await page.waitForSelector('[data-testid="custom-bridge-editor"]');
  await page.locator('[data-testid="custom-bridge-name"]').fill('Echo Bridge');
  await page.locator('[data-testid="custom-bridge-command"]').fill('$text = $input | Out-String; if ($text.Trim() -eq "ping") { "BRIDGE_ECHO: ping" } else { "BRIDGE_REPLY_OK" }');
  await page.locator('[data-testid="probe-custom-bridge-editor"]').click();
  await page.waitForSelector('[data-testid="custom-bridge-editor-probe"]', { timeout: 15000 });
  assert.match(await page.locator('[data-testid="custom-bridge-editor-probe"]').innerText(), /BRIDGE_ECHO: ping/);
  await page.locator('[data-testid="save-custom-bridge"]').click();
  await page.waitForSelector('[data-testid="custom-bridge-card"]', { timeout: 5000 });
  await shot('08-bridges');
  const customBridge = readSettings().customBridges.find((b) => b.name === 'Echo Bridge');
  assert.ok(customBridge && customBridge.enabled);
  const bridgeSettings = await page.evaluate(() => window.theta.settings.refreshSkills());
  assert.ok(bridgeSettings.providers.some((p) => p.kind === 'bridge' && p.id === `bridge-${customBridge.id}`));
  const bridgeSid = 'bridge-e2e-session';
  const bridgeSend = await page.evaluate(
    async ({ sid, ws, providerId, modelId }) =>
      window.theta.agent.send({ sessionId: sid, workspace: ws, mode: 'build', providerId, modelId, text: 'привет мосту', attachments: [] }),
    { sid: bridgeSid, ws: workspace, providerId: `bridge-${customBridge.id}`, modelId: `bridge/${customBridge.id}` },
  );
  assert.equal(bridgeSend.ok, true, `bridge send failed: ${bridgeSend.error ?? ''}`);
  await waitFor(
    async () => {
      const sess = await page.evaluate((id) => window.theta.sessions.get(id), bridgeSid);
      const last = sess?.messages?.[sess.messages.length - 1];
      return last?.role === 'assistant' && last.status === 'done' && (last.content ?? '').includes('BRIDGE_REPLY_OK');
    },
    30000,
    'custom bridge reply',
  );
  await page.evaluate((id) => window.theta.sessions.delete(id), bridgeSid);
  console.log('✓ custom CLI bridge: probe, save, provider sync and model reply through stdin/stdout');
  await page.locator('[data-testid="settings-tab-data"]').click();
  await page.waitForTimeout(300);
  await shot('09-data');
  await closeSettings();

  const exportJson = await page.evaluate(async () => window.theta.sessions.exportData());
  const bundle = JSON.parse(exportJson);
  assert.equal(bundle.app, 'Theta');
  assert.ok(bundle.sessions.length >= 5);
  assert.equal(exportJson.includes('sk-rust-secret-12345'), false);
  const before = await page.evaluate(async () => (await window.theta.sessions.list()).length);
  const imported = await page.evaluate(async (json) => window.theta.sessions.importData(json), exportJson);
  assert.equal(imported.imported, bundle.sessions.length);
  const after = await page.evaluate(async () => (await window.theta.sessions.list()).length);
  assert.equal(after, before + bundle.sessions.length);
  console.log('✓ data export/import (fresh ids, no secrets)');

  // 9. Workbench file APIs + terminal + network
  const tree = await page.evaluate(async (ws) => window.theta.files.tree(ws, ''), workspace);
  assert.ok(tree.some((e) => e.name === 'README.md'));
  const read = await page.evaluate(async (ws) => window.theta.files.read(ws, 'README.md'), workspace);
  assert.match(read.content, /Rust Fixture/);
  const written = await page.evaluate(async (ws) => window.theta.files.write(ws, 'src/written.txt', 'hello rust'), workspace);
  assert.ok(written.size > 0);
  const found = await page.evaluate(async (ws) => window.theta.files.find(ws, 'written'), workspace);
  assert.ok(found.some((f) => f.includes('written.txt')));

  const termEvents = [];
  await page.evaluate(() => {
    window.__termEvents = [];
    window.__termOff = window.theta.onEvent((ev) => { if (ev.type === 'terminal:data' || ev.type === 'terminal:exit') window.__termEvents.push(ev); });
    return window.theta.terminal.run({ executionId: 'exec1', workspace: null, command: 'Write-Output "terminal-ok"' });
  }).catch(() => null);
  // call with real workspace
  await page.evaluate(async (ws) => { await window.theta.terminal.run({ executionId: 'exec2', workspace: ws, command: 'Write-Output "terminal-ok"' }); }, workspace);
  await waitFor(async () => page.evaluate(() => (window.__termEvents || []).some((e) => e.type === 'terminal:exit' && e.executionId === 'exec2')), 20000, 'terminal exit');
  const evs = await page.evaluate(() => window.__termEvents);
  assert.ok(evs.some((e) => e.type === 'terminal:data' && e.text.includes('terminal-ok')));
  const exitEv = evs.find((e) => e.type === 'terminal:exit' && e.executionId === 'exec2');
  assert.equal(exitEv.code, 0);

  const net = await page.evaluate(async () => window.theta.net.check());
  console.log('net:', net.items.map((i) => `${i.label}:${i.ok ? i.status : 'ERR'}`).join(' | '));
  assert.equal(net.items.find((i) => i.id === 'web')?.ok, true);
  assert.ok(net.items.filter((i) => i.group === 'network' && i.ok).length >= 5);
  console.log('✓ files, terminal streaming, network check');

  // 10. OpenCode bridge (real local service)
  const bridgeInfo = await page.evaluate(() => window.theta.settings.bridgeInfo());
  console.log('bridge:', JSON.stringify(bridgeInfo));
  if (bridgeInfo.available) {
    const conn = await page.evaluate(() => window.theta.settings.connectOpenCode(false));
    assert.equal(conn.connected, true);
    assert.ok(conn.settings.providers.some((p) => p.id === 'opencode' && p.models.length > 0));
    console.log('✓ OpenCode bridge connect:', conn.message);
  }

  // 10b. Responses API fallback, error card, reasoning, stop, window toggle
  await newSession();
  await sendText('FALLBACK: проверь резервный протокол');
  await waitAssistantContains('Резервный протокол работает', 30000);
  await waitIdle();
  assert.match(await page.locator('.assistant-content').last().innerText(), /Responses API/);
  console.log('✓ automatic fallback Chat Completions → Responses API');

  await newSession();
  await sendText('ERROR_401: проверь обработку ошибки');
  await page.waitForSelector('.assistant-error-card', { timeout: 20000 });
  const errText = await page.locator('.assistant-error-card').innerText();
  assert.match(errText, /HTTP 401/);
  assert.match(errText, /Incorrect API key/);
  await waitIdle();
  console.log('✓ HTTP 401 error card');

  await newSession();
  await sendText('REASON: проверь размышления');
  await waitAssistantContains('Это ответ с блоком размышлений', 30000);
  await waitIdle();
  assert.ok((await page.locator('.reasoning-block').count()) >= 1);
  console.log('✓ reasoning block and streaming reasoning');

  await newSession();
  await sendText('SLOW_STREAM: проверь остановку');
  await page.waitForFunction(() => {
    const el = document.querySelector('.assistant-content');
    return Boolean(el && (el.textContent ?? '').includes('часть-0'));
  }, null, { timeout: 20000 });
  await page.locator('[data-testid="stop-button"]').click();
  await waitIdle(15000);
  await page.waitForSelector('.assistant-stopped-note', { timeout: 10000 });
  assert.match(await page.locator('.assistant-stopped-note').innerText(), /[Ss]topped/);
  assert.match(await page.locator('.assistant-content').last().innerText(), /часть-0/);
  console.log('✓ abort mid-stream preserves partial answer');

  const maxBefore = await page.evaluate(() => window.theta.app.isMaximized());
  await page.evaluate(() => window.theta.app.toggleMaximize());
  await page.waitForTimeout(600);
  const maxAfter = await page.evaluate(() => window.theta.app.isMaximized());
  assert.notEqual(maxBefore, maxAfter);
  await page.evaluate(() => window.theta.app.toggleMaximize());
  await page.waitForTimeout(400);
  console.log('✓ window maximize toggle');

  // Language persists across reload (switch to German through the UI).
  await openSettings('interface');
  await page.waitForSelector('[data-testid="language-select"]', { timeout: 8000 });
  await page.locator('[data-testid="language-select"]').selectOption('de');
  await waitFor(() => readSettings().language === 'de', 5000, 'German persistence');
  await closeSettings();

  // final screenshot of welcome after reload
  await page.reload();
  await page.waitForSelector('.composer-input', { timeout: 30000 });
  await page.waitForTimeout(600);
  assert.equal(await page.locator('.app').getAttribute('data-chat-width'), 'wide');
  assert.equal(await page.locator('.app').getAttribute('data-font-size'), 'small');
  assert.equal(await page.locator('html').getAttribute('lang'), 'de');
  await openSettings('interface');
  assert.match(await page.locator('.settings-side').innerText(), /Schnittstelle/);
  await closeSettings();
  await shot('10-restarted');
  assert.deepEqual(consoleErrors, [], 'console errors: ' + consoleErrors.join(' | '));
  console.log('\n✅ RUST E2E PASSED');
} catch (err) {
  console.error('\n❌ RUST E2E FAILED:', err?.stack || err);
  try { if (page) await page.screenshot({ path: path.join(shots, 'failure.png') }); } catch {}
  try {
    const log = fs.readFileSync(stderrFile, 'utf8').trim();
    if (log) console.error('--- app log tail ---\n' + log.split('\n').slice(-15).join('\n'));
  } catch {}
  process.exitCode = 1;
} finally {
  try { await browser?.close(); } catch {}
  try { child.kill(); } catch {}
  await mock.close().catch(() => undefined);
}

async function openSettings(tab) {
  const collapsed = await page.evaluate(() => {
    const el = document.querySelector('.sidebar');
    if (!el) return true;
    const r = el.getBoundingClientRect();
    return r.width < 20 || r.right <= 2;
  });
  if (collapsed) {
    await page.locator('[data-testid="sidebar-toggle"]').click();
    await page.waitForTimeout(300);
  }
  await page.locator('[data-testid="open-settings"]').click();
  await page.waitForSelector('.settings-screen', { timeout: 5000 });
  if (tab) { await page.locator(`[data-testid="settings-tab-${tab}"]`).click(); await page.waitForTimeout(250); }
}
async function closeSettings() {
  await page.locator('[data-testid="settings-close"]').click();
  await page.waitForSelector('.settings-screen', { state: 'detached', timeout: 5000 });
}
