// Global setup for the Windows end-to-end test: claims the LService that the MSI installed as a
// service (it must already be running on 127.0.0.1:7820) through the real UI.
import { fileURLToPath } from 'node:url';
import { dirname, resolve } from 'node:path';
import { execFileSync } from 'node:child_process';
import { chromium, type FullConfig } from '@playwright/test';

const HERE = dirname(fileURLToPath(import.meta.url));
export const PASSWORD = 'e2e-windows-password-1234';
export const EXE = process.env.LSERVICE_EXE ?? 'C:\\Program Files\\LService\\lservice.exe';
export const DATA = process.env.LSERVICE_DATA ?? 'C:\\ProgramData\\LService';

export default async function setup(config: FullConfig) {
  const base = config.projects[0].use.baseURL!;
  for (let i = 0; ; i++) {
    try {
      if ((await fetch(base + '/api/health')).ok) break;
    } catch {}
    if (i > 120) throw new Error('the installed service is not answering on ' + base);
    await new Promise((r) => setTimeout(r, 500));
  }
  const code = execFileSync(EXE, ['--data-dir', DATA, 'claim-code']).toString().trim();
  const browser = await chromium.launch(config.projects[0].use.launchOptions);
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
