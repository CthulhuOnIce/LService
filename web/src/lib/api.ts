// HTTP/WebSocket client for the agent API.

export class ApiError extends Error {
  status: number;
  data: any;
  constructor(status: number, message: string, data?: any) {
    super(message);
    this.status = status;
    this.data = data;
  }
}

type StepUpHandler = () => Promise<boolean>;
let stepUpHandler: StepUpHandler | null = null;
let unauthorizedHandler: (() => void) | null = null;

/** Registered by the app shell: shows the "confirm it's you" dialog. */
export function onStepUp(h: StepUpHandler) {
  stepUpHandler = h;
}
export function onUnauthorized(h: () => void) {
  unauthorizedHandler = h;
}

export interface ReqOpts {
  method?: string;
  body?: any;
  raw?: BodyInit;
  headers?: Record<string, string>;
  signal?: AbortSignal;
  /** Don't trigger the step-up dialog on 403 stepup. */
  noStepUp?: boolean;
}

export async function req<T = any>(path: string, opts: ReqOpts = {}): Promise<T> {
  const headers: Record<string, string> = { ...(opts.headers ?? {}) };
  let body: BodyInit | undefined = opts.raw;
  if (opts.body !== undefined) {
    headers['content-type'] = 'application/json';
    body = JSON.stringify(opts.body);
  }
  const r = await fetch(path, { method: opts.method ?? (body ? 'POST' : 'GET'), headers, body, signal: opts.signal, credentials: 'same-origin' });
  if (r.ok) {
    const ct = r.headers.get('content-type') ?? '';
    return (ct.includes('json') ? await r.json() : await r.text()) as T;
  }
  let data: any = null;
  try {
    data = await r.json();
  } catch {
    /* not json */
  }
  if (r.status === 403 && data?.stepup && !opts.noStepUp && stepUpHandler) {
    if (await stepUpHandler()) return req<T>(path, { ...opts, noStepUp: true });
    throw new ApiError(403, 'Cancelled', data);
  }
  if (r.status === 401 && data?.error === 'not logged in') unauthorizedHandler?.();
  throw new ApiError(r.status, data?.error ?? r.statusText ?? `HTTP ${r.status}`, data);
}

export const get = <T = any>(p: string, signal?: AbortSignal) => req<T>(p, { signal });
export const post = <T = any>(p: string, body: any = {}) => req<T>(p, { method: 'POST', body });
export const put = <T = any>(p: string, body: any) => req<T>(p, { method: 'PUT', body });
export const del = <T = any>(p: string) => req<T>(p, { method: 'DELETE' });

export function qs(params: Record<string, any>): string {
  const u = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v === undefined || v === null || v === '') continue;
    u.set(k, String(v));
  }
  const s = u.toString();
  return s ? `?${s}` : '';
}

export function wsUrl(path: string): string {
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  return `${proto}//${location.host}${path}`;
}

// ---- base64url helpers (WebAuthn) ----
export function b64uToBuf(s: string): ArrayBuffer {
  const b = atob(s.replace(/-/g, '+').replace(/_/g, '/') + '==='.slice((s.length + 3) % 4));
  const u = new Uint8Array(b.length);
  for (let i = 0; i < b.length; i++) u[i] = b.charCodeAt(i);
  return u.buffer;
}
export function bufToB64u(b: ArrayBuffer | Uint8Array): string {
  const u = b instanceof Uint8Array ? b : new Uint8Array(b);
  let s = '';
  for (let i = 0; i < u.length; i++) s += String.fromCharCode(u[i]);
  return btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

/** Run a passkey assertion with server-provided options; returns the body for */
/** /api/auth/(passkey/login|stepup/passkey)/finish. */
export async function passkeyAssert(opts: any) {
  const pk = opts.publicKey;
  const cred = (await navigator.credentials.get({
    publicKey: {
      challenge: b64uToBuf(pk.challenge),
      rpId: pk.rpId,
      timeout: pk.timeout,
      userVerification: pk.userVerification,
      allowCredentials: (pk.allowCredentials ?? []).map((c: any) => ({ type: 'public-key', id: b64uToBuf(c.id) })),
    },
  })) as PublicKeyCredential | null;
  if (!cred) throw new Error('Cancelled');
  const r = cred.response as AuthenticatorAssertionResponse;
  return {
    challenge_id: opts.challenge_id,
    id: bufToB64u(cred.rawId),
    client_data: bufToB64u(r.clientDataJSON),
    authenticator_data: bufToB64u(r.authenticatorData),
    signature: bufToB64u(r.signature),
  };
}

export async function passkeyRegister(name: string) {
  const o = await post('/api/auth/passkey/register/start');
  const pk = o.publicKey;
  const cred = (await navigator.credentials.create({
    publicKey: {
      challenge: b64uToBuf(pk.challenge),
      rp: pk.rp,
      user: { ...pk.user, id: b64uToBuf(pk.user.id) },
      pubKeyCredParams: pk.pubKeyCredParams,
      authenticatorSelection: pk.authenticatorSelection,
      attestation: pk.attestation,
      timeout: pk.timeout,
      excludeCredentials: (pk.excludeCredentials ?? []).map((c: any) => ({ type: 'public-key', id: b64uToBuf(c.id) })),
    },
  })) as PublicKeyCredential | null;
  if (!cred) throw new Error('Cancelled');
  const r = cred.response as AuthenticatorAttestationResponse;
  return post('/api/auth/passkey/register/finish', {
    challenge_id: o.challenge_id,
    name,
    client_data: bufToB64u(r.clientDataJSON),
    attestation_object: bufToB64u(r.attestationObject),
  });
}

export const passkeysSupported = () => typeof window !== 'undefined' && !!window.PublicKeyCredential && window.isSecureContext;

// ---- formatting ----
export function fmtBytes(n: number | null | undefined, digits = 1): string {
  if (n === null || n === undefined || isNaN(n)) return '—';
  const u = ['B', 'KB', 'MB', 'GB', 'TB', 'PB'];
  let i = 0;
  let v = n;
  while (Math.abs(v) >= 1024 && i < u.length - 1) {
    v /= 1024;
    i++;
  }
  return `${i === 0 ? v : v.toFixed(v >= 100 ? 0 : digits)} ${u[i]}`;
}

export function fmtDuration(secs: number): string {
  secs = Math.max(0, Math.floor(secs));
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (d) return `${d}d ${h}h`;
  if (h) return `${h}h ${m}m`;
  if (m) return `${m}m ${secs % 60}s`;
  return `${secs}s`;
}

export function fmtTime(ts: number | string | null | undefined): string {
  if (!ts) return '—';
  const d = typeof ts === 'number' ? new Date(ts < 1e12 ? ts * 1000 : ts) : new Date(ts);
  const now = new Date();
  const sameDay = d.toDateString() === now.toDateString();
  return sameDay ? d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) : d.toLocaleDateString([], { year: d.getFullYear() === now.getFullYear() ? undefined : 'numeric', month: 'short', day: 'numeric' }) + ' ' + d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}

export function fmtAgo(ts: number): string {
  const s = Date.now() / 1000 - (ts > 1e12 ? ts / 1000 : ts);
  if (s < 45) return 'just now';
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400) return `${Math.round(s / 3600)} h ago`;
  return `${Math.round(s / 86400)} d ago`;
}
