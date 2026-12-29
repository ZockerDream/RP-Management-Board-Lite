// Dashboard (API: /dashboard): Kennzahlen und Diagramme als Module, die sich verschieben, in der Breite ändern und
// ausblenden lassen. Die Anordnung hat das Format des großen Boards und gilt auf allen Geräten.
import { api } from './api.js';
import { bars, donut } from './charts.js';
import { button, formatDate, h, head, toast } from './dom.js';
import { bookingDialog, money, signed, today } from './finance.js';

const VIEWS = {
  day: { label: 'Tag', caption: 'am gewählten Tag', chart: 'letzte 14 Tage', count: 14 },
  week: { label: 'Woche', caption: 'in der gewählten Woche', chart: 'letzte 8 Wochen', count: 8 },
  month: { label: 'Monat', caption: 'im gewählten Monat', chart: 'letzte 6 Monate', count: 6 },
};
const MODULES = {
  kpis: { title: 'Kennzahlen', spans: [6, 12] },
  cashflow: { title: 'Cashflow', spans: [4, 6, 8, 12] },
  categories: { title: 'Ausgaben nach Kategorie', spans: [4, 6, 8, 12] },
  forecast: { title: 'Prognose', spans: [4, 6, 8, 12] },
  accounts: { title: 'Konten', spans: [4, 6, 8, 12] },
  transactions: { title: 'Letzte Buchungen', spans: [4, 6, 8, 12] },
};
const STANDARD = [['kpis', 12], ['cashflow', 8], ['categories', 4], ['forecast', 8], ['accounts', 4], ['transactions', 12]];
const SPANS = { 4: 'Schmal', 6: 'Halb', 8: 'Breit', 12: 'Ganze Breite' };
const MONTHS = ['Januar', 'Februar', 'März', 'April', 'Mai', 'Juni', 'Juli', 'August', 'September', 'Oktober', 'November', 'Dezember'];

// Bleibt beim Neuladen der Seite erhalten; Start ist „Solo“, also nur die eigenen Konten
const state = { scope: 'solo', range: 0, currency: '', editing: false, view: 'month' };
try { state.view = VIEWS[localStorage.getItem('bm-dashboard-view')] ? localStorage.getItem('bm-dashboard-view') : 'month'; } catch { /* privater Modus */ }

const iso = (date) => date.toLocaleDateString('sv-SE');
function period(mode, offset, weekStart) {
  const now = new Date();
  const [y, m, d] = [now.getFullYear(), now.getMonth(), now.getDate()];
  if (mode === 'month') return { from: iso(new Date(y, m + offset, 1)), to: iso(new Date(y, m + offset + 1, 0)) };
  if (mode === 'day') return { from: iso(new Date(y, m, d + offset)), to: iso(new Date(y, m, d + offset)) };
  const first = d - ((now.getDay() - weekStart + 7) % 7) + 7 * offset;
  return { from: iso(new Date(y, m, first)), to: iso(new Date(y, m, first + 6)) };
}
function periodName(mode, index, weekStart) {
  const { from, to } = period(mode, -index, weekStart);
  const date = new Date(`${from}T00:00:00`);
  if (mode === 'month') return `${MONTHS[date.getMonth()]} ${date.getFullYear()}`;
  if (mode === 'week') return ['Diese Woche', 'Letzte Woche'][index] || `${formatDate(from).slice(0, 6)} – ${formatDate(to).slice(0, 6)}`;
  return ['Heute', 'Gestern'][index] || formatDate(from);
}

/** Gespeicherte Anordnung auf die hier gebauten Module abbilden; neue kommen ans Ende. */
function layout(saved) {
  const standard = Object.fromEntries(STANDARD);
  const order = (saved?.order || STANDARD.map(([id]) => id)).filter((id) => MODULES[id]);
  const hidden = (saved?.hidden || []).filter((id) => MODULES[id]);
  for (const [id] of STANDARD) if (!order.includes(id) && !hidden.includes(id)) order.push(id);
  return { order, hidden, span: (id) => (MODULES[id].spans.includes(saved?.spans?.[id]) ? saved.spans[id] : standard[id]) };
}

/** Module, die Lite noch nicht kennt, behalten ihren Platz in der gespeicherten Anordnung. */
function merged(saved, order, hidden, spans) {
  const queue = [...order];
  const kept = (saved?.order || []).map((id) => (MODULES[id] ? queue.shift() : id)).filter(Boolean);
  return {
    order: [...kept, ...queue],
    hidden: [...(saved?.hidden || []).filter((id) => !MODULES[id]), ...hidden],
    spans: { ...saved?.spans, ...spans },
  };
}

export async function render(context, view) {
  const weekStart = context.me.week_start === 0 ? 0 : 1;
  let latest = 0;
  let data = {};
  let dragged = null;
  const body = h('div', { class: 'dash-grid' });
  const tray = h('div', {});
  const controls = h('div', { class: 'actions' });

  const current = () => {
    const { order, hidden, span } = layout(context.me.dashboard);
    return { order, hidden, spans: Object.fromEntries([...order, ...hidden].map((id) => [id, span(id)])) };
  };
  async function save(next) {
    const before = context.me.dashboard;
    context.me.dashboard = next && merged(before, next.order, next.hidden, next.spans);
    paint();
    load();
    try {
      await api.put('/me/dashboard', { dashboard: context.me.dashboard });
    } catch (err) {
      context.me.dashboard = before;
      paint();
      toast(err.message, true);
    }
  }
  const move = (id, target, after) => {
    const next = current();
    const order = next.order.filter((x) => x !== id);
    const index = order.indexOf(target);
    if (index < 0) return;
    order.splice(index + (after ? 1 : 0), 0, id);
    save({ ...next, order });
  };

  const card = (title, link, ...content) => h('div', { class: 'card glass' },
    h('div', { class: 'title' }, h('h2', {}, title), link ? h('a', { href: link }, 'Alle anzeigen') : null), content);
  const empty = (text) => h('p', { class: 'muted' }, text);
  const cash = (value, short) => money(value, data.currency, short);

  const BODY = {
    kpis() {
      const k = data.kpis;
      const income = Number(k.income), expense = Number(k.expense);
      const rate = income > 0 ? Math.round((income - expense) / income * 100) : 0;
      const kpi = (label, value, note) => h('div', { class: 'card glass kpi' }, h('span', { class: 'muted' }, label), h('b', {}, value), h('small', { class: 'muted' }, note));
      return h('div', { class: 'kpis' },
        kpi('Gesamtsaldo', cash(k.saldo), 'alle Buchungen bis heute'),
        kpi('Einnahmen', cash(income), VIEWS[state.view].caption),
        kpi('Ausgaben', cash(expense), VIEWS[state.view].caption),
        kpi('Sparquote', `${rate} %`, `${cash(income - expense)} Überschuss`));
    },
    cashflow: () => card(`Cashflow · ${VIEWS[state.view].chart}`, null, bars(data.cashflow.map((r) => ({
      label: state.view === 'month' ? MONTHS[Number(r.bucket.slice(5, 7)) - 1].slice(0, 3) : formatDate(r.bucket).slice(0, 6),
      income: Number(r.income), expense: Number(r.expense),
    })), cash)),
    categories: () => card('Ausgaben nach Kategorie', null, data.categories.length
      ? donut(data.categories.map((c) => ({ name: c.name, color: c.color, value: Number(c.total) })), cash)
      : empty('Keine Ausgaben in diesem Zeitraum.')),
    forecast() {
      const rows = [['booked', 'Gebucht'], ['planned', 'Vorausdatiert'], ['recurring', 'Daueraufträge'], ['estimate', 'Schätzung']];
      const week = (w, label) => h('div', {},
        h('h3', {}, label, ' ', h('small', { class: 'muted' }, `${formatDate(w.start).slice(0, 6)} – ${formatDate(w.end).slice(0, 6)}`)),
        h('table', { class: 'numbers' }, h('tbody', {},
          h('tr', {}, h('th', {}, ''), h('th', {}, 'Einnahmen'), h('th', {}, 'Ausgaben')),
          rows.filter(([key]) => Number(w.income[key]) || Number(w.expense[key]))
            .map(([key, name]) => h('tr', {}, h('td', {}, name), h('td', {}, cash(w.income[key])), h('td', {}, cash(w.expense[key])))),
          h('tr', {}, h('td', {}, h('b', {}, 'Erwartet')), h('td', {}, h('b', { class: 'in' }, cash(w.income.total))), h('td', {}, h('b', { class: 'out' }, cash(w.expense.total)))))),
        h('p', {}, 'Überschuss ', h('b', { class: Number(w.balance) < 0 ? 'out' : 'in' }, cash(w.balance))));
      const { weeks, history_weeks: history } = data.forecast;
      return card('Prognose', null, h('div', { class: 'weeks' }, week(weeks[0], 'Diese Woche'), week(weeks[1], 'Nächste Woche')),
        empty(history
          ? `Schätzung: Schnitt pro Tag aus ${history === 1 ? 'der letzten Woche' : `den letzten ${history} Wochen`} ohne Daueraufträge, für die restlichen Tage.`
          : 'Für eine Schätzung fehlt noch eine abgeschlossene Woche mit Buchungen.'));
    },
    accounts: () => card('Konten', '#/budgets', data.accounts.length
      ? h('div', { class: 'rows' }, data.accounts.slice(0, 8).map((a) => h('div', {},
        h('div', {}, h('b', {}, a.name), h('small', {}, `${a.type === 'solo' ? 'Persönlich' : a.team_name}${a.interest_rate ? ' · mit Zinsen' : ''}`)),
        h('b', { class: Number(a.balance) < 0 ? 'out' : '' }, money(a.balance, a.currency)))))
      : empty('Noch keine Konten.')),
    transactions: () => card('Letzte Buchungen', context.can('transaction:read') ? '#/transactions' : null, data.transactions.length
      ? h('div', { class: 'rows' }, data.transactions.map((t) => h('div', {},
        h('div', {}, h('b', {}, t.title || t.category_name || '–'), h('small', {}, `${t.budget_name} · ${t.category_name || 'ohne Kategorie'} · ${formatDate(t.booked_at)}`)),
        signed(t.type, t.amount, data.currency))))
      : empty('Noch keine Buchungen.')),
  };

  const tools = (id, span, index, count) => h('div', { class: 'tools', role: 'group', 'aria-label': `${MODULES[id].title} anpassen` },
    h('b', {}, MODULES[id].title),
    h('button', { type: 'button', class: 'chip', disabled: index === 0, 'aria-label': `${MODULES[id].title} nach vorn`, onclick: () => move(id, current().order[index - 1], false) }, '‹'),
    h('button', { type: 'button', class: 'chip', disabled: index === count - 1, 'aria-label': `${MODULES[id].title} nach hinten`, onclick: () => move(id, current().order[index + 1], true) }, '›'),
    h('select', {
      value: span, 'aria-label': `Breite von ${MODULES[id].title}`,
      onchange: (e) => { const next = current(); save({ ...next, spans: { ...next.spans, [id]: Number(e.target.value) } }); },
    }, MODULES[id].spans.map((s) => h('option', { value: s }, SPANS[s]))),
    button('Ausblenden', () => { const next = current(); save({ ...next, order: next.order.filter((x) => x !== id), hidden: [...next.hidden, id] }); }));

  function paint() {
    const { order, hidden, span } = layout(context.me.dashboard);
    tray.replaceChildren();
    if (state.editing) {
      tray.append(h('div', { class: 'card glass' },
        h('p', {}, 'Module ziehen oder mit den Pfeilen verschieben, Breite wählen, ausblenden. Wird sofort gespeichert.'),
        h('div', { class: 'actions' },
          hidden.map((id) => button(`+ ${MODULES[id].title}`, () => { const next = current(); save({ ...next, order: [...next.order, id], hidden: next.hidden.filter((x) => x !== id) }); })),
          button('Standard wiederherstellen', () => save(null)))));
    }
    body.classList.toggle('editing', state.editing);
    body.replaceChildren(...order.map((id, index) => {
      const section = h('section', { class: 'dash-mod', 'data-mod': id, 'data-span': span(id), draggable: state.editing ? 'true' : false, 'aria-label': MODULES[id].title },
        state.editing ? tools(id, span(id), index, order.length) : null, data[id] ? BODY[id]() : h('p', { class: 'card glass muted' }, 'Wird geladen …'));
      return section;
    }));
    if (!order.length) body.append(h('p', { class: 'card glass' }, 'Alle Module sind ausgeblendet. Unter „Anpassen“ kannst du sie wieder hinzufügen.'));
  }

  async function load() {
    const request = ++latest;
    const span = period(state.view, state.range, weekStart);
    const query = new URLSearchParams({
      scope: state.scope, view: state.view, from: span.from, to: span.to > today() ? today() : span.to,
      modules: layout(context.me.dashboard).order.join(','), currency: state.currency,
    });
    try {
      const next = await api.get(`/dashboard?${query}`);
      // Ein schneller Wechsel darf nicht von einer älteren Antwort überschrieben werden
      if (request !== latest) return;
      data = next;
      drawControls();
      paint();
    } catch (err) {
      toast(err.message, true);
    }
  }

  const segments = (name, options, value, pick) => h('div', { class: 'seg', role: 'group', 'aria-label': name },
    options.map(([key, text]) => h('button', { type: 'button', class: key === value ? 'on' : '', 'aria-pressed': String(key === value), onclick: () => pick(key) }, text)));

  function drawControls() {
    const change = (changes) => { Object.assign(state, changes); drawControls(); load(); };
    controls.replaceChildren(...[
      segments('Konten', [['solo', 'Solo'], ['shared', 'Organisation'], ['all', 'Gesamt']], state.scope, (scope) => change({ scope })),
      segments('Zeitraum', Object.entries(VIEWS).map(([k, v]) => [k, v.label]), state.view, (mode) => {
        try { localStorage.setItem('bm-dashboard-view', mode); } catch { /* nur Komfort */ }
        change({ view: mode, range: 0 });
      }),
      h('select', { value: state.range, 'aria-label': 'Gewählter Zeitraum', onchange: (e) => change({ range: Number(e.target.value) }) },
        Array.from({ length: state.view === 'month' ? 6 : VIEWS[state.view].count }, (_, i) => h('option', { value: -i }, periodName(state.view, i, weekStart)))),
      data.currencies?.length > 1 ? h('select', { value: data.currency, 'aria-label': 'Währung', onchange: (e) => change({ currency: e.target.value }) },
        data.currencies.map((c) => h('option', { value: c }, c))) : null,
      button(state.editing ? 'Fertig' : 'Anpassen', () => { state.editing = !state.editing; drawControls(); paint(); }),
      context.can('transaction:create') ? button('Buchung', async () => bookingDialog({ ...context, reload: load }, await api.get('/budgets')), 'main') : null,
    ].filter(Boolean));
  }

  // Ziehen und Ablegen im Bearbeitungsmodus; ohne Maus helfen die Pfeile
  const marks = () => body.querySelectorAll('.dash-mod').forEach((n) => n.classList.remove('drop-before', 'drop-after'));
  const target = (e) => (state.editing && dragged ? e.target.closest?.('.dash-mod') : null);
  body.addEventListener('dragstart', (e) => {
    const section = e.target.closest?.('.dash-mod');
    if (!state.editing || !section) return;
    dragged = section.dataset.mod;
    e.dataTransfer.effectAllowed = 'move';
    e.dataTransfer.setData('text/plain', dragged);
  });
  body.addEventListener('dragover', (e) => {
    const section = target(e);
    if (!section) return;
    e.preventDefault();
    marks();
    const box = section.getBoundingClientRect();
    if (section.dataset.mod !== dragged) section.classList.add(e.clientX > box.left + box.width / 2 ? 'drop-after' : 'drop-before');
  });
  body.addEventListener('drop', (e) => {
    const section = target(e);
    if (!section) return;
    e.preventDefault();
    const after = section.classList.contains('drop-after');
    if (section.dataset.mod !== dragged) move(dragged, section.dataset.mod, after);
    dragged = null;
  });
  body.addEventListener('dragend', () => { dragged = null; marks(); });

  view.replaceChildren(head(`Hallo ${context.me.name}`, 'Dein Überblick', controls), tray, body);
  drawControls();
  paint();
  await load();
}
