// Organisationen (API: /teams): Mitglieder mit Rang und Gruppen, Rechte je Funktion für Ränge, Gruppen und einzelne
// Mitglieder. Die Knöpfe richten sich nach den eigenen Rechten; geprüft wird immer auf dem Server.
import { api } from './api.js';
import { button, cell, choices, confirmDialog, dialog, field, h, head, run, table, tag, toast } from './dom.js';

const TABS = [['overview', 'Übersicht'], ['members', 'Mitglieder'], ['ranks', 'Ränge'], ['groups', 'Gruppen'], ['rights', 'Rechte']];
const SHORT = ['–', 'T', 'L', 'L+S', 'V'];

const address = (id, tab, subject) => `#/teams?${new URLSearchParams({ id, tab, ...(subject ? { s: subject } : {}) })}`;
function go(context, hash) {
  if (location.hash === hash) context.reload();
  else location.hash = hash;
}

const card = (title, actions, ...content) =>
  h('section', { class: 'card glass' }, h('div', { class: 'title' }, h('h2', {}, title), h('div', { class: 'actions' }, actions)), content);
const row = (title, detail, ...actions) =>
  h('div', {}, h('div', {}, h('b', {}, title), h('small', {}, detail)), h('div', { class: 'actions' }, actions));
const option = (value, label, disabled = false) => h('option', { value, disabled }, label);

/** Fragt in einem Dialog nach; Fehler bleiben im Dialog stehen. Lädt nach dem Speichern neu. */
async function form(context, title, content, save, submit) {
  let result;
  if (!(await dialog({ title, content, submit, save: async () => { result = await save(); } }))) return false;
  await context.reload();
  return result ?? true;
}

async function createTeam(context) {
  const name = h('input', { maxlength: 100, autocomplete: 'off' });
  let id;
  const saved = await dialog({
    title: 'Organisation erstellen',
    content: [field('Name', name), h('p', { class: 'muted' }, 'Du wirst Inhaber. Die Ränge Leitung, Mitglied und Leser werden mit passenden Rechten angelegt.')],
    submit: 'Erstellen',
    save: async () => { id = (await api.post('/teams', { name: name.value })).id; },
  });
  if (saved) go(context, address(id, 'overview'));
}

/* ---------- Übersicht ---------- */

function overview(context, team, catalog) {
  const { can, me } = context;
  const groups = team.group_ids.map((id) => team.groups.find((g) => g.id === id)?.name).filter(Boolean);
  const owner = team.is_owner;

  const rename = () => {
    const name = h('input', { value: team.name, maxlength: 100, autocomplete: 'off' });
    return form(context, 'Organisation umbenennen', field('Name', name), () => api.patch(`/teams/${team.id}`, { name: name.value }));
  };
  const remove = async () => {
    let contents;
    try {
      contents = await api.get(`/teams/${team.id}/contents`);
    } catch (err) {
      return toast(err.message, true);
    }
    const gone = await dialog({
      title: 'Organisation löschen',
      content: [
        h('p', {}, `„${team.name}“ wird mit Mitgliedschaften, Rängen, Gruppen und Rechten endgültig gelöscht.`),
        contents.length
          ? [h('p', {}, 'Außerdem werden gelöscht:'), h('ul', {}, contents.map((c) => h('li', {}, `${c.label}: ${c.count}`)))]
          : h('p', { class: 'muted' }, 'Weitere Daten hängen nicht daran.'),
      ],
      submit: 'Endgültig löschen',
      save: () => api.del(`/teams/${team.id}`),
    });
    if (gone) go(context, '#/teams');
  };
  const leave = async () => {
    const left = await dialog({
      title: 'Organisation verlassen', content: h('p', {}, `Du verlierst den Zugriff auf alles von „${team.name}“.`),
      submit: 'Verlassen', save: () => api.del(`/teams/${team.id}/members/${me.id}`),
    });
    if (left) go(context, '#/teams');
  };

  return [
    card(team.name, team.status === 'archived' ? tag('Archiviert', 'bad') : null,
      h('p', {}, 'Dein Rang: ', h('b', {}, team.rank_name || 'ohne Rang'), ' ', owner ? tag('Inhaber', 'ok') : null),
      h('p', {}, 'Deine Gruppen: ', groups.length ? groups.map((g) => tag(g)) : String(team.group_ids.length || 'keine')),
      owner ? h('p', { class: 'muted' }, 'Als Inhaber darfst du alles: Rang und Gruppen schränken dich nicht ein.') : null,
      h('div', { class: 'actions' },
        owner && can('team:update') ? [
          button('Umbenennen', rename),
          button(team.status === 'archived' ? 'Wieder aktivieren' : 'Archivieren',
            () => run(context, () => api.patch(`/teams/${team.id}`, { status: team.status === 'archived' ? 'active' : 'archived' }))),
        ] : null,
        owner && can('team:delete') ? button('Organisation löschen', remove, 'danger') : null,
        button('Verlassen', leave, 'danger'))),
    card('Deine Rechte', null,
      h('p', { class: 'muted' }, 'Außer „Mitglieder & Ränge“ wirken die Rechte, sobald der jeweilige Bereich in Lite dazukommt.'),
      table(['Funktion', 'Stufe', 'Das heißt'], catalog.modules.map((m) => {
        // Inhaber stehen überall auf 4; manche Funktionen kennen nur niedrigere Stufen
        const level = Math.min(team.levels[m.key] ?? 0, m.levels.at(-1));
        return h('tr', {}, cell('', h('b', {}, m.label)), cell('Stufe', tag(catalog.levels[level], level ? 'ok' : '')), cell('', m.hints[level] || ''));
      }))),
  ];
}

/* ---------- Mitglieder ---------- */

function members(context, team) {
  const { can, me } = context;
  const update = can('team:update');
  const grantable = team.ranks.filter((r) => r.manageable);
  const groupName = (id) => team.groups.find((g) => g.id === id)?.name || '?';
  const path = (m) => `/teams/${team.id}/members/${m.id}`;

  const add = () => {
    const email = h('input', { type: 'email', maxlength: 200, autocomplete: 'off' });
    // Unterster Rang zuerst, das ist die Vorauswahl
    const rank = h('select', {}, [...grantable].reverse().map((r) => option(r.id, r.name)));
    return form(context, 'Mitglied hinzufügen',
      [field('E-Mail eines vorhandenen Kontos', email), field('Rang', rank)],
      () => api.post(`/teams/${team.id}/members`, { email: email.value.trim(), rank_id: rank.value }), 'Hinzufügen');
  };
  const rankSelect = (m) => {
    const known = grantable.some((r) => r.id === m.rank_id);
    const select = h('select', {
      'aria-label': `Rang von ${m.name}`, value: m.rank_id || '',
      onchange: () => run(context, () => api.patch(path(m), { rank_id: select.value }), 'Rang geändert'),
    }, known ? null : option(m.rank_id || '', m.rank_name || 'ohne Rang', true), grantable.map((r) => option(r.id, r.name)));
    return select;
  };
  const editGroups = (m) => {
    const pick = choices('Gruppen', team.groups, m.group_ids);
    return form(context, `Gruppen von ${m.name}`, pick.element, () => api.patch(path(m), { group_ids: pick.value() }));
  };
  const owner = async (m) => {
    const make = !m.is_owner;
    await form(context, make ? 'Zum Inhaber machen' : 'Inhaber entfernen',
      h('p', {}, make ? `${m.name} darf danach alles in dieser Organisation, auch dich entfernen.` : `${m.name} hat danach nur noch die Rechte aus Rang und Gruppen.`),
      () => api.patch(path(m), { is_owner: make }), make ? 'Zum Inhaber machen' : 'Entfernen');
  };
  const remove = async (m) => {
    const self = m.id === me.id;
    const done = await dialog({
      title: self ? 'Organisation verlassen' : 'Mitglied entfernen',
      content: h('p', {}, self ? `Du verlierst den Zugriff auf alles von „${team.name}“.` : `${m.name} aus „${team.name}“ entfernen?`),
      submit: self ? 'Verlassen' : 'Entfernen', save: () => api.del(path(m)),
    });
    if (done) go(context, self ? '#/teams' : address(team.id, 'members'));
  };

  const may = team.is_owner || team.levels.members >= 3;
  return card('Mitglieder', update && may && grantable.length ? button('Mitglied hinzufügen', add, 'main') : null,
    may && !team.is_owner ? h('p', { class: 'muted' }, 'Du verwaltest Mitglieder unter deinem Rang und vergibst nur Ränge und Gruppen, die nicht mehr dürfen als du.') : null,
    table(['Name', 'Rang', 'Gruppen', 'Aktionen'], team.members.map((m) => h('tr', {},
      cell('', h('b', {}, m.name), ' ', m.is_owner ? tag('Inhaber', 'ok') : null),
      cell('Rang', update && m.manageable ? rankSelect(m) : m.rank_name || '–'),
      cell('Gruppen', m.group_ids.length ? m.group_ids.map((id) => tag(groupName(id))) : '– ',
        update && m.manageable && team.groups.length ? button('Gruppen', () => editGroups(m)) : null),
      cell('', h('div', { class: 'actions' },
        update && team.is_owner && m.id !== me.id ? button(m.is_owner ? 'Inhaber entfernen' : 'Zum Inhaber machen', () => owner(m)) : null,
        m.id === me.id ? button('Verlassen', () => remove(m), 'danger')
          : update && m.manageable ? button('Entfernen', () => remove(m), 'danger') : null))))));
}

/* ---------- Ränge ---------- */

function ranks(context, team) {
  const update = context.can('team:update');
  const mayManage = update && (team.is_owner || team.levels.members >= 4);
  const nameDialog = (title, value, save) => {
    const name = h('input', { value, maxlength: 60, autocomplete: 'off' });
    return form(context, title, field('Name', name), () => save(name.value));
  };
  const move = (rank, direction) => run(context, () => api.patch(`/team-ranks/${rank.id}`, { move: direction }));

  return card('Ränge', mayManage ? button('Rang anlegen', () => nameDialog('Rang anlegen', '', (name) => api.post(`/teams/${team.id}/ranks`, { name })), 'main') : null,
    h('p', { class: 'muted' }, 'Höchster Rang oben. Neue Ränge kommen ganz nach unten und haben noch keine Rechte – die setzt du unter „Rechte“.'),
    h('div', { class: 'rows' }, team.ranks.map((r, i) => {
      const up = button('▲', () => move(r, 'up'));
      const down = button('▼', () => move(r, 'down'));
      up.disabled = i === 0 || !team.ranks[i - 1].manageable;
      down.disabled = i === team.ranks.length - 1;
      up.setAttribute('aria-label', `${r.name} nach oben`);
      down.setAttribute('aria-label', `${r.name} nach unten`);
      return row(r.name, r.members === 1 ? '1 Mitglied' : `${r.members} Mitglieder`,
        update && r.editable ? [
          up, down,
          button('Umbenennen', () => nameDialog('Rang umbenennen', r.name, (name) => api.patch(`/team-ranks/${r.id}`, { name }))),
          button('Löschen', () => form(context, 'Rang löschen', h('p', {}, `„${r.name}“ und seine Rechte werden gelöscht.`), () => api.del(`/team-ranks/${r.id}`), 'Löschen'), 'danger'),
        ] : null);
    })));
}

/* ---------- Gruppen ---------- */

function groups(context, team) {
  const mayManage = context.can('team:update') && (team.is_owner || team.levels.members >= 4);
  const memberName = (id) => team.members.find((m) => m.id === id)?.name || '?';
  const edit = (group) => {
    const name = h('input', { value: group?.name || '', maxlength: 60, autocomplete: 'off' });
    const description = h('input', { value: group?.description || '', maxlength: 500, autocomplete: 'off' });
    return form(context, group ? 'Gruppe bearbeiten' : 'Gruppe anlegen', [field('Name', name), field('Beschreibung (optional)', description)], () => {
      const body = { name: name.value, description: description.value };
      return group ? api.patch(`/team-groups/${group.id}`, body) : api.post(`/teams/${team.id}/groups`, body);
    });
  };

  return card('Gruppen', mayManage ? button('Gruppe anlegen', () => edit(), 'main') : null,
    h('p', { class: 'muted' }, 'Gruppen fassen Mitglieder unabhängig vom Rang zusammen, z. B. Abteilungen. Ihre Rechte kommen zum Rang dazu; zugewiesen werden sie unter „Mitglieder“.'),
    team.groups.length ? h('div', { class: 'rows' }, team.groups.map((g) => row(g.name,
      [g.description, g.member_ids.length ? g.member_ids.map(memberName).join(', ') : 'noch keine Mitglieder'].filter(Boolean).join(' · '),
      mayManage ? [
        button('Bearbeiten', () => edit(g)),
        button('Löschen', () => form(context, 'Gruppe löschen', h('p', {}, `„${g.name}“ und ihre Rechte werden gelöscht; die Mitglieder bleiben.`), () => api.del(`/team-groups/${g.id}`), 'Löschen'), 'danger'),
      ] : null)))
      : h('p', { class: 'muted' }, 'Noch keine Gruppen.'));
}

/* ---------- Rechte ---------- */

async function rights(context, team, catalog) {
  const subjects = [
    ['Ränge', team.ranks.map((r) => ({ value: `rank:${r.id}`, label: r.name, locked: !r.manageable }))],
    ['Gruppen', team.groups.map((g) => ({ value: `group:${g.id}`, label: g.name, locked: false }))],
    ['Mitglieder (persönlich)', team.members.filter((m) => !m.is_owner).map((m) => ({ value: `user:${m.id}`, label: m.name, locked: !m.manageable }))],
  ].filter(([, list]) => list.length);
  const all = subjects.flatMap(([, list]) => list);
  if (!all.length) return card('Rechte', null, h('p', { class: 'muted' }, 'Lege zuerst einen Rang an.'));

  const subject = all.find((s) => s.value === context.params.get('s')) || all[0];
  const [kind, id] = subject.value.split(':');
  const [data, effective] = await Promise.all([
    api.get(`/teams/${team.id}/permissions`),
    kind === 'user' ? api.get(`/teams/${team.id}/members/${id}/levels`) : null,
  ]);
  const stored = (column, subjectId, module) => data.rows.find((r) => r[column] === subjectId && r.module === module)?.level;
  const locked = subject.locked || !context.can('team:update');

  const levelSelect = (m) => {
    const level = stored(`${kind}_id`, id, m.key);
    const value = level === undefined ? (kind === 'user' ? '' : '0') : String(level);
    const mine = data.is_owner ? 4 : data.mine[m.key] ?? 0;
    const select = h('select', {
      'aria-label': m.label, value, disabled: locked,
      onchange: () => run(context, () => api.put(`/teams/${team.id}/permissions`, {
        subject: kind, subject_id: id, module: m.key, level: select.value === '' ? null : Number(select.value),
      }), 'Recht gespeichert'),
    },
    kind === 'user' ? option('', 'Wie Rang und Gruppen') : null,
    m.levels.map((l) => option(String(l), catalog.levels[l], l > mine && String(l) !== value)));
    return select;
  };
  const picker = h('select', { 'aria-label': 'Rechte für', value: subject.value, onchange: () => go(context, address(team.id, 'rights', picker.value)) },
    subjects.map(([label, list]) => h('optgroup', { label }, list.map((s) => option(s.value, s.label)))));

  const columns = [...team.ranks.map((r) => ({ ...r, column: 'rank_id', title: r.name })), ...team.groups.map((g) => ({ ...g, column: 'group_id', title: `${g.name} (Gruppe)` }))];
  const short = (c, module) => {
    const level = stored(c.column, c.id, module) ?? (c.column === 'group_id' ? null : 0);
    return level === null ? '·' : h('span', { title: catalog.levels[level] }, SHORT[level]);
  };

  return [
    card('Rechte', picker,
      h('p', { class: 'muted' }, 'Es gilt das höchste Recht aus Rang und Gruppen. Ein persönlich gesetztes Recht gilt genau so, auch wenn es weniger ist. Inhaber dürfen immer alles.'),
      subject.locked ? h('p', { class: 'muted' }, 'Diese Rechte ändert jemand über dir.')
        : data.is_owner ? null : h('p', { class: 'muted' }, 'Du vergibst nur, was du selbst hast; höhere Stufen sind ausgegraut.'),
      table(['Funktion', 'Recht', ...(effective ? ['Wirksam'] : []), 'Stufen'], catalog.modules.map((m) => h('tr', {},
        cell('', h('b', {}, m.label)),
        cell('Recht', levelSelect(m)),
        effective ? cell('Wirksam', tag(catalog.levels[effective[m.key] ?? 0], effective[m.key] ? 'ok' : '')) : null,
        cell('', h('small', {}, Object.entries(m.hints).map(([l, text]) => `${SHORT[l]}: ${text}`).join(' · '))))))),
    card('Alle Ränge und Gruppen', null,
      h('p', { class: 'muted' }, SHORT.map((s, l) => `${s} = ${catalog.levels[l]}`).join(' · ')),
      table(['Funktion', ...columns.map((c) => c.title)], catalog.modules.map((m) => h('tr', {},
        cell('', h('b', {}, m.label)), columns.map((c) => cell(c.title, short(c, m.key))))))),
  ];
}

/* ---------- Seite ---------- */

export async function render(context, view) {
  const [teams, catalog] = await Promise.all([api.get('/teams'), api.get('/teams/catalog')]);
  const create = context.can('team:create') ? button('Organisation erstellen', () => createTeam(context), 'main') : null;
  view.append(head('Organisationen', 'Mitglieder mit Rang und Gruppen, Rechte für jede Funktion', create));
  const team = teams.find((t) => t.id === context.params.get('id')) || teams[0];
  if (!team) {
    view.append(h('p', { class: 'card glass' }, 'Du bist noch in keiner Organisation.'));
    return;
  }

  const see = team.levels.members >= 2;
  const tabs = TABS.filter(([key]) => key === 'overview' || (key === 'rights' ? team.levels.members >= 4 : see));
  const tab = tabs.some(([key]) => key === context.params.get('tab')) ? context.params.get('tab') : 'overview';

  if (teams.length > 1) {
    const picker = h('select', { value: team.id, onchange: () => go(context, address(picker.value, tab)) },
      teams.map((t) => option(t.id, t.status === 'archived' ? `${t.name} (archiviert)` : t.name)));
    view.append(h('div', { class: 'card glass' }, field('Organisation', picker)));
  }
  if (tabs.length > 1) {
    view.append(h('nav', { class: 'pills glass sub', 'aria-label': 'Organisation' },
      tabs.map(([key, label]) => h('a', { href: address(team.id, key), class: key === tab ? 'on' : '', 'aria-current': key === tab ? 'page' : false }, label))));
  }
  const panel = { overview, members, ranks, groups, rights }[tab];
  view.append(...[await panel(context, team, catalog)].flat());
}
