import { fileURLToPath as __f2p } from 'node:url';
import { dirname as __dn } from 'node:path';
const HERE = __dn(__f2p(import.meta.url));
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import type { Page } from '@playwright/test';

export const PASSWORD = 'e2e-password-1234';

export const env = (): { data: string; work: string } => JSON.parse(readFileSync(resolve(HERE, '.env.json'), 'utf8'));

/** Collect page errors so a test can assert the UI stayed healthy. */
export function watchErrors(page: Page) {
  const errors: string[] = [];
  page.on('pageerror', (e) => errors.push(e.message));
  return errors;
}

/** API call with the browser's session cookie and a same-origin header. */
export async function api(page: Page, method: string, path: string, body?: unknown) {
  return page.evaluate(
    async ([method, path, body]) => {
      const r = await fetch(path as string, { method: method as string, headers: { 'content-type': 'application/json' }, body: body === undefined ? undefined : JSON.stringify(body) });
      return { status: r.status, json: await r.json().catch(() => null) };
    },
    [method, path, body] as const,
  );
}
