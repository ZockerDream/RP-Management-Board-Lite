// Administration: Benutzer, Rollen und Gruppen
import { api } from './api.js';
import { button, check, choices, confirmDialog, dialog, field, formatDate, formatDateTime, h, hiddenMail, tag, toast } from './dom.js';

const STATUS = { active: ['Aktiv', 'ok'], locked: ['Gesperrt', 'bad'], disabled: ['Deaktiviert', 'bad'], invited: ['Eingeladen', ''] };
const ACTIONS = { read: 'Lesen', create: 'Anlegen', update: 'Ändern', delete: 'Löschen', export: 'Exportieren', assign: 'Ausgeben' };
const numberOrNull = (input) => (input.value === '' ? null : Number(input.value));

const head = (title, text, ...actions) =>
  h('div', { class: 'head glass' }, h('div', {}, h('h1', {}, title), h('p', { class: 'muted' }, text)), h('div', { class: 'actions' }, actions));
const table = (columns, rows) =>
  h('div', { class: 'scroll' }, h('table', {}, h('thead', {}, h('tr', {}, columns.map((c) => h('th', {}, c)))), h('tbody', {}, rows)));
// data-l beschriftet die Zelle, wenn die Tabelle auf dem Handy zu Karten wird
const cell = (label, ...content) => h('td', { 'data-l': label }, content);

/** Führt eine Aktion aus, meldet Fehler und lädt die Seite neu. */
async function run(context, action, done) {
  try {
    await action();
    if (done) toast(done);
  } catch (err) {
    toast(err.message, true);
  }
  await context.reload();
}

/* ---------- Benutzer ---------- */

async function userForm(context, user) {
  const { can, me } = context;
  const [roleData, groups] = await Promise.all([
    can('role:read') ? api.get('/admin/roles') : { roles: [] },
    can('group:read') ? api.get('/admin/groups') : [],
  ]);
  const name = h('input', { value: user?.name || '', maxlength: 100, autocomplete: 'off' });
  const email = h('input', { type: 'email', value: user?.email || '', maxlength: 200, autocomplete: 'off' });
  const password = h('input', { type: 'password', autocomplete: 'new-password' });
  const statuses = ['active', 'locked', 'disabled'];
  if (user && !statuses.includes(user.status)) statuses.push(user.status);
  const status = h('select', {}, statuses.map((s) => h('option', { value: s }, STATUS[s]?.[0] || s)));
  if (user) status.value = user.status;
  const expires = h('input', { type: 'date', value: user?.expires_at || '' });
  const budgets = h('input', { type: 'number', min: 0, value: user?.max_budgets ?? '' });
  const technical = h('input', { type: 'checkbox', checked: user?.no_person });
  const roles = choices('Rollen', roleData.roles, user?.role_ids);
  const groupChoice = choices('Gruppen', groups, user?.group_ids);

  const saved = await dialog({
    title: user ? 'Benutzer bearbeiten' : 'Benutzer anlegen',
    content: [
      field('Name', name),
      field('E-Mail', email),
      user ? field('Status', status) : null,
      field(user ? 'Neues Passwort (leer: bleibt)' : 'Passwort', password),
      can('role:read') ? roles.element : null,
      !user ? h('p', { class: 'muted' }, 'Ohne Auswahl bekommt das Konto die Standardrolle.') : null,
      can('group:read') && groups.length ? groupChoice.element : null,
      field('Zugang gilt bis einschließlich (optional)', expires),
      field('Höchstzahl Konten (optional)', budgets),
      h('label', { class: 'check' }, technical, ' Technisches Konto (ohne Personenakte)'),
    ],
    save: async () => {
      const body = {
        name: name.value.trim(), email: email.value.trim(), expires_at: expires.value || null,
        max_budgets: numberOrNull(budgets), no_person: technical.checked,
      };
      if (can('role:read')) body.role_ids = roles.value();
      if (can('group:read')) body.group_ids = groupChoice.value();
      if (password.value) body.password = password.value;
      if (!user) return api.post('/admin/users', { ...body, password: password.value });
      // „Aktiv“ erneut speichern hebt auch die Sperre nach Fehlversuchen auf
      if (status.value !== user.status || (user.temporarily_locked && status.value === 'active')) body.status = status.value;
      return api.patch(`/admin/users/${user.id}`, body);
    },
  });
  if (!saved) return;
  toast('Benutzer gespeichert');
  // Eigenes Passwort oder eigener Status beendet die eigene Sitzung; eigene Rollen ändern die Navigation
  if (user?.id === me.id && (password.value || status.value !== 'active')) return context.signedOut('Bitte melde dich neu an.');
  if (user?.id === me.id) return context.refreshMe();
  await context.reload();
}

async function users(context, view) {
  const { can, me } = context;
  const body = h('div', { class: 'card glass' });
  const search = h('input', { type: 'search', placeholder: 'Name oder E-Mail suchen …', 'aria-label': 'Benutzer suchen', value: context.query.users || '' });
  let latest = 0;
  const list = async () => {
    const run_ = ++latest;
    const rows = await api.get(`/admin/users?q=${encodeURIComponent(search.value.trim())}`);
    if (run_ !== latest) return;
    body.replaceChildren(rows.length ? table(['Name', 'Rollen', 'Gruppen', 'Letzte Anmeldung', 'Status', ''], rows.map((u) => h('tr', {},
      cell('Name', h('b', {}, u.name), h('br'), hiddenMail(u.email)),
      cell('Rollen', u.roles.map((r) => tag(r)), u.no_person ? tag('Technisch') : null),
      cell('Gruppen', u.groups.join(', ') || '–'),
      cell('Letzte Anmeldung', formatDateTime(u.last_login_at), u.totp_enabled ? tag('2FA', 'ok') : null),
      cell('Status', tag(STATUS[u.status]?.[0] || u.status, STATUS[u.status]?.[1]), u.temporarily_locked ? tag('Fehlversuche', 'bad') : null,
        u.expires_at ? h('small', { class: 'muted' }, ` bis ${formatDate(u.expires_at)}`) : null),
      cell('', h('div', { class: 'actions' },
        can('user:update') ? button('Bearbeiten', () => userForm(context, u).catch((e) => toast(e.message, true))) : null,
        can('user:update') && u.totp_enabled ? button('2FA zurücksetzen', async () => {
          if (await confirmDialog('2FA zurücksetzen', `Die Zwei-Faktor-Anmeldung von ${u.name} wird abgeschaltet.`, 'Zurücksetzen')) {
            await run(context, () => api.post(`/admin/users/${u.id}/reset-2fa`), '2FA zurückgesetzt');
          }
        }) : null,
        can('user:update') && u.id !== me.id ? button('Abmelden', async () => {
          if (await confirmDialog('Sitzungen beenden', `${u.name} wird auf allen Geräten abgemeldet.`, 'Beenden')) {
            await run(context, () => api.post(`/admin/users/${u.id}/revoke-sessions`), 'Sitzungen beendet');
          }
        }) : null,
        can('user:delete') && u.id !== me.id ? button('Löschen', async () => {
          if (await confirmDialog('Benutzer löschen', `${u.name} wird deaktiviert und kann sich nicht mehr anmelden. Die Daten bleiben erhalten.`, 'Löschen')) {
            await run(context, () => api.del(`/admin/users/${u.id}`), 'Benutzer gelöscht');
          }
        }, 'danger') : null,
      )),
    ))) : h('p', { class: 'muted' }, 'Keine Benutzer gefunden.'));
  };
  let timer;
  search.addEventListener('input', () => {
    context.query.users = search.value;
    clearTimeout(timer);
    timer = setTimeout(() => list().catch((e) => toast(e.message, true)), 250);
  });
  await list();
  view.replaceChildren(
    head('Benutzer', 'Konten anlegen, sperren und Rollen zuweisen.',
      can('user:create') ? button('Benutzer anlegen', () => userForm(context).catch((e) => toast(e.message, true)), 'main') : null,
      can('user:export') ? button('CSV-Export', () => api.download('/admin/users/export.csv', 'benutzer.csv').catch((e) => toast(e.message, true))) : null),
    h('div', { class: 'card glass' }, search),
    body,
  );
}

/* ---------- Rollen ---------- */

async function roleForm(context, catalog, role) {
  const readOnly = Boolean(role?.is_system);
  const name = h('input', { value: role?.name || '', maxlength: 60, disabled: readOnly });
  const description = h('input', { value: role?.description || '', maxlength: 300, disabled: readOnly });
  const budgets = h('input', { type: 'number', min: 0, value: role?.max_budgets ?? '', disabled: readOnly });
  const isDefault = h('input', { type: 'checkbox', checked: role?.is_default, disabled: readOnly });
  const has = new Set(role?.permissions || []);
  const matrix = h('div', { class: 'matrix' }, catalog.map((area) => h('fieldset', {},
    h('legend', {}, area.label, area.admin_only ? h('small', { class: 'muted' }, ' wirkt nur bei Admins') : null),
    h('div', { class: 'choices' }, area.actions.map((a) =>
      check(ACTIONS[a] || a, has.has(`${area.resource}:${a}`), { value: `${area.resource}:${a}`, disabled: readOnly, 'data-right': true }))),
  )));

  const saved = await dialog({
    title: role ? (readOnly ? `Rolle ansehen: ${role.name}` : `Rolle bearbeiten: ${role.name}`) : 'Rolle anlegen',
    wide: true,
    submit: readOnly ? null : 'Speichern',
    content: [
      field('Name', name),
      field('Beschreibung', description),
      field('Höchstzahl Konten (optional)', budgets),
      h('label', { class: 'check' }, isDefault, ' Standardrolle für neue Benutzer'),
      matrix,
    ],
    save: readOnly ? null : () => {
      const body = {
        name: name.value.trim(), description: description.value.trim(), max_budgets: numberOrNull(budgets), is_default: isDefault.checked,
        permissions: [...matrix.querySelectorAll('input[data-right]:checked')].map((i) => i.value),
      };
      return role ? api.put(`/admin/roles/${role.id}`, body) : api.post('/admin/roles', body);
    },
  });
  if (saved) {
    toast('Rolle gespeichert');
    await context.reload();
  }
}

async function roles(context, view) {
  const { can } = context;
  const { catalog, roles: list } = await api.get('/admin/roles');
  view.replaceChildren(
    head('Rollen und Rechte', 'Rollen bündeln Rechte und werden Benutzern oder Gruppen zugewiesen.',
      can('role:create') ? button('Rolle anlegen', () => roleForm(context, catalog), 'main') : null),
    h('div', { class: 'grid' }, list.map((r) => h('div', { class: 'card glass' },
      h('h2', {}, r.name, ' ', r.is_system ? tag('System') : null, r.is_default ? tag('Standard', 'ok') : null),
      h('p', { class: 'muted' }, r.description || 'Ohne Beschreibung'),
      h('p', {}, `${r.users} Benutzer · ${r.permissions.length} Rechte`),
      h('div', { class: 'actions' },
        r.is_system ? button('Ansehen', () => roleForm(context, catalog, r)) : null,
        !r.is_system && can('role:update') ? button('Bearbeiten', () => roleForm(context, catalog, r)) : null,
        !r.is_system && can('role:delete') ? button('Löschen', async () => {
          if (await confirmDialog('Rolle löschen', `„${r.name}“ wird allen Benutzern und Gruppen entzogen.`, 'Löschen')) {
            await run(context, () => api.del(`/admin/roles/${r.id}`), 'Rolle gelöscht');
          }
        }, 'danger') : null),
    ))),
  );
}

/* ---------- Gruppen ---------- */

async function groupForm(context, group) {
  const [roleData, people] = await Promise.all([api.get('/admin/roles'), api.get('/admin/users')]);
  const name = h('input', { value: group?.name || '', maxlength: 80 });
  const description = h('input', { value: group?.description || '', maxlength: 300 });
  const domain = h('input', { value: group?.auto_domain || '', maxlength: 100, placeholder: 'firma.de' });
  const roleChoice = choices('Rollen der Gruppe', roleData.roles, group?.role_ids);
  const members = choices('Mitglieder', people, group?.member_ids);
  const saved = await dialog({
    title: group ? 'Gruppe bearbeiten' : 'Gruppe anlegen',
    content: [
      field('Name', name),
      field('Beschreibung', description),
      field('E-Mail-Domain für automatische Zuordnung (greift erst mit der Registrierung)', domain),
      roleChoice.element,
      members.element,
    ],
    save: () => {
      const body = { name: name.value.trim(), description: description.value.trim(), auto_domain: domain.value.trim() || null, role_ids: roleChoice.value(), member_ids: members.value() };
      return group ? api.put(`/admin/groups/${group.id}`, body) : api.post('/admin/groups', body);
    },
  });
  if (saved) {
    toast('Gruppe gespeichert');
    // Die eigene Gruppe kann die eigenen Rechte ändern
    await context.refreshMe();
  }
}

async function groups(context, view) {
  const { can } = context;
  const list = await api.get('/admin/groups');
  const editable = can('role:read') && can('user:read');
  const open = (group) => groupForm(context, group).catch((e) => toast(e.message, true));
  view.replaceChildren(
    head('Gruppen', 'Appweite Gruppen: Jedes Mitglied bekommt die Rollen der Gruppe.',
      editable && can('group:create') ? button('Gruppe anlegen', () => open(), 'main') : null),
    h('div', { class: 'card glass' }, list.length ? table(['Gruppe', 'Rollen', 'Mitglieder', 'E-Mail-Domain', ''], list.map((g) => h('tr', {},
      cell('Gruppe', h('b', {}, g.name), h('br'), h('small', { class: 'muted' }, g.description)),
      cell('Rollen', g.roles.map((r) => tag(r))),
      cell('Mitglieder', g.members.join(', ') || '–'),
      cell('E-Mail-Domain', g.auto_domain || '–'),
      cell('', h('div', { class: 'actions' },
        editable && can('group:update') ? button('Bearbeiten', () => open(g)) : null,
        can('group:delete') ? button('Löschen', async () => {
          if (await confirmDialog('Gruppe löschen', `„${g.name}“ wird gelöscht; ihre Mitglieder verlieren die Rollen der Gruppe.`, 'Löschen')) {
            await run(context, () => api.del(`/admin/groups/${g.id}`), 'Gruppe gelöscht');
            await context.refreshMe();
          }
        }, 'danger') : null,
      )),
    ))) : h('p', { class: 'muted' }, 'Noch keine Gruppen.')),
  );
}

export const PAGES = {
  'admin/users': { label: 'Benutzer', right: 'user:read', render: users },
  'admin/roles': { label: 'Rollen und Rechte', right: 'role:read', render: roles },
  'admin/groups': { label: 'Gruppen', right: 'group:read', render: groups },
};
