// Shared by the pages of server and client. Texts from the network only ever
// become text nodes, never markup.

// ---- languages

// English is in the code; the other languages are files that translate it.
const LANGUAGES = { en: 'English', it: 'Italiano', de: 'Deutsch', fr: 'Français' };
const stored = () => { try { return localStorage.getItem('frn-language'); } catch { return null; } };
export const lang = [stored(), ...navigator.languages.map((l) => l.slice(0, 2).toLowerCase())].find((l) => l in LANGUAGES) || 'en';
document.documentElement.lang = lang;
let texts = {};
if (lang !== 'en') {
  try { texts = await (await fetch(`${lang}.json`)).json(); } catch { /* then in English */ }
}

/** Translates; {0}, {1}… stand for the further arguments. */
export function tr(text, ...args) {
  return (texts[text] ?? text).replace(/\{(\d)\}/g, (_, i) => args[i]);
}

// Answers of the program come in English with the values filled in.
const patterns = Object.keys(texts).filter((k) => k.includes('{0}'))
  .map((k) => [new RegExp(`^${k.replace(/[.*+?^$()|[\]\\]/g, '\\$&').replace(/\{\d\}/g, '(.*)')}$`, 's'), k])
  .sort((a, b) => b[1].length - a[1].length);
export function message(text) {
  if (texts[text]) return texts[text];
  for (const [re, k] of patterns) {
    const m = re.exec(text);
    if (m) return tr(k, ...m.slice(1).map((v) => texts[v] ?? v));
  }
  return text;
}

// ---- drawing

export function h(tag, props, ...children) {
  const [name, ...classes] = tag.split('.');
  const e = document.createElement(name || 'div');
  if (classes.length) e.className = classes.join(' ');
  for (const [k, v] of Object.entries(props || {})) {
    if (v === undefined || v === null || v === false) continue;
    if (k.startsWith('on')) e[k] = v;
    else if (k === 'class') e.className = `${e.className} ${v}`.trim();
    else if (k === 'value' || k === 'checked') { e[k] = v; if (k === 'value') e.setAttribute('value', v); else if (v) e.setAttribute('checked', ''); }
    else e.setAttribute(k, v === true ? '' : v);
  }
  add(e, children);
  return e;
}
function add(e, list) {
  for (const c of list) {
    if (Array.isArray(c)) add(e, c);
    else if (c !== null && c !== undefined && c !== false) e.append(c);
  }
}

const SHAPES = {
  more: 'M5 12h.01M12 12h.01M19 12h.01',
  mute: 'M9 9v3a3 3 0 0 0 4.5 2.6M15 11V6a3 3 0 0 0-5.7-1.3M5 11a7 7 0 0 0 11 5.7M19 11a7 7 0 0 1-.6 2.8M12 18v3M4 4l16 16',
  lock: 'M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 7 0v3',
  menu: 'M4 7h16M4 12h16M4 17h16',
  gear: 'M4 7h9M17 7h3M4 17h3M11 17h9M15 4.5v5M9 14.5v5',
  key: 'M12 15a4 4 0 1 1-8 0 4 4 0 0 1 8 0zM11 12l8-8M16 7l3 3',
  list: 'M5 6h14M5 10h14M5 14h9M5 18h11',
  pulse: 'M3 12h4l2.5-6 4 12 2.5-6h5',
  out: 'M10 5H5v14h5M14 8l4 4-4 4M18 12H9',
  radio: 'M12 12v8M8 15a5.5 5.5 0 0 1 0-7M16 15a5.5 5.5 0 0 0 0-7M5.5 17.5a9 9 0 0 1 0-12M18.5 17.5a9 9 0 0 0 0-12',
  people: 'M9 11a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM3.5 19a5.5 5.5 0 0 1 11 0M16 5.3a3 3 0 0 1 0 5.4M17 14a5.5 5.5 0 0 1 3.5 5',
  plus: 'M12 5v14M5 12h14',
  globe: 'M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16zM4 12h16M12 4c-5 5-5 11 0 16M12 4c5 5 5 11 0 16',
  reset: 'M5 5v5h5M5.5 10a7 7 0 1 1-.5 4',
};
export function icon(name) {
  const NS = 'http://www.w3.org/2000/svg';
  const s = document.createElementNS(NS, 'svg');
  s.setAttribute('class', `i i-${name}`);
  s.setAttribute('viewBox', '0 0 24 24');
  s.setAttribute('aria-hidden', 'true');
  const p = document.createElementNS(NS, 'path');
  p.setAttribute('d', SHAPES[name]);
  s.append(p);
  return s;
}

// Changes `old` into `fresh` and keeps what is the same, so that focus,
// scrolling and half-written input survive the updates every second.
function morph(old, fresh) {
  if (old.nodeType !== fresh.nodeType || old.nodeName !== fresh.nodeName || old.getAttribute?.('data-key') !== fresh.getAttribute?.('data-key')) {
    old.replaceWith(fresh);
    return;
  }
  if (old.nodeType === Node.TEXT_NODE) {
    if (old.data !== fresh.data) old.data = fresh.data;
    return;
  }
  for (const a of [...old.attributes]) if (!fresh.hasAttribute(a.name) && a.name !== 'open') old.removeAttribute(a.name);
  for (const a of fresh.attributes) if (old.getAttribute(a.name) !== a.value) {
    old.setAttribute(a.name, a.value);
    if (a.name === 'value' && 'value' in old && old.nodeName !== 'PROGRESS') old.value = a.value;
  }
  for (const k of ['onclick', 'onsubmit', 'onchange', 'oninput']) old[k] = fresh[k];
  // One that was just clicked waits for the program, unless the page itself knows.
  if (old.type === 'checkbox' && (old !== document.activeElement || 'live' in old.dataset)) old.checked = fresh.checked;
  if (old.dataset.keep !== undefined) return;
  children(old, [...fresh.childNodes]);
}
function children(parent, fresh) {
  const old = [...parent.childNodes];
  fresh.forEach((f, i) => (i < old.length ? morph(old[i], f) : parent.append(f)));
  old.slice(fresh.length).forEach((o) => o.remove());
}
export function draw(root, ...nodes) {
  const box = document.createElement('div');
  add(box, nodes);
  children(root, [...box.childNodes]);
}

// ---- talking to the program

let signedOut = () => {};
export async function post(path, body) {
  let r;
  try {
    // Relative, so that the interface can live under any path of a proxy.
    r = await fetch(`api/${path}`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-Frn': '1' },
      body: JSON.stringify(body || {}),
      credentials: 'same-origin',
    });
  } catch {
    throw Object.assign(new Error(tr('The program does not answer.')), { offline: true });
  }
  const v = await r.json().catch(() => ({}));
  if (r.ok) return v;
  if (r.status === 401 && path !== 'login') signedOut();
  throw Object.assign(new Error(v.error ? message(v.error) : tr('Error {0}', r.status)), { status: r.status });
}
export const call = (method, args) => post(`call/${method}`, args);

let toastTimer;
export function toast(text, bad) {
  const t = document.getElementById('toast');
  t.textContent = text;
  t.className = bad ? 'show bad' : 'show';
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { t.className = bad ? 'bad' : ''; }, bad ? 7000 : 3000);
}

/** Does something and reports how it went. */
export async function act(what, done) {
  try {
    const r = await what();
    if (done) toast(done);
    refresh();
    return r ?? true;
  } catch (e) {
    toast(e.message, true);
    return undefined;
  }
}

// ---- words

export function span(s) {
  s = Math.max(0, Math.floor(s));
  const d = Math.floor(s / 86400), hours = Math.floor(s / 3600) % 24, m = Math.floor(s / 60) % 60;
  if (d) return `${d} ${tr('d')} ${hours} h`;
  if (hours) return tr('{0} h {1} min', hours, m);
  if (m) return tr('{0} min', m);
  return `${s} s`;
}
export const clock = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s) % 60).padStart(2, '0')}`;
export function when(unix) {
  const d = new Date(unix * 1000), today = new Date().toDateString() === d.toDateString();
  return d.toLocaleString(lang, today ? { timeStyle: 'short' } : { dateStyle: 'medium', timeStyle: 'short' });
}
/** `many` contains {0} for the number. */
export const count = (n, one, many) => (n === 1 ? tr(one) : tr(many, n));

// ---- parts of pages

export const describe = (c) => [c.city, c.country, c.band].filter(Boolean).join(', ');
const TYPES = ['Crosslink', tr('Gateway'), 'PC'];
/** Table cell with a client: who, from where, with what. */
export function client(c, more) {
  const state = ['', tr('not available'), tr('absent')][c.status];
  return h('td', null, h('div.call', null, c.callsign || tr('(no callsign)')), h('div.soft.small', null, describe(c)),
    h('div.soft.small', null, [c.description, TYPES[c.type] ?? 'PC', state].filter(Boolean).join(' · ')), more);
}

/** The strip that shows who is on the air. */
export function air({ kind, what, who, secs, limit, from }) {
  return h('section.air', { class: kind || 'idle', 'aria-label': tr('On the air') },
    h('div.what', null, what),
    h('div.what.from', null, from || ''),
    h('div.who', null, who),
    h('div.time.num', null, secs === undefined || secs === null ? '' : clock(secs)),
    kind && limit ? h('progress', { max: limit, value: Math.min(secs, limit), 'aria-label': tr('of at most {0}', clock(limit)) }) : null);
}

/** Heading of a column that disappears when there is little room. */
export const head = (cls, text) => h(`th.${cls}`, { scope: 'col' }, text);

export function table(heads, rows, empty) {
  if (!rows.length) return h('p.empty', null, empty);
  return h('div.scroll', null, h('table', null,
    h('thead', null, h('tr', null, heads.map((t) => (typeof t === 'string' ? h('th', { scope: 'col' }, t) : t)))),
    h('tbody', null, rows)));
}

export function messages(list, onsend, hint) {
  const send = async (ev) => {
    ev.preventDefault();
    const f = ev.target, text = f.elements.text.value.trim();
    if (text && await act(() => onsend(text))) f.reset();
  };
  return h('section.panel', { 'aria-label': tr('Messages') },
    h('div.bar', null, h('h2', null, tr('Messages'))),
    list.length
      ? h('ul.chat', { 'data-stick': '1' }, list.map((m) => h('li', null,
        h('span.call', null, m.from), m.private ? ' ' : null, m.private ? h('span.tag', null, tr('private')) : null,
        h('time', null, when(m.time)), '\n', m.text)))
      : h('p.empty', null, hint || tr('No messages yet.')),
    onsend ? h('form.say', { onsubmit: send },
      h('input', { name: 'text', maxlength: 400, 'aria-label': tr('Message to everybody'), placeholder: tr('Message to everybody'), autocomplete: 'off' }),
      h('button', { type: 'submit' }, tr('Send'))) : null);
}

let openMenu;
/** A button that opens a list of actions: [label, function, class]. */
export function menu(label, items) {
  const open = (ev) => {
    openMenu?.remove();
    const b = ev.currentTarget, m = h('div.menu', { popover: 'auto', role: 'menu' });
    m.append(...items.filter(Boolean).map(([t, f, c]) => h('button', { class: c, role: 'menuitem', onclick: () => { m.hidePopover(); f(); } }, t)));
    m.onkeydown = (e) => {
      const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
      if (!step) return;
      e.preventDefault();
      const all = [...m.children];
      all[(all.indexOf(document.activeElement) + step + all.length) % all.length].focus();
    };
    m.addEventListener('toggle', (e) => { if (e.newState === 'closed') { m.remove(); b.focus?.(); } });
    document.body.append(m);
    m.showPopover();
    const r = b.getBoundingClientRect();
    m.style.left = `${Math.max(8, Math.min(r.right - m.offsetWidth, innerWidth - m.offsetWidth - 8))}px`;
    m.style.top = `${r.bottom + m.offsetHeight + 8 > innerHeight ? Math.max(8, r.top - m.offsetHeight - 4) : r.bottom + 4}px`;
    m.firstChild?.focus();
    openMenu = m;
  };
  return h('button.plain', { type: 'button', 'aria-label': label, 'aria-haspopup': 'menu', onclick: open }, icon('more'));
}

/** Asks something in a dialog; `fields` get their values into `onok`. */
export function ask({ title, text, fields = [], ok, danger, onok }) {
  const d = document.getElementById('dialog');
  const error = h('p.error', { role: 'alert' });
  const form = h('form', {
    method: 'dialog',
    onsubmit: async (ev) => {
      ev.preventDefault();
      const v = Object.fromEntries(new FormData(form));
      const b = form.querySelector('button.main, button.danger');
      b.disabled = true;
      try {
        await onok(v);
        d.close();
        refresh();
      } catch (e) {
        error.textContent = e.message;
      }
      b.disabled = false;
    },
  },
  h('h2', null, title), text ? h('p.soft', null, text) : null, fields, error,
  h('div.row', null, h('button', { type: 'button', onclick: () => d.close() }, tr('Cancel')), h('button', { type: 'submit', class: danger ? 'danger' : 'main' }, ok)));
  d.replaceChildren(form);
  d.showModal();
}
export const field = (label, control) => h('label.field', null, h('span', null, label), control);
export const duration = () => field(tr('How long'), h('select', { name: 'secs' },
  [[900, '15 minutes'], [3600, '1 hour'], [86400, '1 day'], [604800, '1 week'], [0, 'Until lifted']].map(([v, t]) => h('option', { value: v }, tr(t)))));

// ---- settings

/**
 * An editor for described settings. Keeps what is typed until it is saved or
 * discarded; `load` and `save` talk to the program.
 */
export class Settings {
  constructor({ load, save, pickers, inherit }) {
    Object.assign(this, { load, save, pickers, inherit, changes: new Map(), data: null, live: false });
  }
  async open() {
    this.data = await this.load();
    for (const g of this.data.groups) {
      [g.title, g.about] = [tr(g.title), g.about && tr(g.about)];
      for (const s of g.settings) {
        [s.label, s.help, s.unit] = [tr(s.label), s.help && tr(s.help), s.unit && tr(s.unit)];
        s.options = s.options?.map(([v, t]) => [v, tr(t)]);
      }
    }
  }
  redraw() { render(); }
  id(s) { return `${s.section}.${s.key}`; }
  find_(id) { return this.data?.groups.flatMap((g) => g.settings).find((s) => this.id(s) === id); }
  /** What applies now, with the changes; `true` for a password that is set. */
  value(s) {
    const c = this.changes.get(this.id(s));
    return (c ? c.value : s.type === 'secret' ? s.set : s.value) ?? s.default;
  }
  set(s, value) {
    this.put(s, value);
    this.redraw();
    if (this.live) this.apply(true);
  }
  /** For several at once: does not show or save them yet. */
  put(s, value) {
    const v = value === '' ? null : value;
    if (v === (s.value ?? null) && s.type !== 'secret') this.changes.delete(this.id(s));
    else this.changes.set(this.id(s), { section: s.section, key: s.key, value: v, label: s.label, interrupts: s.interrupts });
  }
  control(s) {
    const c = this.changes.get(this.id(s));
    const now = c ? c.value : s.value;
    const common = { 'aria-label': s.label, disabled: s.locked, 'data-key': `${this.id(s)}.${this.round || 0}` };
    const change = (ev) => this.set(s, ev.target.value);
    if (s.type === 'bool' && s.default) {
      return h('input.switch', { ...common, type: 'checkbox', role: 'switch', checked: (now ?? s.default) === 'Yes', onchange: (ev) => this.set(s, ev.target.checked ? 'Yes' : 'No') });
    }
    if (s.type === 'bool' || s.type === 'choice') {
      const options = s.type === 'bool' ? [['Yes', tr('Yes')], ['No', tr('No')]] : s.options;
      const std = options.find(([v]) => v === s.default);
      const list = [...(std ? [] : [['', this.inherit || tr('Not set')]]), ...options];
      if (now && !list.some(([v]) => v === now)) list.push([now, now]);
      return h('select', { ...common, onchange: change }, list.map(([v, t]) => h('option', { value: v, selected: v === (now ?? s.default) }, t)));
    }
    if (s.type === 'secret') {
      return h('input', { ...common, type: 'password', autocomplete: 'new-password', placeholder: s.set ? tr('Set. Type to replace.') : tr('Not set'), onchange: change });
    }
    const picker = this.pickers?.[s.type]?.(s, now, common, this);
    if (picker) return picker;
    const number = s.type === 'number' || s.type === 'port';
    return h('input', { ...common, value: now ?? '', placeholder: s.default ? tr('Default: {0}', s.default) : s.key === 'OwnerEMail' ? '' : this.inherit || '', inputmode: number ? 'decimal' : null, onchange: change });
  }
  view() {
    if (!this.data) return h('p.soft', null, tr('Loading…'));
    const all = this.data.groups, f = (this.find || '').toLowerCase().trim();
    const hit = (g, s) => [s.label, s.help, s.key, g.title].some((t) => (t || '').toLowerCase().includes(f));
    const groups = all.map((g) => ({ ...g, settings: g.settings.filter((s) => hit(g, s)) })).filter((g) => g.settings.length);
    const anchor = (g) => `group-${groups.indexOf(g)}`;
    const jump = (g) => (ev) => { ev.preventDefault(); document.getElementById(anchor(g)).scrollIntoView({ behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' }); };
    return [
      h('div.settings', null,
        h('nav.index', { 'aria-label': tr('Groups of settings') },
          h('input', { type: 'search', placeholder: tr('Find a setting'), 'aria-label': tr('Find a setting'), oninput: (ev) => { this.find = ev.target.value; this.redraw(); } }),
          groups.map((g) => h('a', { href: '#', onclick: jump(g) }, g.title))),
        h('div.stack', null,
          groups.length ? null : h('p.soft', null, tr('No setting matches.')),
          groups.map((g) => h('section.panel.group', { id: anchor(g), 'data-key': g.title },
            h('div.pad', null, h('h2', null, g.title), g.about ? h('p.soft', null, g.about) : null),
            g.settings.map((s) => this.line(s)))),
          h('p.soft.small', null, tr('Saved in '), h('code', null, this.data.file), ''))),
      this.bar(),
    ];
  }
  /** `step`: as part of an assistant, with a text about what is missing. */
  line(s, step) {
    const changed = !step && this.changes.has(this.id(s));
    const reset = !step && s.set && !changed && !s.locked;
    return h('div.set', { class: changed ? 'changed' : null },
      h('div', null, h('div', null, s.label, s.locked ? [' ', icon('lock')] : null),
        s.help && !(s.type === 'wire' && this.pickers) ? h('div.soft.small', null, s.help) : null, step?.missing ? h('div.error.small', { role: 'alert' }, step.missing) : null),
      h('div.value', null, this.control(s), s.unit ? h('span.unit', null, s.unit) : null,
        reset ? h('button.plain', { type: 'button', title: tr('Back to the default'), 'aria-label': tr('{0}: back to the default', s.label), onclick: () => this.set(s, '') }, icon('reset')) : null));
  }
  bar() {
    const all = [...this.changes.values()];
    if (!all.length) return null;
    const stops = all.filter((c) => c.interrupts).map((c) => c.label);
    return h('div.save', { role: 'region', 'aria-label': tr('Unsaved changes') },
      h('div.grow', null, h('strong', null, count(all.length, '1 change', '{0} changes')),
        stops.length ? h('div.small', null, tr('Interrupts the service for a moment: {0}', `${[...new Set(stops)].slice(0, 4).join(', ')}${stops.length > 4 ? ' …' : ''}`)) : null),
      h('button', { type: 'button', onclick: () => { this.discard(); } }, tr('Discard')),
      h('button.main', { type: 'button', onclick: () => this.apply() }, tr('Save and apply')));
  }
  discard() { this.changes.clear(); this.round = (this.round || 0) + 1; this.redraw(); }
  async apply(quiet) {
    const list = [...this.changes.values()].map(({ section, key, value }) => ({ section, key, value }));
    if (!await act(() => this.save(list), quiet ? null : tr('Saved and applied'))) return false;
    // The controls are made anew; the keyboard stays where it was.
    const at = document.activeElement?.dataset?.key?.replace(/\d+$/, '');
    // What was typed in the meantime stays.
    for (const { section, key, value } of list) {
      const id = this.id({ section, key });
      if (this.changes.get(id)?.value === value) this.changes.delete(id);
    }
    this.round = (this.round || 0) + 1;
    await this.open().catch(() => {});
    this.redraw();
    if (at) document.querySelector(`[data-key^="${CSS.escape(at)}"]`)?.focus();
    return true;
  }
}

// ---- assistant for the first start

/**
 * Leads through some of the settings. A step has a `name` for the address, a
 * `title`, and as far as needed: `text`; `keys` of settings, or a function
 * that gives them; `needed` ones among them; `labels` that replace the usual
 * ones; `live` to save every change at once; `before` saving; `body(state)`;
 * `end(state)` for the buttons of the last step.
 */
export class Assistant {
  constructor({ steps, settings, poll }) {
    Object.assign(this, { steps, settings, more: poll, missing: false, sent: false });
  }
  page(parts) {
    const at = Math.max(0, this.steps.findIndex((s) => s.name === parts[1]));
    return {
      open: async () => {
        this.missing = this.sent;
        this.sent = false;
        this.settings.live = !!this.steps[at].live;
        await Promise.all([this.settings.open(), this.more?.(true)]);
      },
      poll: () => this.more?.(),
      view: (state) => this.view(state, at),
    };
  }
  list(what) { return (typeof what === 'function' ? what(this.value) : what || []).map((id) => this.settings.find_(id)); }
  value = (id) => { const s = this.settings.find_(id); return s && this.settings.value(s); };
  set(id, value) { this.settings.set(this.settings.find_(id), value); }
  async next(at) {
    const step = this.steps[at];
    this.missing = true;
    const first = this.list(step.needed).find((s) => !this.settings.value(s));
    if (first) {
      render();
      document.querySelector(`[data-key^="${CSS.escape(this.settings.id(first))}."]`)?.focus();
      return;
    }
    step.before?.(this);
    if (this.settings.changes.size && !await this.settings.apply(true)) return;
    location.hash = link('setup', this.steps[at + 1].name);
  }
  /** Ends the setup, or goes to the first step where something is missing. */
  finish(end) {
    const step = this.steps.find((s) => this.list(s.needed).some((n) => !this.settings.value(n)));
    if (!step) return act(end);
    this.sent = true;
    location.hash = link('setup', step.name);
  }
  view(state, at) {
    const step = this.steps[at], { settings } = this;
    if (!settings.data) return h('p.soft', null, tr('Loading…'));
    const needed = this.list(step.needed);
    const line = (s) => settings.line({ ...s, label: step.labels?.[settings.id(s)] || s.label },
      { missing: this.missing && needed.includes(s) && !settings.value(s) ? tr('This is needed.') : null });
    const name = (s, i) => [h('span.num', null, String(i + 1)), h('span', null, s.title)];
    const back = at ? h('a.button', { href: link('setup', this.steps[at - 1].name) }, tr('Back')) : null;
    return [
      h('div.head', null, h('h1', null, tr('Setup')), h('div.soft.steps-short', null, tr('Step {0} of {1}', at + 1, this.steps.length))),
      h('ol.steps', { 'aria-label': tr('Steps') }, this.steps.map((s, i) => h('li', { 'aria-current': i === at ? 'step' : null, class: i < at ? 'done' : null },
        i < at || (!state.setup && i !== at) ? h('a', { href: link('setup', s.name) }, name(s, i)) : h('span', null, name(s, i))))),
      h('form.stack.guide', { novalidate: true, onsubmit: (ev) => { ev.preventDefault(); if (!step.end) this.next(at); } },
        h('section.panel', { 'aria-label': step.title },
          h('div.pad.stack.lead', null, h('h2', null, step.title), step.text ? h('p.soft', null, step.text) : null),
          this.list(step.keys).map(line), step.body?.(state)),
        h('div.row', null, back, step.end ? step.end(state) : h('button.main', { type: 'submit' }, tr('Next')))),
    ];
  }
}
/** The way back into the assistant, for the head of the settings. */
export const assistantLink = () => h('a.button', { href: link('setup') }, tr('Setup assistant'));

// ---- access: password and REST API

let access, freshToken;
async function openAccess() { access = await post('access', {}); }
function changeAccess(args, done) {
  return act(async () => { access = await post('access', args); if (access.token) freshToken = access.token; }, done).then(render);
}
function accessPage() {
  if (!access) return h('p.soft', null, tr('Loading…'));
  const scopes = (list, prefix, chosen) => list.map((s) => h('label.check', null,
    h('input', { type: 'checkbox', name: `${prefix}${s}`, checked: chosen.includes(s), onchange: prefix === 'public-' ? (ev) => {
      const set = new Set(access.public);
      if (ev.target.checked) set.add(s); else set.delete(s);
      changeAccess({ public: [...set] }, tr('Saved'));
    } : null }), h('span', null, h('strong', null, s), ' ', h('span.soft', null, SCOPES[s]))));
  const create = (ev) => {
    ev.preventDefault();
    const f = new FormData(ev.target);
    const chosen = access.scopes.filter((s) => f.has(`scope-${s}`));
    changeAccess({ create: { name: f.get('name').trim(), scopes: chosen } });
  };
  const password = async (ev) => {
    ev.preventDefault();
    const f = ev.target, v = Object.fromEntries(new FormData(f));
    if (v.new !== v.again) return toast(tr('The two new passwords differ.'), true);
    if (await act(() => post('password', { old: v.old, new: v.new }), tr('Password changed. Other browsers are logged out.'))) f.reset();
  };
  // Browsers offer the clipboard only over HTTPS or on the same machine.
  const copy = async (ev) => {
    const code = ev.target.closest('.note').querySelector('code');
    try { await navigator.clipboard.writeText(freshToken); } catch {
      getSelection().selectAllChildren(code);
      if (!document.execCommand('copy')) return;
    }
    toast(tr('Copied'));
  };
  const input = (name, ac) => h('input', { type: 'password', name, required: true, autocomplete: ac, minlength: name === 'old' ? 1 : 10 });
  return [
    h('h1', null, tr('Password and API')),
    h('div.pair', null,
      h('div.stack', null,
        h('section.panel', null,
          h('div.bar', null, h('h2', null, 'REST API'),
            h('input.switch', { type: 'checkbox', role: 'switch', 'aria-label': 'REST API', checked: access.enabled, onchange: (ev) => changeAccess({ enabled: ev.target.checked }, ev.target.checked ? tr('REST API is on') : tr('REST API is off')) })),
          h('div.pad.stack', null,
            h('div', null, h('h3', null, tr('Open to everybody')), h('p.soft.small', null, tr('No token needed. Never includes e-mail or IP addresses.')), scopes(access.public_scopes, 'public-', access.public)))),
        freshToken ? h('div.note', null, h('div.grow', null, h('strong', null, tr('Copy this token now. It is not shown again.')), h('br'), h('code', null, freshToken)),
          h('button', { type: 'button', onclick: copy }, tr('Copy')),
          h('button', { type: 'button', onclick: () => { freshToken = null; render(); } }, tr('Done'))) : null,
        h('section.panel', null,
          h('div.bar', null, h('h2', null, tr('Tokens'))),
          table([tr('Name'), tr('Scopes'), ''], access.tokens.map((t) => h('tr', null, h('td.call', null, t.name), h('td', null, t.scopes.join(', ')),
            h('td', null, h('button.plain', { type: 'button', onclick: () => ask({ title: tr('Revoke {0}?', t.name), text: tr('Programs that use this token lose access at once.'), ok: tr('Revoke'), danger: true, onok: async () => { access = await post('access', { revoke: t.name }); render(); } }) }, tr('Revoke'))))), tr('No tokens.')),
          h('form.pad.stack', { onsubmit: create }, field(tr('Name of the new token'), h('input', { name: 'name', required: true, maxlength: 40, pattern: '[A-Za-z0-9_\\-]+', autocomplete: 'off', placeholder: 'status-page' })),
            h('div', null, scopes(access.scopes, 'scope-', [])), h('div', null, h('button.main', { type: 'submit' }, tr('Create token'))))),
        h('details.panel', null, h('summary', null, tr('All requests of the REST API')), h('p.pad.soft', null, h('code', null, 'Authorization: Bearer <token>')),
          table([tr('Request'), tr('Scope'), tr('What it does')], access.routes.map((r) => h('tr', null, h('td', null, h('code', null, `${r.method} ${r.path}`)), h('td', null, h('span.tag', { class: r.public ? 'warn' : null }, r.public ? tr('{0}, public', r.scope) : r.scope)), h('td.soft', null, tr(r.about)))), ''))),
      h('section.panel', null, h('div.bar', null, h('h2', null, tr('Password'))),
        h('form.pad.stack', { onsubmit: password }, h('p.soft', null, tr('At least 10 characters.')),
          field(tr('Current password'), input('old', 'current-password')), field(tr('New password'), input('new', 'new-password')), field(tr('New password again'), input('again', 'new-password')),
          h('div', null, h('button.main', { type: 'submit' }, tr('Change password')))))),
  ];
}
const SCOPES = {
  status: tr('uptime and rooms'), clients: tr('who is there'), chat: tr('read and send messages'),
  moderate: tr('mute, block, admins, e-mail and IP addresses'), control: tr('connections, log, reload'), settings: tr('read and change all settings'),
};

// ---- log

const log = { next: 0, lines: [], filter: '' };
async function readLog() {
  const after = log.next, r = await call('log', { after });
  // Another answer was faster.
  if (after !== log.next) return;
  if (r.next < log.next) log.lines = [];
  log.next = r.next;
  log.lines = [...log.lines, ...r.lines].slice(-1000);
}
function logPage() {
  const f = log.filter.toLowerCase();
  const kind = (l) => (/: (ERROR|FATAL)/.test(l) ? 'err' : /WARNING/.test(l) ? 'warning' : null);
  return [
    h('div.head', null, h('h1', null, tr('Log')), h('div', null, h('input', { type: 'search', placeholder: tr('Show only lines with…'), 'aria-label': tr('Show only lines with'), oninput: (ev) => { log.filter = ev.target.value; render(); } }))),
    h('div.panel', null, h('div.log', { 'data-stick': '1', tabindex: 0, role: 'log' }, log.lines.filter((l) => l.toLowerCase().includes(f)).map((l) => h('div', { class: kind(l) }, l)))),
  ];
}

// ---- frame: login, navigation, updates

const PAGES = { access: { open: openAccess, view: accessPage }, log: { poll: readLog, view: logPage, open: async () => { Object.assign(log, { next: 0, lines: [], filter: '' }); await readLog(); } } };
let app, state = null, page, signed = false, lost = false, sideOpen = false, timer;

export const where = () => location.hash.replace(/^#\/?/, '').split('/').map((p) => { try { return decodeURIComponent(p); } catch { return ''; } });
export const link = (...parts) => `#/${parts.map(encodeURIComponent).join('/')}`;

/**
 * `spec`: title, poll() for the state of the whole program, side(state) for
 * the navigation, page(parts) giving {open?, poll?, view(state)}.
 */
export function run(spec) {
  app = spec;
  signedOut = () => { signed = false; state = null; dispatchEvent(new Event('signedout')); render(); };
  addEventListener('hashchange', go);
  document.addEventListener('visibilitychange', () => { if (!document.hidden) refresh(); });
  refresh().then(go);
}

async function go() {
  sideOpen = false;
  if (!signed) return render();
  const parts = where();
  page = PAGES[parts[0]] || app.page(parts);
  render();
  scrollTo(0, 0);
  try { await page.open?.(); } catch (e) { if (signed) toast(e.message, true); }
  render();
}

export async function refresh() {
  clearTimeout(timer);
  try {
    const s = await app.poll();
    const first = !signed;
    [state, signed, lost] = [s, true, false];
    if (first && !page) page = PAGES[where()[0]] || app.page(where());
    await page?.poll?.();
  } catch (e) {
    if (e.offline) lost = true;
    else if (e.status !== 401 && signed) lost = false;
  }
  render();
  if (signed || lost) timer = setTimeout(refresh, document.hidden ? 15000 : 1000);
}

let failed = false;
function languages() {
  const change = (ev) => { try { localStorage.setItem('frn-language', ev.target.value); } catch { return; } location.reload(); };
  return h('label.lang', { title: tr('Language') }, icon('globe'), h('select', { 'aria-label': tr('Language'), onchange: change },
    Object.entries(LANGUAGES).map(([v, t]) => h('option', { value: v, lang: v, selected: v === lang }, t))));
}

function loginPage() {
  const go_ = async (ev) => {
    ev.preventDefault();
    const f = ev.target, b = f.querySelector('button'), e = f.querySelector('.error');
    b.disabled = true;
    e.textContent = '';
    try {
      await post('login', { password: f.elements.password.value });
      f.reset();
      await refresh();
      go();
    } catch (x) {
      failed = true;
      render();
      e.textContent = x.message;
      f.elements.password.select();
    }
    b.disabled = false;
  };
  return h('main.gate', { 'data-key': 'gate' }, h('form', { onsubmit: go_ },
    h('img', { src: 'icon.svg', alt: '' }), h('h1', null, app.title),
    field(tr('Password'), h('input', { type: 'password', name: 'password', required: true, autocomplete: 'current-password', autofocus: true })),
    h('p.error', { role: 'alert', 'data-keep': '1' }), h('button.main', { type: 'submit' }, tr('Log in')),
    failed ? h('p.soft.small', null, tr('The first password is in the file web-password.txt. The log names its folder.')) : null, languages()));
}

const seen = new WeakSet();
let lastTab;
export function render() {
  const root = document.getElementById('app');
  if (!signed) {
    draw(root, lost ? h('main.gate', { 'data-key': 'lost' }, h('p', { role: 'status' }, tr('{0} does not answer. Trying again…', app.title))) : loginPage());
    return;
  }
  const sticky = [...document.querySelectorAll('[data-stick]')].filter((e) => e.scrollHeight - e.scrollTop - e.clientHeight < 40);
  const at = where()[0];
  const item = (name, shape, text) => h('a', { href: link(name), 'aria-current': at === name ? 'page' : null }, icon(shape), h('span', null, text));
  draw(root, h('div.frame', { 'data-key': 'frame' },
    h('header.side', { class: sideOpen ? 'open' : null },
      h('div.brand', null, h('img', { src: 'icon.svg', alt: '' }), h('span', null, app.title),
        h('button.menubutton', { type: 'button', 'aria-expanded': String(sideOpen), onclick: () => { sideOpen = !sideOpen; render(); } }, icon('menu'), tr('Menu'))),
      app.side(state, at),
      h('nav.nav', { 'aria-label': tr('Program') }, item('settings', 'gear', tr('Settings')), item('access', 'key', tr('Password and API')), item('log', 'list', tr('Log')),
        h('a', { href: '#', onclick: (ev) => { ev.preventDefault(); post('logout').finally(() => signedOut()); } }, icon('out'), h('span', null, tr('Log out'))),
        languages())),
    h('main.page', { 'data-key': location.hash },
      lost ? h('p.note.bad', { role: 'status' }, tr('{0} does not answer. What you see may be out of date.', app.title)) : null,
      state.own_password === false && at !== 'access' && !state.setup ? h('p.note', null, tr('The first password is still in use.'), h('a', { href: link('access') }, tr('Set your own'))) : null,
      page ? page.view(state) : null)));
  const tab = document.querySelector('.tabs [aria-current]');
  if (tab && tab !== lastTab) tab.parentNode.scrollLeft = tab.offsetLeft - tab.parentNode.offsetLeft - 24;
  lastTab = tab;
  for (const e of document.querySelectorAll('[data-stick]')) {
    if (sticky.includes(e) || !seen.has(e)) e.scrollTop = e.scrollHeight;
    seen.add(e);
  }
}
