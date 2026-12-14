// Chunked, resumable uploads with a global progress list.
import { get, req, qs } from './api';

export interface Upload {
  id: number;
  name: string;
  dest: string;
  size: number;
  sent: number;
  status: 'queued' | 'uploading' | 'done' | 'error' | 'cancelled';
  error?: string;
  finalPath?: string;
  abort?: AbortController;
}

export const uploads = $state<Upload[]>([]);
let n = 0;
const CHUNK = 8 * 1024 * 1024;

export function joinPath(dir: string, name: string): string {
  const sep = dir.includes('\\') && !dir.includes('/') ? '\\' : '/';
  return dir.endsWith(sep) || dir.endsWith('/') || dir.endsWith('\\') ? dir + name : dir + sep + name;
}

/** Upload one file to `dest` (full path). Resolves with the final path (may be renamed to avoid clashes). */
export async function uploadFile(file: File, dest: string, opts: { overwrite?: boolean; elevated?: boolean } = {}): Promise<string> {
  const u: Upload = { id: ++n, name: file.name, dest, size: file.size, sent: 0, status: 'uploading', abort: new AbortController() };
  uploads.push(u);
  const item = uploads[uploads.length - 1];
  try {
    let offset = 0;
    try {
      const st = await get(`/api/fs/upload${qs({ path: dest, elevated: opts.elevated ? 1 : undefined })}`);
      if (st.received > 0 && st.received < file.size) offset = st.received;
    } catch {
      /* fresh */
    }
    while (true) {
      const chunk = file.slice(offset, Math.min(file.size, offset + CHUNK));
      const r = await req(`/api/fs/upload${qs({ path: dest, offset, total: file.size, overwrite: opts.overwrite ? 'true' : undefined, elevated: opts.elevated ? 'true' : undefined })}`, {
        method: 'PUT',
        raw: chunk,
        headers: { 'content-type': 'application/octet-stream' },
        signal: item.abort!.signal,
      });
      offset = r.received;
      item.sent = offset;
      if (r.done) {
        item.status = 'done';
        item.finalPath = r.path;
        setTimeout(() => {
          const i = uploads.findIndex((x) => x.id === item.id);
          if (i >= 0 && uploads[i].status === 'done') uploads.splice(i, 1);
        }, 4000);
        return r.path;
      }
    }
  } catch (e) {
    item.status = item.abort?.signal.aborted ? 'cancelled' : 'error';
    item.error = e instanceof Error ? e.message : String(e);
    throw e;
  }
}

export function cancelUpload(id: number) {
  uploads.find((u) => u.id === id)?.abort?.abort();
}

export function clearFinished() {
  for (let i = uploads.length - 1; i >= 0; i--) if (uploads[i].status !== 'uploading') uploads.splice(i, 1);
}

/** Expand a drop into files (with relative paths for folders, where the browser allows it). */
export async function filesFromDrop(dt: DataTransfer): Promise<{ file: File; rel: string }[]> {
  const out: { file: File; rel: string }[] = [];
  const entries = [...dt.items].map((i) => (i as any).webkitGetAsEntry?.()).filter(Boolean);
  if (!entries.length) return [...dt.files].map((f) => ({ file: f, rel: f.name }));
  async function walk(e: any, prefix: string): Promise<void> {
    if (e.isFile) {
      const f: File = await new Promise((res, rej) => e.file(res, rej));
      out.push({ file: f, rel: prefix + f.name });
    } else if (e.isDirectory) {
      const r = e.createReader();
      let batch: any[];
      do {
        batch = await new Promise((res, rej) => r.readEntries(res, rej));
        for (const c of batch) await walk(c, prefix + e.name + '/');
      } while (batch.length);
    }
  }
  for (const e of entries) await walk(e, '');
  return out;
}
