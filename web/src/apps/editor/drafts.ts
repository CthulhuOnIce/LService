// Unsaved editor changes, kept in IndexedDB so a closed tab, a crash or a dropped connection
// doesn't lose them. Keyed by path; the etag records which version of the file they were
// made against.

export interface Draft {
  text: string;
  etag: string;
  at: number;
}

const DB = 'lservice-editor';
const STORE = 'drafts';
let dbp: Promise<IDBDatabase> | null = null;

function db(): Promise<IDBDatabase> {
  if (!dbp) {
    dbp = new Promise((res, rej) => {
      const r = indexedDB.open(DB, 1);
      r.onupgradeneeded = () => r.result.createObjectStore(STORE);
      r.onsuccess = () => res(r.result);
      r.onerror = () => rej(r.error);
    });
    dbp.catch(() => (dbp = null));
  }
  return dbp;
}

async function tx<T>(mode: IDBTransactionMode, f: (s: IDBObjectStore) => IDBRequest<T>): Promise<T> {
  const d = await db();
  return new Promise((res, rej) => {
    const r = f(d.transaction(STORE, mode).objectStore(STORE));
    r.onsuccess = () => res(r.result);
    r.onerror = () => rej(r.error);
  });
}

const key = (path: string, elevated: boolean) => (elevated ? 'admin:' : '') + path;

export async function getDraft(path: string, elevated: boolean): Promise<Draft | undefined> {
  try {
    return await tx('readonly', (s) => s.get(key(path, elevated)));
  } catch {
    return undefined;
  }
}

export async function putDraft(path: string, elevated: boolean, d: Draft) {
  try {
    await tx('readwrite', (s) => s.put(d, key(path, elevated)));
  } catch {
    /* storage unavailable or full: drafts are best effort */
  }
}

export async function deleteDraft(path: string, elevated: boolean) {
  try {
    await tx('readwrite', (s) => s.delete(key(path, elevated)));
  } catch {
    /* ignore */
  }
}

/** Calls `f` for a key at most once per `ms`, with the latest arguments. */
export function debounced<A extends unknown[]>(ms: number, f: (...a: A) => void) {
  const timers = new Map<string, number>();
  return (k: string, ...a: A) => {
    const t = timers.get(k);
    if (t) clearTimeout(t);
    timers.set(
      k,
      window.setTimeout(() => {
        timers.delete(k);
        f(...a);
      }, ms),
    );
  };
}
