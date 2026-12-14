import { fileURLToPath as __f2p } from 'node:url';
import { dirname as __dn } from 'node:path';
const HERE = __dn(__f2p(import.meta.url));
import { readFileSync, rmSync } from 'node:fs';
import { resolve } from 'node:path';

export default async function globalTeardown() {
  try {
    const pid = Number(readFileSync(resolve(HERE, '.pid'), 'utf8'));
    if (pid) process.kill(pid);
  } catch {}
  try {
    const { data } = JSON.parse(readFileSync(resolve(HERE, '.env.json'), 'utf8'));
    rmSync(data, { recursive: true, force: true });
  } catch {}
}
