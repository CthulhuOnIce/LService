import { test, expect } from '@playwright/test';
import { api, env, watchErrors, PASSWORD } from './env';
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

test('home shows the built-in apps', async ({ page }) => {
  const errors = watchErrors(page);
  await page.goto('/');
  for (const id of ['desktop', 'terminal', 'files', 'editor', 'tasks', 'apps', 'settings']) {
    await expect(page.locator(`a.tile[href="#/${id}"]`)).toBeVisible();
  }
  expect(errors).toEqual([]);
});

test('terminal runs a command', async ({ page }) => {
  test.skip(process.platform === 'win32', 'shell differs');
  const errors = watchErrors(page);
  const out = join(env().work, 'from-terminal.txt');
  await page.goto('/#/terminal');
  const term = page.locator('.xterm').first();
  await expect(term).toBeVisible();
  await term.click();
  // The terminal draws on a canvas, so check the command's effect instead of the pixels.
  await page.keyboard.type(`echo e2e-$((40+2)) > '${out}'\n`);
  await expect.poll(() => { try { return readFileSync(out, 'utf8'); } catch { return ''; } }).toContain('e2e-42');
  expect(errors).toEqual([]);
});

test('terminal shell menu lists shells and run-as options', async ({ page }) => {
  const errors = watchErrors(page);
  await page.goto('/#/terminal');
  await expect(page.locator('.xterm').first()).toBeVisible();
  const caps = (await api(page, 'GET', '/api/caps')).json;
  await page.getByRole('button', { name: 'Choose shell' }).click();
  await expect(page.getByRole('menuitem').first()).toBeVisible();
  await expect(page.getByRole('menuitem', { name: /default/ })).toHaveCount(1);
  if (caps.run_as_system) await expect(page.getByRole('menuitem', { name: caps.os === 'windows' ? 'As SYSTEM…' : 'As root…' })).toBeVisible();
  await page.keyboard.press('Escape');
  expect(errors).toEqual([]);
});

test('terminal splits into two panes', async ({ page }) => {
  test.skip(process.platform === 'win32', 'shell differs');
  const errors = watchErrors(page);
  const out = join(env().work, 'from-split.txt');
  await page.goto('/#/terminal');
  await expect(page.locator('.xterm').first()).toBeVisible();
  await page.getByRole('button', { name: 'More terminal options' }).click();
  await page.getByText('Split right').click();
  const panes = page.locator('.tpane:visible');
  await expect(panes).toHaveCount(2);
  // the new pane has focus: type there
  await page.waitForTimeout(500);
  await page.keyboard.type(`echo split-$((2*21)) > '${out}'\n`);
  await expect.poll(() => { try { return readFileSync(out, 'utf8'); } catch { return ''; } }).toContain('split-42');
  await page.getByRole('button', { name: 'More terminal options' }).click();
  await page.getByText('Close split view').click();
  await expect(panes).toHaveCount(1);
  expect(errors).toEqual([]);
});

test('files lists, creates and renames', async ({ page }) => {
  const { work } = env();
  const errors = watchErrors(page);
  await page.goto('/#/files?path=' + encodeURIComponent(work));
  await expect(page.locator('.item', { hasText: 'hello.txt' })).toBeVisible();
  await expect(page.locator('.item', { hasText: 'sub' })).toBeVisible();
  await page.locator('.item', { hasText: 'hello.txt' }).click();
  await page.keyboard.press('F2');
  const box = page.getByRole('dialog', { name: 'Rename' }).getByRole('textbox');
  await box.fill('renamed.txt');
  await box.press('Enter');
  await expect(page.locator('.item', { hasText: 'renamed.txt' })).toBeVisible();
  const r = await api(page, 'GET', '/api/fs/list?path=' + encodeURIComponent(work));
  expect(JSON.stringify(r.json)).toContain('renamed.txt');
  expect(errors).toEqual([]);
});

test('editor saves a file', async ({ page }) => {
  const { work } = env();
  const errors = watchErrors(page);
  const file = join(work, 'edit-me.txt');
  await page.goto('/');
  const created = await page.evaluate(async (path) => {
    const r = await fetch('/api/fs/newfile', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ path }) });
    return r.status;
  }, file);
  expect(created).toBeLessThan(300);
  await page.goto('/#/editor?path=' + encodeURIComponent(file));
  const editor = page.locator('.cm-content');
  await expect(editor).toBeVisible();
  await editor.click();
  await page.keyboard.type('saved by playwright');
  await page.keyboard.press('Control+S');
  await expect.poll(() => readFileSync(file, 'utf8')).toContain('saved by playwright');
  expect(errors).toEqual([]);
});

test('editor keeps unsaved changes across a reload', async ({ page }) => {
  const { work } = env();
  const file = join(work, 'draft-me.txt');
  await page.goto('/');
  expect((await api(page, 'POST', '/api/fs/newfile', { path: file })).status).toBeLessThan(300);
  await page.goto('/#/editor?path=' + encodeURIComponent(file));
  const editor = page.locator('.cm-content');
  await editor.click();
  await page.keyboard.type('not saved yet');
  await page.waitForTimeout(1200); // drafts are written after a short pause
  page.on('dialog', (d) => d.accept()); // "leave with unsaved changes?"
  await page.reload();
  await expect(page.getByText('Restored your unsaved changes')).toBeVisible();
  await expect(page.locator('.cm-content')).toContainText('not saved yet');
  expect(readFileSync(file, 'utf8')).toBe('');
  await page.locator('.cm-content').click();
  await page.keyboard.press('Control+S');
  await expect.poll(() => readFileSync(file, 'utf8')).toContain('not saved yet');
  // saved: the draft is gone, so reopening shows no restore notice
  await page.reload();
  await expect(page.locator('.cm-content')).toContainText('not saved yet');
  await expect(page.getByText('Restored your unsaved changes')).toHaveCount(0);
});

test('tasks shows processes and performance', async ({ page }) => {
  const errors = watchErrors(page);
  await page.goto('/#/tasks/processes');
  await expect(page.locator('tbody tr').first()).toBeVisible();
  await page.goto('/#/tasks/performance');
  await expect(page.locator('svg').first()).toBeVisible();
  expect(errors).toEqual([]);
});

test('action app runs and shows output', async ({ page }) => {
  test.skip(process.platform === 'win32', 'uses sh');
  await page.goto('/');
  const yaml = 'name: E2E echo\nsteps:\n  - type: command\n    shell: sh\n    script: echo "action says $LS_INPUT_WHO"\noutput: panel\ninputs:\n  - id: who\n    label: Who\n    type: text\n';
  const r = await api(page, 'POST', '/api/apps', { yaml });
  expect(r.status, JSON.stringify(r.json)).toBeLessThan(300);
  await page.goto('/');
  await page.locator('button.tile', { hasText: 'E2E echo' }).click();
  await page.getByLabel('Who').fill('playwright');
  await page.getByRole('button', { name: /^Run/ }).click();
  await expect(page.getByText('action says playwright')).toBeVisible();
});

test('home-screen shortcuts open apps and run pinned apps', async ({ page }) => {
  test.skip(process.platform === 'win32', 'uses sh');
  await page.goto('/');
  const yaml = 'name: E2E pinned\npinned: true\nsteps:\n  - type: command\n    shell: sh\n    script: echo "pinned ran"\noutput: panel\n';
  const r = await api(page, 'POST', '/api/apps', { yaml });
  expect(r.status, JSON.stringify(r.json)).toBeLessThan(300);
  const manifest = await (await page.request.get('/manifest.webmanifest')).json();
  const files = manifest.shortcuts.find((s: any) => s.name === 'Files');
  await page.goto(files.url);
  await expect(page).toHaveURL(/#\/files/);
  const pinned = manifest.shortcuts.find((s: any) => s.name === 'E2E pinned');
  expect(pinned, JSON.stringify(manifest.shortcuts)).toBeTruthy();
  await page.goto(pinned.url);
  await expect(page.getByText('pinned ran')).toBeVisible();
});

test('remote desktop streams the synthetic screen and switches displays', async ({ page }) => {
  const errors = watchErrors(page);
  await page.goto('/#/desktop');
  const screen = page.locator('.screen');
  await expect(screen).toBeVisible();
  // the viewer reports which display it shows; switching to "All" with the keyboard shortcut
  const disp = page.locator('button.disp');
  await expect(disp).toBeVisible();
  await screen.click({ position: { x: 300, y: 200 } });
  await page.keyboard.press('Control+Alt+0');
  await expect(disp).toContainText(/All/i);
  await page.keyboard.press('Control+Alt+1');
  await expect(disp).not.toContainText(/All/i);
  expect(errors).toEqual([]);
});

test('remote desktop moves its media to WebRTC when set to', async ({ page }) => {
  const errors = watchErrors(page);
  await page.goto('/');
  const before = (await api(page, 'GET', '/api/settings')).json;
  const set = (transport: string) => api(page, 'PUT', '/api/settings', { ...before, desktop: { ...before.desktop, transport } });
  expect((await set('webrtc')).status).toBeLessThan(300);
  try {
    await page.goto('/#/desktop');
    const screen = page.locator('.screen');
    await expect(screen).toHaveAttribute('data-transport', 'webrtc', { timeout: 15_000 });
    // the synthetic screen is animated: frames keep arriving over the data channel
    const snap = () => page.locator('.screen canvas').first().evaluate((c: HTMLCanvasElement) => c.toDataURL('image/png').length + ':' + c.toDataURL('image/jpeg', 0.5).slice(-64));
    const a = await snap();
    await expect.poll(snap, { timeout: 10_000 }).not.toBe(a);
    await expect(screen).toHaveAttribute('data-transport', 'webrtc');
  } finally {
    await set(before.desktop.transport);
  }
  expect(errors).toEqual([]);
});

test('services show their dependencies', async ({ page }) => {
  const errors = watchErrors(page);
  await page.goto('/#/tasks/services');
  const first = page.locator('table.svcs button.linkish').first();
  const any = await first.waitFor({ timeout: 8000 }).then(() => true, () => false);
  test.skip(!any, 'no service manager on this machine');
  await first.click();
  // a container without a running systemd lists unit files but can't answer for dependencies
  await expect(page.getByText(/^Depends on$|Dependencies unavailable/)).toBeVisible();
  await expect(page.getByText('Loading…')).toHaveCount(0);
  expect(errors).toEqual([]);
});

test('settings saves the PC name', async ({ page }) => {
  await page.goto('/#/settings/general');
  const before = await api(page, 'GET', '/api/settings');
  expect(before.status).toBe(200);
  const r = await api(page, 'PUT', '/api/settings', { ...before.json, pc_name: 'E2E PC' });
  expect(r.status).toBeLessThan(300);
  await page.reload();
  await expect(page).toHaveTitle(/E2E PC/);
});

test('settings backup restores settings and apps', async ({ page }) => {
  await page.goto('/');
  const before = (await api(page, 'GET', '/api/settings')).json;
  const app = await api(page, 'POST', '/api/apps', { yaml: 'name: Backed up\nsteps:\n  - type: wait\n    ms: 1\n' });
  expect(app.status).toBeLessThan(300);
  const backup = (await api(page, 'GET', '/api/settings/backup')).json;
  expect(backup.lservice_backup).toBe(1);
  expect(Object.keys(backup.apps)).toContain(app.json.id);
  expect(JSON.stringify(backup)).not.toContain('e2e-password');
  // change things, then restore
  await api(page, 'PUT', '/api/settings', { ...before, pc_name: 'Changed name' });
  await api(page, 'DELETE', `/api/apps/${app.json.id}`);
  expect((await api(page, 'POST', '/api/auth/stepup', { password: PASSWORD })).status).toBe(200);
  const r = await api(page, 'POST', '/api/settings/restore', backup);
  expect(r.status, JSON.stringify(r.json)).toBe(200);
  expect((await api(page, 'GET', '/api/settings')).json.pc_name).toBe(before.pc_name);
  expect((await api(page, 'GET', `/api/apps/${app.json.id}`)).status).toBe(200);
});

test('command palette jumps to apps, paths and recent items', async ({ page }) => {
  const errors = watchErrors(page);
  const { work } = env();
  await page.goto('/');
  await expect(page.locator('a.tile[href="#/files"]')).toBeVisible();
  await page.keyboard.press('Control+k');
  const box = page.getByRole('dialog', { name: 'Command palette' });
  await expect(box).toBeVisible();
  await page.keyboard.type('tsks');
  await expect(box.getByRole('option').first()).toContainText('Tasks');
  await page.keyboard.press('Enter');
  await expect(page).toHaveURL(/#\/tasks/);
  // a path opens in Files, and then shows up under Recent
  await page.keyboard.press('Control+k');
  await page.keyboard.type(work);
  await page.keyboard.press('Enter');
  await expect(page).toHaveURL(/#\/files\?path=/);
  await expect(page.locator('.crumbs').getByRole('button', { name: 'work' })).toBeVisible();
  await page.goto('/');
  // Home lists it under Recent too
  await expect(page.locator('.rc', { hasText: 'work' }).first()).toBeVisible();
  await page.getByRole('button', { name: 'Go to' }).click();
  await expect(box.locator('.group').first()).toHaveText('Recent');
  await page.keyboard.press('Escape');
  await expect(box).toHaveCount(0);
  expect(errors).toEqual([]);
});


test('two apps side by side: Files opens files in the Editor beside it', async ({ page }) => {
  const errors = watchErrors(page);
  const { work } = env();
  await page.goto('/');
  expect((await api(page, 'POST', '/api/fs/newfile', { path: join(work, 'beside.txt') })).status).toBeLessThan(300);
  await page.goto('/#/files?path=' + encodeURIComponent(work));
  await expect(page.locator('.item', { hasText: 'beside.txt' })).toBeVisible();
  await page.getByRole('button', { name: 'Side by side', exact: true }).click();
  await page.getByText('Editor beside').click();
  const side = page.locator('section.side');
  await expect(side).toBeVisible();
  // opening a text file in Files lands in the Editor beside it; Files stays put
  await page.locator('main .item', { hasText: 'beside.txt' }).dblclick();
  await expect(side.locator('.cm-content')).toBeVisible();
  await expect(page).toHaveURL(/#\/files\?path=/);
  // swap, then close the side pane from its own bar
  await page.getByRole('button', { name: 'Side by side', exact: true }).click();
  await page.getByText('Swap sides').click();
  await expect(page).toHaveURL(/#\/editor/);
  await expect(side.locator('.item', { hasText: 'beside.txt' })).toBeVisible();
  await side.getByRole('button', { name: 'Close side by side' }).click();
  await expect(side).toHaveCount(0);
  expect(errors).toEqual([]);
});

test('switching apps resumes where each was left', async ({ page }) => {
  const errors = watchErrors(page);
  const { work } = env();
  await page.goto('/#/files?path=' + encodeURIComponent(work + '/sub'));
  await expect(page.locator('.crumbs').getByRole('button', { name: 'sub' })).toBeVisible();
  await page.goto('/#/tasks/services');
  await expect(page).toHaveURL(/#\/tasks\/services/);
  // a bare link to Files goes back to the folder it showed
  await page.locator('a.ri[href="#/files"]').click();
  await expect(page).toHaveURL(/#\/files\?path=.*sub/);
  await page.getByRole('button', { name: 'Switch apps' }).click();
  const sw = page.getByRole('dialog', { name: 'Switch apps' });
  await expect(sw.getByText('Tasks', { exact: true })).toBeVisible();
  await sw.getByText('Tasks', { exact: true }).click();
  await expect(page).toHaveURL(/#\/tasks\/services/);
  expect(errors).toEqual([]);
});

test('remote desktop remembers the display and can rebind its shortcuts', async ({ page }) => {
  const errors = watchErrors(page);
  await page.goto('/#/desktop');
  const screen = page.locator('.screen');
  const disp = page.locator('button.disp');
  await expect(disp).toBeVisible();
  // keys pressed before the display list arrives are ignored, so retry until it switches
  const press = async (keys: string, want: RegExp, not = false) =>
    expect(async () => {
      await screen.click({ position: { x: 300, y: 200 } });
      await page.keyboard.press(keys);
      if (not) await expect(disp).not.toContainText(want, { timeout: 1500 });
      else await expect(disp).toContainText(want, { timeout: 1500 });
    }).toPass({ timeout: 15_000 });
  await press('Control+Alt+0', /All/i);
  // a fresh visit without a display in the address opens the one last viewed
  await page.goto('/');
  await page.goto('/#/desktop');
  await page.reload();
  await expect(disp).toContainText(/All/i);
  // monitor shortcuts on Ctrl+Shift instead
  await page.getByRole('button', { name: 'More', exact: true }).click();
  await page.getByText(/^Monitor shortcuts/).click();
  await page.getByText(/^Ctrl\+Shift \+ 1/).click();
  await press('Control+Shift+1', /All/i, true);
  await page.keyboard.press('Control+Alt+0');
  await expect(disp).not.toContainText(/All/i);
  await page.evaluate(() => localStorage.removeItem('ls.desktop'));
  expect(errors).toEqual([]);
});

test('a folder pinned in Files shows on the home screen', async ({ page }) => {
  const errors = watchErrors(page);
  const { work } = env();
  await page.goto('/#/files?path=' + encodeURIComponent(work));
  const sub = page.locator('main .item', { hasText: 'sub' }).first();
  await expect(sub).toBeVisible();
  await sub.click({ button: 'right' });
  await page.getByText('Pin to Home').click();
  await page.goto('/');
  const card = page.locator('.rc', { hasText: 'sub' }).first();
  await expect(page.getByRole('heading', { name: 'Pinned' })).toBeVisible();
  await card.click({ button: 'right' });
  await page.getByText('Unpin from Home').click();
  await expect(page.getByRole('heading', { name: 'Pinned' })).toHaveCount(0);
  expect(errors).toEqual([]);
});

test('editor opens a large file read-only, a page at a time', async ({ page }) => {
  const errors = watchErrors(page);
  const { work } = env();
  const file = join(work, 'big.log');
  let body = '';
  for (let i = 0; body.length < 6.2 * 1024 * 1024; i++) body += `line ${String(i).padStart(7, '0')} ${'x'.repeat(60)}\n`;
  writeFileSync(file, body);
  await page.goto('/#/editor?path=' + encodeURIComponent(file));
  const bar = page.getByRole('toolbar', { name: 'Large file pages' });
  await expect(bar).toContainText('read-only');
  await expect(page.locator('.cm-content')).toContainText('line 0000000');
  await bar.getByRole('button', { name: 'Next' }).click();
  await expect(page.locator('.cm-content')).not.toContainText('line 0000000');
  await bar.getByRole('button', { name: 'End' }).click();
  await expect(bar.getByRole('button', { name: 'Next' })).toBeDisabled();
  await expect(page.getByRole('button', { name: 'Save' })).toBeDisabled();
  expect(errors).toEqual([]);
});

test('editor folder tree opens files and expands folders', async ({ page }) => {
  const errors = watchErrors(page);
  const { work } = env();
  writeFileSync(join(work, 'sub', 'inner.txt'), 'inside\n');
  writeFileSync(join(work, 'tree-a.txt'), 'a\n');
  await page.goto('/#/editor?path=' + encodeURIComponent(join(work, 'tree-a.txt')));
  await expect(page.locator('.cm-content')).toContainText('a');
  await page.getByRole('button', { name: 'Folder', exact: true }).click();
  const tree = page.getByRole('tree');
  await tree.getByRole('treeitem', { name: 'sub' }).click();
  await tree.getByRole('treeitem', { name: 'inner.txt' }).click();
  await expect(page.getByRole('tab', { name: /inner\.txt/ })).toBeVisible();
  await expect(page.locator('.cm-content')).toContainText('inside');
  await expect(tree.getByRole('treeitem', { name: 'inner.txt' })).toHaveAttribute('aria-selected', 'true');
  expect(errors).toEqual([]);
});
