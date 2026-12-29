import { PAGES } from './admin.js';
import { api, refresh, setToken, whenExpired } from './api.js';
import * as dashboard from './dashboard.js';
import { closeDialogs, h, toast } from './dom.js';
import { renderAccounts, renderRecurring, renderTransactions } from './finance.js';
import * as teams from './teams.js';

const $ = (selector, root = document) => root.querySelector(selector);
const authEl = $('#auth');
const appEl = $('#app');
let appName = 'RP-Management-Board';
let session = null; // angemeldeter Benutzer samt Rechten
const query = {}; // Suchtexte bleiben beim Seitenwechsel
let shown = 0;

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

function loginScreen(lead = 'Melde dich mit deinem Konto an.') {
  session = null;
  shown += 1;
  closeDialogs();
  $('#view').replaceChildren();
  showForm({
    title: 'Willkommen zurück',
    lead,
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

const can = (right) => Boolean(session?.permissions.includes(right));

async function loadMe() {
  session = await api.get('/me');
  const { user } = session;
  document.documentElement.dataset.accent = user.accent;
  store('bm-accent', user.accent);
  // Die Wahl auf diesem Gerät geht vor; sonst gilt die des Kontos (bei „system“ schon durch theme.js gesetzt)
  if (!localStorage.getItem('bm-theme') && user.theme !== 'system') document.documentElement.dataset.theme = user.theme;
  fill('[data-initials]', user.name.split(/\s+/).map((part) => part[0]).slice(0, 2).join('').toUpperCase());
}

function home(view) {
  const { user, permissions, roles } = session;
  view.replaceChildren(h('div', { class: 'card glass' },
    h('h1', {}, `Hallo ${user.name}`),
    h('p', { class: 'muted' }, `Du bist angemeldet als ${user.email}.`),
    h('dl', {},
      h('dt', {}, 'Rollen'), h('dd', {}, roles.join(', ') || 'keine'),
      h('dt', {}, 'Rechte'), h('dd', {}, String(permissions.length)),
      h('dt', {}, 'Zwei-Faktor'), h('dd', {}, user.totp_enabled ? 'aktiv' : 'nicht eingerichtet')),
    h('p', { class: 'muted' }, 'Die weiteren Bereiche folgen Schritt für Schritt.')));
}

// Bereiche mit eigenem Eintrag in der oberen Navigation
const AREAS = {
  budgets: { label: 'Konten', right: 'budget:read', render: renderAccounts },
  transactions: { label: 'Transaktionen', right: 'transaction:read', render: renderTransactions },
  recurring: { label: 'Daueraufträge', right: 'recurring:read', render: renderRecurring },
  teams: { label: 'Organisationen', right: 'team:read', render: teams.render },
};

// Adressen wie #/admin/users oder #/teams?tab=ranks; die Navigation zeigt nur, was die Rechte erlauben
async function route() {
  if (!session) return;
  const current = ++shown;
  closeDialogs();
  const admin = can('admin:access') ? Object.entries(PAGES).filter(([, page]) => can(page.right)) : [];
  const areas = Object.entries(AREAS).filter(([, area]) => can(area.right));
  let [key, search] = location.hash.replace(/^#\/?/, '').split('?');
  if (key === 'admin') key = admin[0]?.[0] || '';
  const sub = admin.find(([path]) => path === key)?.[1];
  const area = areas.find(([path]) => path === key)?.[1];
  const page = sub || area;
  const link = (path, label, on) => h('a', { href: `#/${path}`, class: on ? 'on' : '', 'aria-current': on ? 'page' : false }, label);
  $('#nav').replaceChildren(
    link('', can('budget:read') ? 'Dashboard' : 'Start', !page),
    ...areas.map(([path, a]) => link(path, a.label, a === area)),
    ...(admin.length ? [link('admin', 'Administration', Boolean(sub))] : []));
  $('#subnav').replaceChildren(...admin.map(([path, p]) => link(path, p.label, p === sub)));
  $('#subnav').hidden = !sub;

  const view = h('div', { class: 'view' });
  const context = {
    can, query, me: session.user,
    params: new URLSearchParams(search),
    reload: route,
    signedOut: (message) => { setToken(null); loginScreen(message); },
    refreshMe: async () => { await loadMe(); await route(); },
  };
  try {
    if (page) await page.render(context, view);
    else if (can('budget:read')) await dashboard.render(context, view);
    else home(view);
  } catch (err) {
    view.replaceChildren(h('p', { class: 'card glass error' }, err.message));
  }
  // Ein inzwischen begonnener Seitenwechsel gewinnt
  if (current === shown && session) $('#view').replaceChildren(view);
}

async function showApp() {
  await loadMe();
  await route();
  authEl.hidden = true;
  authEl.textContent = '';
  appEl.hidden = false;
}

window.addEventListener('hashchange', () => route().catch((err) => toast(err.message, true)));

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
    history.replaceState(null, '', '#/');
    loginScreen();
  }
});

whenExpired(() => loginScreen('Deine Sitzung ist abgelaufen. Bitte melde dich neu an.'));

try {
  const config = await api.get('/auth/config');
  appName = config.app_name;
  fill('[data-app-name]', appName);
  if (await refresh()) await showApp();
  else loginScreen();
} catch {
  $('.card', authEl).textContent = 'Server nicht erreichbar. Bitte lade die Seite neu.';
}
