// Windows end-to-end test against the installed service, in the runner's logged-in desktop
// session. CI starts scripts/ci/input-probe.ps1 first: a full-screen magenta window that logs
// the clicks and keys that reach it.
import { test, expect, type Page } from '@playwright/test';
import { readFileSync, rmSync } from 'node:fs';
import { PASSWORD } from './setup';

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
  await page.goto('/#/desktop');
  const screen = page.locator('.screen');
  const canvas = page.locator('.screen canvas').first();
  await expect(screen).toBeVisible();

  // The probe window fills the screen with magenta: most of the picture should be magenta.
  const magenta = () =>
    canvas.evaluate((c: HTMLCanvasElement) => {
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
  await expect.poll(magenta, { timeout: 30_000 }).toBeGreaterThan(0.6);
  await test.info().attach('remote-screen.png', { body: await screen.screenshot(), contentType: 'image/png' });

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
  await expect(page.locator('.xterm').first()).toBeVisible();
  if (menu) {
    await page.getByRole('button', { name: 'More terminal options' }).click();
    await page.getByRole('menuitem', { name: menu }).click();
  }
  const term = page.locator('.xterm:visible').last();
  await term.click();
  // works in PowerShell and cmd alike, and writes plain ASCII
  await page.keyboard.type(`cmd /c "whoami ${args} > ${out}"\n`);
  await expect.poll(() => read(out), { timeout: 20_000 }).not.toBe('');
  return read(out);
}

test('terminals run as the logged-in user, elevated, and as SYSTEM', async ({ page }) => {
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
