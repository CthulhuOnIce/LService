// Windows end-to-end test against the installed service, in the runner's logged-in desktop
// session. CI starts scripts/ci/input-probe.ps1 first: a full-screen magenta window that logs
// the clicks and keys that reach it.
import { test, expect, type Page } from '@playwright/test';
import { readFileSync, rmSync } from 'node:fs';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { dirname, resolve } from 'node:path';
import { PASSWORD } from './setup';

const SCRIPTS = resolve(dirname(fileURLToPath(import.meta.url)), '../../scripts/ci');
/** State of a top-level window on the PC's desktop, by window class. */
const win = (cls: string) => JSON.parse(execFileSync('powershell', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', resolve(SCRIPTS, 'window-state.ps1'), '-Class', cls]).toString().trim());
const ps = (cmd: string) => execFileSync('powershell', ['-NoProfile', '-Command', cmd]).toString();

/** Share of sample points in the remote picture that are the probe window's magenta. */
const magenta = (page: Page) =>
  page.locator('.screen canvas').first().evaluate((c: HTMLCanvasElement) => {
    const ctx = c.getContext('2d')!;
    let hit = 0, n = 0;
    for (let y = 0.15; y < 0.95; y += 0.1)
      for (let x = 0.15; x < 0.95; x += 0.1) {
        const [r, g, b] = ctx.getImageData(Math.floor(c.width * x), Math.floor(c.height * y), 1, 1).data;
        n++;
        if (r > 200 && g < 70 && b > 200) hit++;
      }
    return c.width > 0 ? hit / n : 0;
  });

async function openDesktop(page: Page) {
  await page.goto('/#/desktop');
  await expect(page.locator('.screen')).toBeVisible();
  await expect.poll(() => magenta(page), { timeout: 30_000 }).toBeGreaterThan(0.6);
}

async function menu(page: Page, button: string, item: string | RegExp) {
  await page.getByRole('button', { name: button, exact: true }).click();
  await page.getByRole('menuitem', { name: item }).click();
}

const PROBE_LOG = process.env.PROBE_LOG ?? 'C:\\Users\\Public\\lservice-probe.log';
const OUT = 'C:\\Users\\Public';
const me = (process.env.USERNAME ?? '').toLowerCase();

const read = (p: string) => {
  try {
    return readFileSync(p, 'utf8').replace(/\0/g, '').trim().toLowerCase();
  } catch {
    return '';
  }
};

async function api(page: Page, method: string, path: string, body?: unknown) {
  return page.evaluate(
    async ([method, path, body]) => {
      const r = await fetch(path as string, { method: method as string, headers: { 'content-type': 'application/json' }, body: body === undefined ? undefined : JSON.stringify(body) });
      return { status: r.status, json: await r.json().catch(() => null) };
    },
    [method, path, body] as const,
  );
}

test('the logged-in session is found and its displays listed', async ({ page }) => {
  await page.goto('/');
  const s = (await api(page, 'GET', '/api/desktop/sessions')).json;
  const d = (await api(page, 'GET', '/api/desktop/displays')).json;
  await test.info().attach('sessions.json', { body: JSON.stringify(s, null, 2), contentType: 'application/json' });
  await test.info().attach('displays.json', { body: JSON.stringify(d, null, 2), contentType: 'application/json' });
  const def = s.sessions.find((x: any) => x.default);
  expect(def, JSON.stringify(s)).toBeTruthy();
  expect(def.attachable).toBe(true);
  expect((def.user ?? '').toLowerCase()).toContain(me);
  expect(d.displays.length).toBeGreaterThan(0);
  expect(d.displays[0].width).toBeGreaterThan(0);
});

test('remote desktop shows the real screen and input reaches the session', async ({ page }) => {
  const errors: string[] = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await openDesktop(page);
  const screen = page.locator('.screen');
  const canvas = page.locator('.screen canvas').first();
  // the "being viewed" indicator is up on the PC, and kept out of the picture
  await expect.poll(() => win('LServiceIndicator')).toMatchObject({ found: true, visible: true, affinity: 17 });
  await menu(page, 'More', 'Show statistics');
  await expect(page.locator('.stats')).toContainText(/fps/);
  await expect(page.locator('.stats')).not.toContainText('undefined');
  await page.waitForTimeout(2000);
  await test.info().attach('stats.txt', { body: (await page.locator('.stats').innerText()) + '\n', contentType: 'text/plain' });
  await test.info().attach('remote-screen.png', { body: await screen.screenshot(), contentType: 'image/png' });
  await menu(page, 'More', 'Hide statistics');

  // A click at a known spot lands at the same place on the PC's screen.
  const shown = read(PROBE_LOG).split('\n').find((l) => l.startsWith('shown'));
  expect(shown, read(PROBE_LOG)).toBeTruthy();
  const [, W, H] = shown!.split(' ').map(Number);
  const box = (await canvas.boundingBox())!;
  await canvas.click({ position: { x: box.width * 0.5, y: box.height * 0.6 } });
  await expect.poll(() => read(PROBE_LOG).split('\n').filter((l) => l.startsWith('click left')).length).toBeGreaterThan(0);
  const [, , x, y] = read(PROBE_LOG).split('\n').filter((l) => l.startsWith('click left')).pop()!.split(' ');
  expect(Math.abs(Number(x) - W * 0.5)).toBeLessThan(W * 0.03);
  expect(Math.abs(Number(y) - H * 0.6)).toBeLessThan(H * 0.03);

  // Typing reaches the focused text box, with Shift applied.
  await page.keyboard.type('LService42');
  await expect.poll(() => readFileSync(PROBE_LOG, 'utf8')).toContain('text LService42');
  expect(errors).toEqual([]);
});

async function terminalWhoami(page: Page, menu: string | null, args: string, out: string) {
  rmSync(out, { force: true });
  await page.goto('/#/terminal');
  await expect(page.locator('.xterm:visible').first()).toBeVisible();
  if (menu) {
    await page.getByRole('button', { name: 'Choose shell' }).click();
    await page.getByRole('menuitem', { name: menu }).click();
  }
  const term = page.locator('.xterm:visible').last();
  await term.click();
  // keys typed while PowerShell is still starting can be dropped: clear the line and retry
  await expect(async () => {
    await page.keyboard.press('Control+C');
    // works in PowerShell and cmd alike, and writes plain ASCII
    await page.keyboard.type(`cmd /c "whoami ${args} > ${out}"\n`);
    await expect.poll(() => read(out), { timeout: 5_000 }).not.toBe('');
  }).toPass({ timeout: 45_000 });
  return read(out);
}

test('terminals run as the logged-in user, elevated, and as SYSTEM', async ({ page }) => {
  test.setTimeout(180_000);
  await page.goto('/');
  const user = await terminalWhoami(page, null, '', `${OUT}\\ls-who-user.txt`);
  expect(user).toContain(me);
  expect(user).not.toContain('system');

  expect((await api(page, 'POST', '/api/auth/stepup', { password: PASSWORD, totp: '' })).status).toBe(200);
  const elevated = await terminalWhoami(page, 'As administrator…', '/user /groups', `${OUT}\\ls-who-elev.txt`);
  expect(elevated).toContain(me);
  expect(elevated).toContain('high mandatory level');

  const system = await terminalWhoami(page, 'As SYSTEM…', '', `${OUT}\\ls-who-system.txt`);
  expect(system).toContain('nt authority\\system');
});

test('action apps run in the user session, and files open in the user profile', async ({ page }) => {
  await page.goto('/');
  const yaml = 'name: Win whoami\nsteps:\n  - type: command\n    shell: powershell\n    script: \'"app ran as $(whoami)"\'\noutput: panel\n';
  const r = await api(page, 'POST', '/api/apps', { yaml });
  expect(r.status, JSON.stringify(r.json)).toBeLessThan(300);
  await page.goto('/');
  await page.locator('button.tile', { hasText: 'Win whoami' }).click();
  // no inputs, so it runs straight away
  await expect(page.getByText(new RegExp(`app ran as .*\\\\${me}`, 'i'))).toBeVisible();

  const drop = (await api(page, 'GET', '/api/desktop/drop-dir')).json;
  expect(String(drop.path).toLowerCase()).toContain((process.env.USERPROFILE ?? '').toLowerCase());
});

test('privacy mode blanks the PC screen but not the remote view', async ({ page }) => {
  const errors: string[] = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await openDesktop(page);
  const shown = read(PROBE_LOG).split('\n').find((l) => l.startsWith('shown'))!.split(' ').map(Number);
  await menu(page, 'More', 'Blank the PC screen');
  await page.getByRole('button', { name: 'Turn on' }).click();
  await expect(page.locator('.badge', { hasText: 'Private' })).toBeVisible();
  // a full-screen, top-most black window covers the PC's screen and is excluded from capture
  await expect.poll(() => win('LServicePrivacy')).toMatchObject({ found: true, visible: true, x: 0, y: 0, w: shown[1], h: shown[2], affinity: 17 });
  await expect.poll(() => magenta(page)).toBeGreaterThan(0.6);
  await test.info().attach('remote-while-private.png', { body: await page.locator('.screen').screenshot(), contentType: 'image/png' });
  await menu(page, 'More', /Blank the PC screen/);
  await expect.poll(() => win('LServicePrivacy').found).toBe(false);
  expect(errors).toEqual([]);
});

test('clipboard changes on the PC reach the browser', async ({ page }) => {
  const frames: string[] = [];
  page.on('websocket', (ws) => ws.on('framereceived', (f) => typeof f.payload === 'string' && frames.push(f.payload)));
  await openDesktop(page);
  const value = `from-the-pc-${Date.now()}`;
  ps(`Set-Clipboard -Value '${value}'`);
  // the browser here shares the PC's clipboard, so check the viewer was sent the change
  await expect.poll(() => frames.some((f) => f.includes('"clip"') && f.includes(value))).toBe(true);
});

// Last: it switches the PC to the secure desktop and back.
test('Ctrl+Alt+Del shows the secure desktop, and Escape returns', async ({ page }) => {
  await openDesktop(page);
  await menu(page, 'Special keys', 'Ctrl+Alt+Delete');
  await expect.poll(() => magenta(page), { timeout: 20_000 }).toBeLessThan(0.1);
  await test.info().attach('secure-desktop.png', { body: await page.locator('.screen').screenshot(), contentType: 'image/png' });
  // the menu hands focus back to the viewer
  await page.keyboard.press('Escape');
  await expect.poll(() => magenta(page), { timeout: 20_000 }).toBeGreaterThan(0.6);
});
