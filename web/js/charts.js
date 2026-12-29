// Kleine Diagramme als SVG. Farben und Größen stehen in Attributen und Klassen: `style` verbietet die CSP.
import { h } from './dom.js';

function svg(tag, attributes = {}, ...children) {
  const el = document.createElementNS('http://www.w3.org/2000/svg', tag);
  for (const [key, value] of Object.entries(attributes)) el.setAttribute(key, value);
  el.append(...children.flat().filter((c) => c !== null && c !== undefined));
  return el;
}
const label = (text, attributes) => svg('text', { class: 'axis', ...attributes }, text);
const hint = (text) => svg('title', {}, text);

// Achse in ganzen Vierteln
function niceMax(value) {
  if (!(value > 0)) return 4;
  const raw = value / 4;
  const magnitude = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 2.5, 5, 7.5, 10].find((s) => s * magnitude >= raw) * magnitude;
  return Math.max(1, Math.ceil(step)) * 4;
}

/** Einnahmen und Ausgaben als Balkenpaare. `rows`: [{ label, income, expense }] */
export function bars(rows, format) {
  // Am Handy schmaler zeichnen, sonst schrumpft die Schrift mit dem Bild
  const narrow = window.matchMedia('(max-width: 600px)').matches;
  const width = narrow ? 340 : 640, height = 240, left = 74, bottom = 26, top = 10;
  const max = niceMax(Math.max(0, ...rows.flatMap((r) => [r.income, r.expense])));
  const y = (value) => top + (height - top - bottom) * (1 - value / max);
  const slot = (width - left) / rows.length;
  const bar = Math.min(18, slot / 3);
  const every = Math.ceil(rows.length / (narrow ? 6 : 8));
  const one = (x, value, kind, text) => svg('rect', { class: kind, x, y: y(value), width: bar, height: Math.max(0, y(0) - y(value)), rx: 3 }, hint(text));
  return h('figure', { class: 'chart' },
    svg('svg', { viewBox: `0 0 ${width} ${height}`, role: 'img', 'aria-label': rows.map((r) => `${r.label}: Einnahmen ${format(r.income)}, Ausgaben ${format(r.expense)}`).join('; ') },
      [0, 1, 2, 3, 4].map((i) => [
        svg('line', { class: 'gridline', x1: left, x2: width, y1: y(max / 4 * i), y2: y(max / 4 * i) }),
        label(format(max / 4 * i, true), { x: left - 8, y: y(max / 4 * i) + 4, 'text-anchor': 'end' }),
      ]).flat(),
      rows.map((r, i) => {
        const x = left + i * slot + slot / 2;
        return svg('g', {},
          one(x - bar - 1, r.income, 'in', `${r.label}: Einnahmen ${format(r.income)}`),
          one(x + 1, r.expense, 'out', `${r.label}: Ausgaben ${format(r.expense)}`),
          (rows.length - 1 - i) % every ? null : label(r.label, { x, y: height - 8, 'text-anchor': 'middle' }));
      })),
    h('figcaption', { class: 'legend' }, h('span', { class: 'in' }, 'Einnahmen'), h('span', { class: 'out' }, 'Ausgaben')));
}

export const dot = (color) => {
  const el = svg('svg', { class: 'dot', viewBox: '0 0 10 10', 'aria-hidden': 'true' },
    svg('circle', { cx: 5, cy: 5, r: 5, fill: /^#[0-9a-f]{6}$/i.test(color || '') ? color : '#94a3b8' }));
  return el;
};

/** Ring mit Legende. `items`: [{ name, color, value }] */
export function donut(items, format) {
  const total = items.reduce((sum, i) => sum + i.value, 0);
  const radius = 70, around = 2 * Math.PI * radius;
  let used = 0;
  const parts = items.map((item) => {
    const length = item.value / total * around;
    const part = svg('circle', {
      cx: 90, cy: 90, r: radius, fill: 'none', stroke: /^#[0-9a-f]{6}$/i.test(item.color) ? item.color : '#94a3b8',
      'stroke-width': 20, 'stroke-dasharray': `${Math.max(length - 2, 0.5)} ${around}`, 'stroke-dashoffset': -used, transform: 'rotate(-90 90 90)',
    }, hint(`${item.name}: ${format(item.value)}`));
    used += length;
    return part;
  });
  return h('div', { class: 'donut' },
    svg('svg', { viewBox: '0 0 180 180', role: 'img', 'aria-label': `Ausgaben zusammen ${format(total)}` }, parts,
      svg('text', { class: 'sum', x: 90, y: 95, 'text-anchor': 'middle' }, format(total, true))),
    h('ul', {}, items.map((item) => h('li', {}, dot(item.color), h('span', {}, item.name), h('b', {}, `${Math.round(item.value / total * 100)} %`)))));
}
