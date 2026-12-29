// Zugriff auf die API. Das Access-Token liegt nur im Speicher; nach dem Neuladen holt das Cookie ein neues.
let token = null;
let refreshing = null;
let onExpired = () => {};

export const setToken = (value) => { token = value; };
export const whenExpired = (fn) => { onExpired = fn; };

const send = (method, path, body) => {
  const headers = {};
  const file = body instanceof Blob;
  if (token) headers.authorization = `Bearer ${token}`;
  if (body !== undefined) headers['content-type'] = file ? 'application/octet-stream' : 'application/json';
  return fetch(`/api${path}`, { method, headers, body: body === undefined || file ? body : JSON.stringify(body), credentials: 'same-origin', cache: 'no-store' });
};

// Die Sperre gilt über alle Tabs: Jedes Erneuern tauscht das Cookie aus, gleichzeitige Versuche würden scheitern
const locked = (fn) => (navigator.locks ? navigator.locks.request('bm-refresh', fn) : fn());

export function refresh() {
  refreshing ||= locked(async () => {
    const r = await send('POST', '/auth/refresh');
    if (!r.ok) return false;
    token = (await r.json()).access_token;
    return true;
  }).catch(() => false).finally(() => { refreshing = null; });
  return refreshing;
}

async function request(method, path, body, asFile = false) {
  let r = await send(method, path, body);
  const protectedPath = !path.startsWith('/auth/');
  if (r.status === 401 && protectedPath && (await refresh())) r = await send(method, path, body);
  if (asFile && r.ok) return r.blob();
  const data = await r.json().catch(() => null);
  if (r.status === 401 && protectedPath) {
    token = null;
    onExpired();
  }
  if (!r.ok) throw Object.assign(new Error(data?.message || `Fehler ${r.status}`), { status: r.status, code: data?.error });
  return data;
}

export const api = {
  get: (path) => request('GET', path),
  post: (path, body = {}) => request('POST', path, body),
  put: (path, body = {}) => request('PUT', path, body),
  patch: (path, body = {}) => request('PATCH', path, body),
  del: (path) => request('DELETE', path),
  upload: (path, file) => request('POST', path, file),
  // Datei mit Anmeldung laden: Ein normaler Link hätte kein Token
  async download(path, filename) {
    const url = URL.createObjectURL(await request('GET', path, undefined, true));
    const link = Object.assign(document.createElement('a'), { href: url, download: filename });
    document.body.append(link);
    link.click();
    link.remove();
    setTimeout(() => URL.revokeObjectURL(url), 5000);
  },
};
