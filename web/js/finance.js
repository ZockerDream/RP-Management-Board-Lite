// Konten, Transaktionen und Daueraufträge (API: /budgets, /transactions, /recurring). Die Knöpfe richten sich nach
// Rechten und Kontostufe (2 lesen, 3 buchen, 4 löschen); geprüft wird immer auf dem Server.
import { api } from './api.js';
import { dot } from './charts.js';
import { button, cell, check, confirmDialog, dialog, field, formatDate, h, head, run, table, tag, toast } from './dom.js';

const PERIODS = [['daily', 'pro Tag'], ['weekly', 'pro Woche'], ['monthly', 'pro Monat'], ['yearly', 'pro Jahr']];
const RHYTHMS = [['daily', 'täglich', 'Tage'], ['weekly', 'wöchentlich', 'Wochen'], ['monthly', 'monatlich', 'Monate'], ['yearly', 'jährlich', 'Jahre']];
const SOURCES = { recurring: 'Dauerauftrag', asset: 'Objektkosten', import: 'Import', payroll: 'Gehalt', interest: 'Zinsen', transfer: 'Umbuchung', invoice: 'Rechnung', cash: 'Kasse' };
const SHARE = { pending: 'Bestätigung offen', accepted: 'bestätigt', declined: 'abgelehnt', revoked: 'beendet' };

export const money = (value, currency = 'EUR', short = false) =>
  Number(value).toLocaleString('de-DE', { style: 'currency', currency, ...(short ? { maximumFractionDigits: 0 } : {}) });
export const signed = (type, value, currency) =>
  h('b', { class: type === 'expense' ? 'out' : 'in' }, `${type === 'expense' ? '−' : type === 'income' ? '+' : ''}${money(value, currency)}`);
export const today = () => new Date().toLocaleDateString('sv-SE');
const number = (value) => Number(value).toLocaleString('de-DE', { maximumFractionDigits: 4 });
const option = (value, label) => h('option', { value }, label);
const select = (value, options, props = {}) => h('select', { value, ...props }, options.map(([v, l]) => option(v, l)));
const input = (props) => h('input', { autocomplete: 'off', ...props });
const loadAccounts = async () => (await api.get('/budgets'));
const writableAccounts = (accounts) => accounts.filter((a) => a.level >= 3 && !a.archived);

async function form(context, title, content, save, submit) {
  if (!(await dialog({ title, content, submit, save }))) return;
  await context.reload();
}

/* ---------- Konten ---------- */

async function accountDialog(context, account) {
  const teams = !account && context.can('team:read') ? (await api.get('/teams')).filter((t) => t.levels?.budget >= 3) : [];
  const name = input({ value: account?.name || '', maxlength: 100 });
  const type = select('solo', [['solo', 'Persönlich'], ...(teams.length ? [['shared', 'Geteilt (Organisation)']] : [])]);
  const team = select(teams[0]?.id, teams.map((t) => [t.id, t.name]));
  const teamField = field('Organisation', team);
  teamField.hidden = true;
  type.addEventListener('change', () => { teamField.hidden = type.value !== 'shared'; });
  const code = account?.currency || context.me.currency || 'EUR';
  const currency = select(code, [...new Set(['EUR', 'USD', 'CHF', 'GBP', code])].map((c) => [c, c]));
  const rate = input({ inputmode: 'decimal', value: account?.interest_rate ? number(account.interest_rate) : '', placeholder: 'z. B. 1,5' });
  const period = select(account?.interest_period || 'monthly', PERIODS);
  await form(context, account ? 'Konto bearbeiten' : 'Konto anlegen', [
    field('Name', name), account ? null : [field('Art', type), teamField],
    field('Währung', currency), account ? h('p', { class: 'muted' }, 'Beträge werden beim Ändern der Währung nicht umgerechnet.') : null,
    h('fieldset', {}, h('legend', {}, 'Zinsen (optional)'),
      h('p', { class: 'muted' }, 'Gutschrift am Ende jedes Zeitraums auf den durchschnittlichen Tagessaldo. Tage im Minus zählen nicht. Leer lassen für keine Zinsen.'),
      field('Zinssatz in %', rate), field('Zeitraum', period)),
  ], () => {
    const body = { name: name.value, currency: currency.value, interest_rate: rate.value.trim(), interest_period: rate.value.trim() ? period.value : null };
    return account ? api.patch(`/budgets/${account.id}`, body)
      : api.post('/budgets', { ...body, type: type.value, team_id: type.value === 'shared' ? team.value : null });
  }, account ? 'Speichern' : 'Anlegen');
}

async function categoryDialog(context, id) {
  const account = (await loadAccounts()).find((a) => a.id === id);
  if (!account) return;
  const list = h('div', { class: 'rows' });
  const name = input({ maxlength: 60, placeholder: 'Neue Kategorie' });
  const color = input({ type: 'color', value: '#6366f1', 'aria-label': 'Farbe' });
  const draw = async () => {
    const categories = (await loadAccounts()).find((a) => a.id === id)?.categories || [];
    list.replaceChildren(...categories.map((c) => h('div', {}, h('div', {}, dot(c.color), ' ', c.name),
      h('div', { class: 'actions' }, button('Löschen', async () => {
        try { await api.del(`/categories/${c.id}`); await draw(); } catch (err) { toast(err.message, true); }
      }, 'danger')))));
  };
  await draw();
  await dialog({
    title: `Kategorien von ${account.name}`,
    content: [list, field('Name', name), field('Farbe', color), h('p', { class: 'muted' }, 'Buchungen einer gelöschten Kategorie bleiben ohne Kategorie erhalten.')],
    submit: 'Hinzufügen',
    save: () => api.post(`/budgets/${id}/categories`, { name: name.value, color: color.value }),
  });
  await context.reload();
}

export async function renderAccounts(context, view) {
  const { can } = context;
  const accounts = await loadAccounts();
  const showArchived = context.params.get('archiv') === '1';
  const shown = accounts.filter((a) => a.archived === showArchived);
  const card = (a) => h('section', { class: 'card glass account' },
    h('div', { class: 'title' }, h('h2', {}, a.name), h('div', {}, a.type === 'shared' ? tag(a.team_name || 'Organisation') : tag('Persönlich'), a.archived ? tag('Archiviert', 'bad') : null)),
    h('p', { class: `balance ${Number(a.balance) < 0 ? 'out' : ''}` }, money(a.balance, a.currency)),
    h('p', { class: 'muted' }, `Einnahmen ${money(a.income, a.currency)} · Ausgaben ${money(a.expenses, a.currency)}`),
    a.interest_rate ? h('p', { class: 'muted' },
      `Zinsen: ${number(a.interest_rate)} % ${PERIODS.find(([v]) => v === a.interest_period)?.[1]}, nächste Gutschrift ${formatDate(a.interest_next_on)}, bisher ${money(a.interest_total, a.currency)}`) : null,
    h('div', { class: 'chips' }, a.categories.map((c) => h('span', { class: 'tag' }, dot(c.color), ' ', c.name))),
    h('div', { class: 'actions' },
      h('a', { class: 'chip', href: `#/transactions?budget_id=${a.id}` }, 'Buchungen'),
      a.level >= 3 && can('budget:update') ? [
        a.archived ? null : button('Bearbeiten', () => accountDialog(context, a)),
        a.archived ? null : button('Kategorien', () => categoryDialog(context, a.id)),
        button(a.archived ? 'Wiederherstellen' : 'Archivieren', () => run(context, () => api.patch(`/budgets/${a.id}`, { archived: !a.archived }))),
      ] : null,
      a.level >= 4 && can('budget:delete') ? button('Löschen', async () => {
        if (await confirmDialog('Konto löschen', `„${a.name}“ wird mit allen Buchungen, Belegen und Daueraufträgen endgültig gelöscht.`, 'Endgültig löschen')) {
          await run(context, () => api.del(`/budgets/${a.id}`), 'Konto gelöscht');
        }
      }, 'danger') : null));
  view.replaceChildren(
    head('Konten', 'Persönliche Konten und Konten deiner Organisationen',
      accounts.some((a) => a.archived) ? h('a', { class: 'chip', href: showArchived ? '#/budgets' : '#/budgets?archiv=1' }, showArchived ? 'Offene zeigen' : 'Archiv zeigen') : null,
      can('budget:create') ? button('Konto anlegen', () => accountDialog(context), 'main') : null),
    shown.length ? h('div', { class: 'grid' }, shown.map(card))
      : h('p', { class: 'card glass' }, showArchived ? 'Keine archivierten Konten.' : 'Noch keine Konten.'));
}

/* ---------- Transaktionen ---------- */

export async function bookingDialog(context, accounts, booking) {
  const open = writableAccounts(accounts);
  if (!open.length) return toast('Lege zuerst ein Konto an, auf dem du buchen darfst.', true);
  const account = select(booking?.budget_id || context.query.account || open[0].id, open.map((a) => [a.id, `${a.name} (${a.currency})`]), { disabled: Boolean(booking) });
  if (!account.value) account.value = open[0].id;
  const deposit = booking?.type === 'deposit';
  const type = select(booking?.type || 'expense', [['expense', 'Ausgabe'], ['income', 'Einnahme'], ...(deposit ? [['deposit', 'Einzahlung (aus dem großen Board)']] : [])]);
  const category = h('select', {});
  const categories = () => {
    const list = accounts.find((a) => a.id === account.value)?.categories || [];
    category.replaceChildren(option('', 'Ohne Kategorie'), ...list.map((c) => option(c.id, c.name)));
  };
  categories();
  category.value = booking?.category_id || '';
  account.addEventListener('change', categories);
  const amount = input({ inputmode: 'decimal', value: booking ? booking.amount.replace('.', ',') : '', placeholder: '0,00' });
  const date = input({ type: 'date', value: booking?.booked_at || today() });
  const title = input({ value: booking?.title || '', maxlength: 200 });
  const note = input({ value: booking?.note || '', maxlength: 2000 });
  const tags = input({ value: (booking?.tags || []).join(', ') });
  const file = booking || !context.can('transaction:update') ? null : input({ type: 'file', accept: 'application/pdf,image/png,image/jpeg' });
  let created;
  await form(context, booking ? 'Buchung bearbeiten' : 'Buchung anlegen', [
    field('Konto', account), field('Art', type), field('Betrag', amount), field('Datum', date), field('Text', title), field('Kategorie', category),
    field('Notiz', note), field('Schlagwörter (mit Komma)', tags), file ? field('Beleg (PDF, PNG, JPEG)', file) : null,
  ], async () => {
    const body = {
      type: type.value, amount: amount.value, booked_at: date.value, title: title.value, note: note.value, category_id: category.value || null,
      tags: tags.value.split(',').map((t) => t.trim()).filter(Boolean),
    };
    if (booking) return api.patch(`/transactions/${booking.id}`, body);
    // Schlägt nur der Beleg fehl, bucht ein zweiter Versuch nicht noch einmal
    created ||= (await api.post('/transactions', { ...body, budget_id: account.value })).id;
    if (file?.files[0]) await attach(created, file.files[0]);
    context.query.account = account.value;
  });
  // Auch nach Abbrechen kann schon gebucht sein
  if (created) await context.reload();
}

async function attach(id, file) {
  if (file.size > 10 * 1024 * 1024) throw new Error('Die Datei ist größer als 10 MB');
  await api.upload(`/transactions/${id}/attachments?name=${encodeURIComponent(file.name)}`, file);
}

async function receiptsDialog(context, booking) {
  const list = h('div', { class: 'rows' });
  const editable = booking.level >= 3 && !booking.archived && context.can('transaction:update');
  const draw = async () => {
    const files = await api.get(`/transactions/${booking.id}/attachments`);
    list.replaceChildren(...(files.length ? files.map((f) => h('div', {}, h('div', {}, f.name, h('small', {}, `${Math.ceil(f.size / 1024)} KB`)),
      h('div', { class: 'actions' },
        button('Herunterladen', () => api.download(`/attachments/${f.id}`, f.name).catch((err) => toast(err.message, true))),
        editable ? button('Löschen', async () => {
          try { await api.del(`/attachments/${f.id}`); await draw(); } catch (err) { toast(err.message, true); }
        }, 'danger') : null))) : [h('p', { class: 'muted' }, 'Noch keine Belege.')]));
  };
  await draw();
  const file = input({ type: 'file', accept: 'application/pdf,image/png,image/jpeg' });
  await dialog({
    title: 'Belege', content: [list, editable ? field('Neuer Beleg (PDF, PNG, JPEG, höchstens 10 MB)', file) : null], submit: editable ? 'Hochladen' : null,
    save: async () => {
      if (!file.files[0]) throw new Error('Bitte wähle eine Datei');
      await attach(booking.id, file.files[0]);
    },
  });
  await context.reload();
}

const PAGE = 50;

export async function renderTransactions(context, view) {
  const { can, params } = context;
  const accounts = await loadAccounts();
  const offset = Math.max(0, Number(params.get('offset')) || 0);
  const filter = new URLSearchParams();
  for (const key of ['q', 'budget_id', 'type', 'category_id', 'from', 'to']) if (params.get(key)) filter.set(key, params.get(key));
  const data = await api.get(`/transactions?${filter}&limit=${PAGE}&offset=${offset}`);
  const go = (changes) => {
    const next = new URLSearchParams(filter);
    for (const [key, value] of Object.entries(changes)) value ? next.set(key, value) : next.delete(key);
    const hash = `#/transactions?${next}`;
    if (location.hash === hash) context.reload();
    else location.hash = hash;
  };

  const chosen = accounts.find((a) => a.id === filter.get('budget_id'));
  const search = input({ type: 'search', value: filter.get('q') || '', placeholder: 'Text, Notiz, Schlagwort', maxlength: 100 });
  const account = select(filter.get('budget_id') || '', [['', 'Alle Konten'], ...accounts.map((a) => [a.id, a.name])]);
  const type = select(filter.get('type') || '', [['', 'Alle Arten'], ['income', 'Einnahmen'], ['expense', 'Ausgaben'], ['deposit', 'Einzahlungen']]);
  const category = select(filter.get('category_id') || '', [['', 'Alle Kategorien'], ...(chosen?.categories || []).map((c) => [c.id, c.name])], { disabled: !chosen });
  const from = input({ type: 'date', value: filter.get('from') || '' });
  const to = input({ type: 'date', value: filter.get('to') || '' });
  const filterForm = h('form', {
    class: 'card glass filters', novalidate: true,
    onsubmit: (event) => {
      event.preventDefault();
      go({ q: search.value.trim(), budget_id: account.value, type: type.value, category_id: account.value === filter.get('budget_id') ? category.value : '', from: from.value, to: to.value });
    },
  }, field('Suche', search), field('Konto', account), field('Art', type), field('Kategorie', category), field('Von', from), field('Bis', to),
    h('div', { class: 'actions' }, h('button', { type: 'submit', class: 'primary' }, 'Filtern'), button('Zurücksetzen', () => { location.hash = '#/transactions'; go({ q: '', budget_id: '', type: '', category_id: '', from: '', to: '' }); })));

  const rows = data.items.map((t) => {
    const open = t.level >= 3 && !t.archived;
    const locked = ['payroll', 'interest', 'transfer'].includes(t.source);
    return h('tr', {},
      cell('Datum', formatDate(t.booked_at)),
      cell('Text', h('b', {}, t.title || t.category_name || '–'), t.note ? h('small', { class: 'subline' }, t.note) : null,
        t.tags.map((x) => tag(x)), SOURCES[t.source] ? tag(SOURCES[t.source]) : null),
      cell('Konto', t.budget_name), cell('Kategorie', t.category_name || '–'),
      cell('Betrag', signed(t.type, t.amount, t.currency)),
      cell('', h('div', { class: 'actions' },
        t.attachments || (open && can('transaction:update')) ? button(t.attachments ? `Belege (${t.attachments})` : 'Beleg', () => receiptsDialog(context, t)) : null,
        open && !locked && can('transaction:update') ? button('Bearbeiten', () => bookingDialog(context, accounts, t)) : null,
        open && !['payroll', 'transfer'].includes(t.source) && can('transaction:delete') ? button('Löschen', async () => {
          if (await confirmDialog('Buchung löschen', `„${t.title || t.category_name || 'Buchung'}“ über ${money(t.amount, t.currency)} wird mit Belegen gelöscht.`, 'Löschen')) {
            await run(context, () => api.del(`/transactions/${t.id}`), 'Buchung gelöscht');
          }
        }, 'danger') : null)));
  });

  view.replaceChildren(
    head('Transaktionen', `${data.total} ${data.total === 1 ? 'Buchung' : 'Buchungen'}${data.totals.map((s) => ` · Einnahmen ${money(s.income, s.currency)}, Ausgaben ${money(s.expense, s.currency)}`).join('')}`,
      can('transaction:export') ? button('CSV-Export', () => api.download(`/transactions/export.csv?${filter}`, 'transaktionen.csv').catch((err) => toast(err.message, true))) : null,
      can('transaction:create') ? button('Buchung anlegen', () => bookingDialog(context, accounts), 'main') : null),
    filterForm,
    h('div', { class: 'card glass' },
      rows.length ? table(['Datum', 'Text', 'Konto', 'Kategorie', 'Betrag', ''], rows) : h('p', {}, 'Keine Buchungen gefunden.'),
      data.total > PAGE ? h('div', { class: 'foot' },
        offset > 0 ? button('Zurück', () => go({ offset: String(Math.max(0, offset - PAGE)) })) : null,
        h('span', { class: 'muted' }, `${offset + 1}–${Math.min(offset + PAGE, data.total)} von ${data.total}`),
        offset + PAGE < data.total ? button('Weiter', () => go({ offset: String(offset + PAGE) })) : null) : null));
}

/* ---------- Daueraufträge ---------- */

const rhythm = (r) => {
  const [, word, many] = RHYTHMS.find(([v]) => v === (r.frequency === 'custom' ? 'daily' : r.frequency)) || [];
  return r.interval === 1 ? word : `alle ${r.interval} ${many}`;
};

async function ruleDialog(context, accounts, rule) {
  const open = writableAccounts(accounts);
  if (!open.length) return toast('Lege zuerst ein Konto an, auf dem du buchen darfst.', true);
  const people = !rule ? await api.get('/recurring/share-candidates').catch(() => []) : [];
  const name = input({ value: rule?.name || '', maxlength: 100 });
  const account = select(rule?.budget_id || open[0].id, open.map((a) => [a.id, `${a.name} (${a.currency})`]), { disabled: Boolean(rule) });
  const type = select(rule?.type || 'expense', [['expense', 'Ausgabe'], ['income', 'Einnahme']]);
  const amount = input({ inputmode: 'decimal', value: rule ? rule.amount.replace('.', ',') : '', placeholder: '0,00' });
  const category = h('select', {});
  const frequency = select(rule?.frequency === 'custom' ? 'daily' : rule?.frequency || 'monthly', RHYTHMS.map(([v, l]) => [v, l]));
  const interval = input({ type: 'number', min: 1, max: 3650, value: rule?.interval || 1 });
  const start = input({ type: 'date', value: rule?.start_date || today() });
  const end = input({ type: 'date', value: rule?.end_date || '' });
  const active = check('Aktiv', rule?.active ?? true);
  const share = select('', [['', 'Nicht teilen'], ...people.map((p) => [p.id, p.name])]);
  const shareField = field('Auch bei dieser Person buchen', share);
  const changed = () => {
    const found = accounts.find((a) => a.id === account.value);
    const before = category.value || rule?.category_id || '';
    category.replaceChildren(option('', 'Ohne Kategorie'), ...(found?.categories || []).map((c) => option(c.id, c.name)));
    category.value = found?.categories.some((c) => c.id === before) ? before : '';
    shareField.hidden = found?.type !== 'solo' || !people.length;
  };
  account.addEventListener('change', changed);
  changed();
  await form(context, rule ? 'Dauerauftrag bearbeiten' : 'Dauerauftrag anlegen', [
    field('Name', name), field('Konto', account), field('Art', type), field('Betrag', amount), field('Kategorie', category),
    field('Rhythmus', frequency), field('Abstand', interval), field('Beginn', start), field('Ende (optional)', end), active,
    rule ? null : shareField,
    h('p', { class: 'muted' }, 'Fälliges wird sofort gebucht, auch rückwirkend ab Beginn.'),
  ], () => {
    const body = {
      name: name.value, type: type.value, amount: amount.value, category_id: category.value || null, frequency: frequency.value,
      interval: Number(interval.value), start_date: start.value, end_date: end.value || null, active: active.querySelector('input').checked,
    };
    return rule ? api.patch(`/recurring/${rule.id}`, body)
      : api.post('/recurring', { ...body, budget_id: account.value, recipient_user_id: shareField.hidden ? null : share.value || null });
  }, rule ? 'Speichern' : 'Anlegen');
}

async function acceptDialog(context, accounts, rule) {
  const own = writableAccounts(accounts).filter((a) => a.type === 'solo' && a.currency === rule.currency);
  if (!own.length) return toast(`Du brauchst ein persönliches Konto in ${rule.currency}.`, true);
  const account = select(own[0].id, own.map((a) => [a.id, a.name]));
  await form(context, 'Dauerauftrag annehmen', [
    h('p', {}, `${rule.creator_name} möchte „${rule.name}“ (${money(rule.amount, rule.currency)}, ${rhythm(rule)}) auch bei dir buchen. Bisherige Ausführungen werden nachgetragen.`),
    field('Dein Konto', account),
  ], () => api.post(`/recurring/${rule.id}/accept`, { budget_id: account.value }), 'Annehmen');
}

export async function renderRecurring(context, view) {
  const { can } = context;
  const [rules, accounts] = await Promise.all([api.get('/recurring'), loadAccounts()]);
  const requests = rules.filter((r) => r.is_recipient && r.recipient_status === 'pending');
  const listed = rules.filter((r) => !requests.includes(r));
  const rows = listed.map((r) => {
    // Als Empfänger sieht man den Auftrag, ändern darf ihn nur, wer auf dem Konto buchen darf
    const open = r.level >= 3 && !r.archived;
    const asset = r.source === 'asset';
    return h('tr', {},
      cell('Name', h('b', {}, r.name), r.category_name ? h('small', { class: 'subline' }, r.category_name) : null,
        asset ? tag('Objektkosten – werden in Lite nicht gebucht', 'bad') : null,
        r.recipient_name ? tag(`${r.is_recipient ? `von ${r.creator_name}` : `mit ${r.recipient_name}`}: ${SHARE[r.recipient_status]}`) : null),
      cell('Konto', r.is_recipient && !r.level ? '–' : r.budget_name),
      cell('Betrag', signed(r.type, r.amount, r.currency)),
      cell('Rhythmus', rhythm(r), h('small', { class: 'subline' }, `seit ${formatDate(r.start_date)}${r.end_date ? ` bis ${formatDate(r.end_date)}` : ''}`)),
      cell('Nächste Buchung', asset ? '–' : r.active ? formatDate(r.next_run) : tag('Pausiert')),
      cell('', h('div', { class: 'actions' },
        open && !asset && can('recurring:update') ? [
          button('Bearbeiten', () => ruleDialog(context, accounts, r)),
          button(r.active ? 'Pausieren' : 'Fortsetzen', () => run(context, () => api.patch(`/recurring/${r.id}`, { active: !r.active }))),
          r.mine && ['pending', 'accepted'].includes(r.recipient_status) ? button('Teilen beenden', () => run(context, () => api.post(`/recurring/${r.id}/revoke-share`))) : null,
        ] : null,
        open && can('recurring:delete') ? button('Löschen', async () => {
          if (await confirmDialog('Dauerauftrag löschen', `„${r.name}“ bucht danach nichts mehr. Bisherige Buchungen bleiben.`, 'Löschen')) {
            await run(context, () => api.del(`/recurring/${r.id}`), 'Dauerauftrag gelöscht');
          }
        }, 'danger') : null)));
  });
  view.replaceChildren(
    head('Daueraufträge', 'Regelmäßige Einnahmen und Ausgaben', can('recurring:create') ? button('Dauerauftrag anlegen', () => ruleDialog(context, accounts), 'main') : null),
    ...(requests.length ? [h('section', { class: 'card glass' }, h('h2', {}, 'Zur Bestätigung'), h('div', { class: 'rows' }, requests.map((r) => h('div', {},
      h('div', {}, h('b', {}, r.name), h('small', {}, `${r.creator_name} · ${money(r.amount, r.currency)} · ${rhythm(r)}`)),
      h('div', { class: 'actions' }, button('Annehmen', () => acceptDialog(context, accounts, r), 'main'),
        button('Ablehnen', () => run(context, () => api.post(`/recurring/${r.id}/decline`))))))))] : []),
    h('div', { class: 'card glass' }, rows.length ? table(['Name', 'Konto', 'Betrag', 'Rhythmus', 'Nächste Buchung', ''], rows) : h('p', {}, 'Noch keine Daueraufträge.')));
}
