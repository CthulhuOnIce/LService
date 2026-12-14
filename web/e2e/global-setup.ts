import { fileURLToPath as __f2p } from 'node:url';
import { dirname as __dn } from 'node:path';
const HERE = __dn(__f2p(import.meta.url));
import { chromium, type FullConfig } from '@playwright/test';
import { spawn, execFileSync } from 'node:child_process';
import { mkdtempSync, writeFileSync, mkdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

export const PASSWORD = 'e2e-password-1234';

async function waitHealthy(url: string) {
  for (let i = 0; i < 120; i++) {
    try {
      const r = await fetch(url + '/api/health');
      if (r.ok) return;
    } catch {}
    await new Promise((r) => setTimeout(r, 500));
  }
  throw new Error('agent did not start');
}

export default async function globalSetup(config: FullConfig) {
  const bin = process.env.LSERVICE_BIN ?? resolve(HERE, '../../target/debug/lservice');
  const data = mkdtempSync(join(tmpdir(), 'lservice-e2e-'));
  const work = join(data, 'work');
  mkdirSync(join(work, 'sub'), { recursive: true });
  writeFileSync(join(work, 'hello.txt'), 'hello from e2e\n');
  writeFileSync(join(data, 'e2e.json'), JSON.stringify({ data, work }));
  writeFileSync(resolve(HERE, '.env.json'), JSON.stringify({ data, work }));

  const child = spawn(bin, ['--data-dir', data, 'run', '--port', '7899', '--bind', '127.0.0.1'], {
    env: { ...process.env, LSERVICE_FAKE_DESKTOP: '1', RUST_LOG: 'info' },
    stdio: ['ignore', 'inherit', 'inherit'],
    detached: false,
  });
  writeFileSync(resolve(HERE, '.pid'), String(child.pid));
  const base = config.projects[0].use.baseURL!;
  await waitHealthy(base);

  // Claim the instance through the real UI, then keep the session for the tests.
  const code = execFileSync(bin, ['--data-dir', data, 'claim-code']).toString().trim();
  const browser = await chromium.launch(process.env.PW_CHROMIUM ? { executablePath: process.env.PW_CHROMIUM } : {});
  const page = await browser.newPage();
  await page.goto(base);
  await page.getByPlaceholder('XXXX-XXXX-XXXX').fill(code);
  const pw = page.locator('input[type=password]');
  await pw.nth(0).fill(PASSWORD);
  await pw.nth(1).fill(PASSWORD);
  await page.getByRole('button', { name: 'Claim this PC' }).click();
  await page.locator('a.tile[href="#/terminal"]').waitFor();
  await page.context().storageState({ path: resolve(HERE, '.state.json') });
  await browser.close();
}
