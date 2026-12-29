// Kleine Bausteine für die Oberfläche. Texte gehen immer als Textknoten ins DOM, nie als HTML:
// Namen und Beschreibungen stammen von Benutzern.

export function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (value === false || value === null || value === undefined) continue;
    if (key.startsWith('on')) el.addEventListener(key.slice(2), value);
    else if (key !== 'value') el.setAttribute(key, value === true ? '' : value);
  }
  el.append(...children.flat(Infinity).filter((c) => c !== null && c !== undefined && c !== false));
  // Erst jetzt: Eine Auswahlliste nimmt den Wert nur an, wenn ihre Einträge schon da sind
  if (props.value !== false && props.value !== null && props.value !== undefined) el.value = props.value;
  return el;
}

export function toast(message, bad = false) {
  const note = h('div', { class: bad ? 'toast bad' : 'toast', role: 'status' }, message);
  document.querySelector('#toasts').append(note);
  setTimeout(() => note.remove(), Math.max(4000, Math.min(12000, message.length * 60)));
}

export const button = (label, onclick, kind = '') => h('button', { type: 'button', class: `chip ${kind}`, onclick }, label);
export const tag = (text, kind = '') => h('span', { class: `tag ${kind}` }, text);
export const formatDate = (value) => (value ? String(value).slice(0, 10).split('-').reverse().join('.') : '–');
export const formatDateTime = (value) => (value ? new Date(value).toLocaleString('de-DE', { dateStyle: 'short', timeStyle: 'short' }) : '–');

// E-Mail-Adressen in der Administration verdeckt, per Knopf einblendbar (wie im großen Board)
function mask(email) {
  const [local = '', domain = ''] = email.split('@');
  const dot = domain.lastIndexOf('.');
  return `${local.slice(0, 1)}•••@${domain.slice(0, 1)}•••${dot > 0 ? domain.slice(dot) : ''}`;
}

export function hiddenMail(email) {
  const text = h('span', {}, mask(email));
  const toggle = h('button', {
    type: 'button', class: 'link', 'aria-pressed': 'false', 'aria-label': 'E-Mail einblenden',
    onclick: () => {
      const show = toggle.getAttribute('aria-pressed') !== 'true';
      text.textContent = show ? email : mask(email);
      toggle.textContent = show ? 'verbergen' : 'zeigen';
      toggle.setAttribute('aria-pressed', String(show));
      toggle.setAttribute('aria-label', show ? 'E-Mail ausblenden' : 'E-Mail einblenden');
    },
  }, 'zeigen');
  return h('span', { class: 'mail' }, text, ' ', toggle);
}

/* ---------- Seitenbausteine ---------- */

export const head = (title, text, ...actions) =>
  h('div', { class: 'head glass' }, h('div', {}, h('h1', {}, title), h('p', { class: 'muted' }, text)), h('div', { class: 'actions' }, actions));
export const table = (columns, rows) =>
  h('div', { class: 'scroll' }, h('table', {}, h('thead', {}, h('tr', {}, columns.map((c) => h('th', {}, c)))), h('tbody', {}, rows)));
// data-l beschriftet die Zelle, wenn die Tabelle auf dem Handy zu Karten wird
export const cell = (label, ...content) => h('td', { 'data-l': label }, content);

/** Führt eine Aktion aus, meldet Fehler und lädt die Seite neu. */
export async function run(context, action, done) {
  try {
    await action();
    if (done) toast(done);
  } catch (err) {
    toast(err.message, true);
  }
  await context.reload();
}

/* ---------- Dialoge ---------- */

export const closeDialogs = () => document.querySelectorAll('dialog').forEach((d) => d.remove());

/** Zeigt einen Dialog. `save` darf werfen: Die Meldung erscheint im Dialog. Liefert true nach dem Speichern. */
export function dialog({ title, content, submit = 'Speichern', save, wide = false }) {
  return new Promise((resolve) => {
    const error = h('p', { class: 'error', role: 'alert', hidden: true });
    let saved = false;
    const ok = submit && h('button', { type: 'submit', class: 'primary' }, submit);
    const form = h('form', { novalidate: true }, content, error,
      h('div', { class: 'foot' }, button(submit ? 'Abbrechen' : 'Schließen', () => box.close()), ok));
    const box = h('dialog', { class: wide ? 'wide' : '' }, h('h2', {}, title), form);
    form.addEventListener('submit', async (event) => {
      event.preventDefault();
      if (!save) return;
      ok.disabled = true;
      error.hidden = true;
      try {
        await save();
        saved = true;
        box.close();
      } catch (err) {
        error.textContent = err.message;
        error.hidden = false;
        ok.disabled = false;
      }
    });
    box.addEventListener('close', () => { box.remove(); resolve(saved); });
    document.body.append(box);
    box.showModal();
  });
}

export const confirmDialog = (title, text, label) =>
  dialog({ title, content: h('p', {}, text), submit: label, save: async () => {} });

export const field = (label, control) => h('label', {}, label, control);
export const check = (label, checked, props = {}) => h('label', { class: 'check' }, h('input', { type: 'checkbox', checked, ...props }), ' ', label);

/** Mehrfachauswahl; `value()` liefert die angehakten IDs. */
export function choices(legend, options, selected = []) {
  const boxes = options.map((o) => check(o.name, selected.includes(o.id), { value: o.id }));
  const element = h('fieldset', {}, h('legend', {}, legend), boxes.length ? h('div', { class: 'choices' }, boxes) : h('p', { class: 'muted' }, 'Noch keine vorhanden.'));
  return { element, value: () => [...element.querySelectorAll('input:checked')].map((i) => i.value) };
}
