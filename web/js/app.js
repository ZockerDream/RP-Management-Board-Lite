import { api, refresh, setToken, whenExpired } from './api.js';

const $ = (selector, root = document) => root.querySelector(selector);
const authEl = $('#auth');
const appEl = $('#app');
let appName = 'RP-Management-Board';

const store = (key, value) => { try { localStorage.setItem(key, JSON.stringify(value)); } catch { /* privater Modus */ } };
const fill = (selector, text) => document.querySelectorAll(selector).forEach((el) => { el.textContent = text; });

// Feste Vorlagen ohne Benutzerdaten; alles Veränderliche kommt über textContent hinein
function showForm({ title, lead, fields, submit, extra = '', send }) {
  appEl.hidden = true;
  authEl.hidden = false;
  authEl.innerHTML = `<div class="card">
    <div class="brand"><img src="favicon.svg" alt="" width="32" height="32"><span data-app-name></span></div>
    <h1>${title}</h1><p class="muted">${lead}</p>
    <form novalidate>${fields}<p class="error" role="alert" hidden></p><button class="primary" type="submit">${submit}</button></form>${extra}
  </div>`;
  fill('[data-app-name]', appName);
  const form = $('form', authEl);
  const error = $('.error', form);
  form.addEventListener('submit', async (event) => {
    event.preventDefault();
    const button = $('button[type=submit]', form);
    error.hidden = true;
    button.disabled = true;
    try {
      await send(Object.fromEntries(new FormData(form)));
    } catch (err) {
      error.textContent = err.message;
      error.hidden = false;
      button.disabled = false;
    }
  });
  $('input', form).focus();
}

const input = (name, label, type, autocomplete) =>
  `<label>${label}<input name="${name}" type="${type}" autocomplete="${autocomplete}" required></label>`;

function loginScreen() {
  showForm({
    title: 'Willkommen zurück',
    lead: 'Melde dich mit deinem Konto an.',
    fields: input('email', 'E-Mail', 'email', 'username') + input('password', 'Passwort', 'password', 'current-password'),
    submit: 'Anmelden',
    send: async (values) => {
      const result = await api.post('/auth/login', { email: values.email, password: values.password });
      if (result.mfa_required) return codeScreen(result.mfa_token);
      setToken(result.access_token);
      await showApp();
    },
  });
}

function codeScreen(mfaToken) {
  showForm({
    title: 'Zwei-Faktor-Anmeldung',
    lead: 'Gib den 6-stelligen Code deiner Authenticator-App oder einen Wiederherstellungscode ein.',
    fields: input('code', 'Code', 'text', 'one-time-code'),
    submit: 'Bestätigen',
    extra: '<p class="muted below"><button class="chip" type="button" data-action="back">Abbrechen</button></p>',
    send: async (values) => {
      const result = await api.post('/auth/2fa/login', { mfa_token: mfaToken, code: values.code.trim() });
      setToken(result.access_token);
      await showApp();
    },
  });
}

async function showApp() {
  const { user, permissions, roles } = await api.get('/me');
  document.documentElement.dataset.accent = user.accent;
  store('bm-accent', user.accent);
  // Die Wahl auf diesem Gerät geht vor; sonst gilt die des Kontos (bei „system“ schon durch theme.js gesetzt)
  if (!localStorage.getItem('bm-theme') && user.theme !== 'system') document.documentElement.dataset.theme = user.theme;
  fill('[data-name]', user.name);
  fill('[data-email]', user.email);
  fill('[data-initials]', user.name.split(/\s+/).map((part) => part[0]).slice(0, 2).join('').toUpperCase());
  fill('[data-roles]', roles.join(', ') || 'keine');
  fill('[data-rights]', permissions.length);
  fill('[data-totp]', user.totp_enabled ? 'aktiv' : 'nicht eingerichtet');
  authEl.hidden = true;
  authEl.textContent = '';
  appEl.hidden = false;
}

document.addEventListener('click', async (event) => {
  const action = event.target.closest('[data-action]')?.dataset.action;
  if (action === 'back') loginScreen();
  if (action === 'theme') {
    const next = document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark';
    document.documentElement.dataset.theme = next;
    store('bm-theme', next);
  }
  if (action === 'logout') {
    try {
      await api.post('/auth/logout');
    } catch {
      alert('Abmelden fehlgeschlagen: Server nicht erreichbar.');
      return;
    }
    setToken(null);
    loginScreen();
  }
});

whenExpired(loginScreen);

try {
  const config = await api.get('/auth/config');
  appName = config.app_name;
  fill('[data-app-name]', appName);
  if (await refresh()) await showApp();
  else loginScreen();
} catch {
  $('.card', authEl).textContent = 'Server nicht erreichbar. Bitte lade die Seite neu.';
}
