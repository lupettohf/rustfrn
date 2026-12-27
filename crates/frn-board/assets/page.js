'use strict';
const $ = s => document.querySelector(s);
const main = $('main');
let texts = {}, state = {}, tab = '', timer = 0, noteTimer = 0;

/** The text in the chosen language; {0} stands for `x`. */
const tr = (t, x) => (texts[t] || t).replace('{0}', x);

/** Makes an element: h('p', {class: 'soft'}, 'text', child …). */
function h(name, attrs = {}, ...inside) {
  const e = document.createElement(name);
  for (const [k, v] of Object.entries(attrs)) {
    if (k.startsWith('on')) e.addEventListener(k.slice(2), v);
    else if (typeof v === 'boolean') e[k] = v;
    else if (v != null) e.setAttribute(k, v);
  }
  e.append(...inside.flat(Infinity).filter(c => c != null));
  return e;
}

function note(text, bad) {
  const n = $('#note');
  n.textContent = text;
  n.className = bad ? 'bad' : '';
  n.hidden = false;
  clearTimeout(noteTimer);
  noteTimer = setTimeout(() => { n.hidden = true; }, bad ? 8000 : 3500);
}

/** Calls the board. Fails with the error text and the field it is about. */
async function call(path, fields) {
  let r, body;
  try {
    r = await fetch('api/' + path, fields && { method: 'POST', headers: { 'X-FRN': '1' }, body: new URLSearchParams(fields) });
    body = await r.json();
  } catch {
    throw { text: tr('The board does not answer') };
  }
  if (r.status === 401 && state.user) refresh();
  if (!r.ok) throw { text: tr(body.error), field: body.field };
  return body;
}

/** Runs `f` for a button or form and shows what went wrong. */
const doing = f => async e => {
  e?.preventDefault();
  const b = e?.submitter || e?.currentTarget;
  if (b) b.disabled = true;
  try { await f(e); } catch (x) {
    if (!x.text) throw x;
    note(x.text, true);
  }
  if (b) b.disabled = false;
};
const button = (text, f, cls) => h('button', { type: 'button', class: cls, onclick: doing(f) }, tr(text));
const action = (name, more) => call('action', { name, ...more });

// ---- languages

const LANGS = { en: 'English', it: 'Italiano', de: 'Deutsch', fr: 'Français' };
async function language(l) {
  if (!LANGS[l]) l = 'en';
  try { texts = l === 'en' ? {} : await (await fetch(l + '.json')).json(); } catch { texts = {}; }
  document.documentElement.lang = l;
  $('#lang').value = l;
  $('#out').textContent = tr('Log out');
  $('#lang').ariaLabel = tr('Language');
}

// ---- status

const TABS = [['', 'Status'], ['settings', 'Settings'], ['board', 'Board']];
const parts = {};

/** Replaces the contents only when they differ, to keep focus and scrolling. */
function put(name, key, make) {
  const k = JSON.stringify(key);
  if (parts[name]?.key === k) return;
  if (parts[name]) { parts[name].key = k; parts[name].box.replaceChildren(...[make()].flat()); }
}
const part = (name, tag = 'section', attrs) => (parts[name] = { box: h(tag, attrs), key: '' }).box;

function time(s) {
  if (s < 60) return tr('{0} s', s);
  if (s < 3600) return tr('{0} min', Math.floor(s / 60));
  return s < 86400 ? tr('{0} h', Math.floor(s / 3600)) : tr('{0} d', Math.floor(s / 86400));
}

function showStatus() {
  main.replaceChildren(
    part('air', 'section', { class: 'air', 'aria-live': 'polite' }),
    part('room', 'div', { class: 'row' }),
    h('div', { class: 'cols' }, part('people'), part('calls'), part('info')),
  );
  status();
}

function status() {
  if (!parts.air?.box.isConnected) return;
  const s = state;
  const [cls, text] = s.radio_trouble ? ['warn', tr(s.radio_trouble)]
    : s.on_air ? ['tx', s.speaker ? tr('{0} is talking', s.speaker) : tr('Transmitting')]
      : s.carrier ? ['rx', tr(s.to_server ? 'The radio is heard in the room' : 'The radio receives')]
        : s.online ? ['', tr('Quiet')] : ['warn', tr(s.trouble || 'Connecting …')];
  parts.air.box.className = 'air ' + cls;
  put('air', [text, s.server, s.room, s.backup], () => [
    h('h1', {}, text),
    s.online ? h('p', { class: 'soft' }, `${s.room} · ${s.server}${s.backup ? ` (${tr('Backup server')})` : ''}`) : null,
    h('meter', { max: 100, value: 0, 'aria-label': tr('Level') }),
  ].filter(Boolean));
  parts.air.box.querySelector('meter').value = Math.min(100, Math.sqrt(s.level) * 10);
  put('room', [s.user, s.rooms, s.room, s.on_air], () => !s.user ? [] : [
    s.rooms.length ? h('select', { 'aria-label': tr('Room'), onchange: doing(async e => { await action('enter', { room: e.target.value }); }) },
      s.rooms.map(r => h('option', { selected: r === s.room }, r))) : null,
    button('Connect again', () => action('reconnect')),
    s.on_air ? button('Stop transmitting', () => action('quiet'), 'danger') : button('Send a test tone', () => action('test')),
  ].filter(Boolean));
  put('people', [s.people, s.count], () => [
    h('h2', {}, tr('In the room: {0}', s.count)),
    s.people.length ? h('ul', {}, s.people.map(([who, city]) => h('li', {}, h('span', {}, who), h('span', { class: 'soft' }, city)))) : null,
  ].filter(Boolean));
  put('calls', s.calls.map(c => [c.who, c.secs, time(c.ago)]), () => [
    h('h2', {}, tr('Last calls')),
    s.calls.length ? h('ul', {}, s.calls.map(c => h('li', {}, h('span', {}, c.radio ? tr('From the radio') : c.who || '–'),
      h('span', { class: 'soft num' }, `${time(c.secs)} · ${tr('{0} ago', time(c.ago))}`)))) : h('p', { class: 'soft' }, tr('None yet')),
  ]);
  const i = s.info;
  put('info', i && [i.board, i.band, i.wifi, i.signal, i.address, time(i.uptime), i.memory >> 10], () => i ? [
    h('h2', {}, tr('Board')),
    h('dl', {}, [
      ['Board version', i.board],
      ['Radio module', i.band ? i.band.toUpperCase() : tr('unknown')],
      ['Network', i.wifi ? `${i.wifi} (${i.signal} dBm)` : '–'],
      ['Address', i.address || '–'],
      ['Running for', time(i.uptime)],
      ['Free memory', `${i.memory >> 10} KB`],
      ['Program', i.version],
    ].map(([k, v]) => [h('dt', {}, tr(k)), h('dd', { class: 'num' }, v)])),
  ] : []);
}

// ---- settings

function control(f) {
  const id = { name: f.key };
  if (f.switch) return h('label', { class: 'check' }, tr(f.label), h('input', { ...id, type: 'checkbox', class: 'switch', checked: f.value === '1' }));
  let c;
  if (f.choice) c = h('select', id, f.choice.map(o => h('option', { value: o, selected: o === f.value }, tr(o))));
  else if (f.range) c = h('input', { ...id, type: 'number', min: f.range[0], max: f.range[1], value: f.value, required: true });
  else if ('set' in f) c = h('input', { ...id, type: 'password', maxlength: f.max, autocomplete: 'new-password', placeholder: f.set ? tr('unchanged') : null });
  else c = h('input', { ...id, value: f.value, maxlength: f.max, inputmode: f.decimal ? 'decimal' : null, list: /^wifi\d/.test(f.key) ? 'around' : null, autocapitalize: 'off', spellcheck: 'false' });
  return h('label', {}, tr(f.label), c);
}

async function showSettings() {
  const fields = await call('settings');
  if (tab !== 'settings') return;
  const groups = Map.groupBy ? Map.groupBy(fields, f => f.group) : fields.reduce((m, f) => m.set(f.group, [...m.get(f.group) || [], f]), new Map());
  const around = h('datalist', { id: 'around' });
  const search = button('Search for networks', async () => {
    const l = await call('scan');
    around.replaceChildren(...l.map(n => h('option', { value: n.name }, `${n.signal} dBm`)));
    note(l.length ? tr('Networks found: {0}', l.map(n => n.name).join(', ')) : tr('No network found'));
  });
  const save = async e => {
    const changed = {};
    for (const f of fields) {
      const c = e.target.elements[f.key];
      c.parentNode.classList.remove('bad');
      const v = f.switch ? (c.checked ? '1' : '0') : c.value;
      if ('set' in f ? v : v !== f.value) changed[f.key] = v;
    }
    try {
      const { restart } = await call('settings', changed);
      if (restart && confirm(tr('This needs a restart. Restart now?'))) return await restartNow();
      note(tr('Saved'));
      await showSettings();
    } catch (x) {
      const c = x.field && e.target.elements[x.field];
      if (c) { c.parentNode.classList.add('bad'); c.focus(); }
      throw x;
    }
  };
  main.replaceChildren(h('form', { onsubmit: doing(save) },
    [...groups].map(([g, l]) => h('section', {}, h('h2', {}, tr(g)), h('div', { class: l[0].key === 'wifi1' ? 'fields pairs' : 'fields' }, l.map(control)), l[0].key === 'wifi1' ? h('div', { class: 'row' }, search) : null)),
    around, h('div', { class: 'save' }, h('button', { class: 'main' }, tr('Save')))));
}

// ---- board

async function restartNow() {
  await call('restart', {});
  note(tr('The board restarts'));
}

function passwordForm(first) {
  const field = (name, label, auto) => h('label', {}, tr(label), h('input', { name, type: 'password', required: true, minlength: name === 'old' ? null : 8, maxlength: 200, autocomplete: auto }));
  return h('form', { class: 'small-form', onsubmit: doing(async e => {
    const f = e.target.elements;
    if (f.new.value !== f.again.value) throw { text: tr('The two passwords differ') };
    await call('password', { new: f.new.value, ...!first && { old: f.old.value } });
    note(tr('Saved'));
    if (first) location.hash = 'settings';
    e.target.reset();
    await refresh();
  }) }, first ? null : field('old', 'Old password', 'current-password'), field('new', 'New password', 'new-password'),
  field('again', 'Repeat the password', 'new-password'), h('div', {}, h('button', { class: 'main' }, tr('Set password'))));
}

function upload(file, bar) {
  return new Promise((ok, fail) => {
    const x = new XMLHttpRequest();
    x.open('POST', 'api/update');
    x.setRequestHeader('X-FRN', '1');
    x.upload.onprogress = e => { bar.value = e.loaded / e.total; };
    x.onerror = () => fail({ text: tr('The board does not answer') });
    x.onload = () => {
      if (x.status === 200) return ok();
      let t = 'The board does not answer';
      try { t = JSON.parse(x.response).error; } catch { /* keeps the text above */ }
      fail({ text: tr(t) });
    };
    x.send(file);
  });
}

function showBoard() {
  const bar = h('progress', { max: 1, value: 0, hidden: true, 'aria-label': tr('Progress') });
  main.replaceChildren(h('div', { class: 'cols' },
    h('section', {}, h('h2', {}, tr('Password')), passwordForm(false)),
    h('section', {}, h('h2', {}, tr('New program')), h('form', { class: 'small-form', onsubmit: doing(async e => {
      bar.hidden = false;
      try { await upload(e.target.elements.file.files[0], bar); } finally { bar.hidden = true; }
      note(tr('The board restarts'));
    }) }, h('label', {}, tr('File'), h('input', { type: 'file', name: 'file', accept: '.bin', required: true })), bar, h('div', {}, h('button', {}, tr('Install'))))),
    h('section', {}, h('h2', {}, tr('Restart')), h('div', { class: 'row' }, button('Restart', restartNow), button('Delete all settings', async () => {
      if (!confirm(tr('Delete all settings and the password?'))) return;
      await call('reset', {});
      note(tr('The board restarts'));
    }, 'danger'))),
  ));
}

// ---- frame

function showLogin() {
  main.replaceChildren(h('form', { class: 'small-form', onsubmit: doing(async e => {
    await call('login', { password: e.target.elements.password.value });
    $('#note').hidden = true;
    await refresh();
  }) }, h('label', {}, tr('Password'), h('input', { name: 'password', type: 'password', required: true, autocomplete: 'current-password', autofocus: true })),
  h('div', {}, h('button', { class: 'main' }, tr('Log in')))));
}

function showFirst() {
  main.replaceChildren(...state.nearby
    ? [h('h1', {}, tr('Choose a password for this page')), passwordForm(true)]
    : [h('p', {}, tr("Connect to the board's own Wi-Fi network to set it up"))]);
}

let shown = '';
async function show(force) {
  tab = location.hash.slice(1);
  if (!TABS.some(t => t[0] === tab) && !(tab === 'login' && !state.user)) tab = '';
  const see = 'online' in state;
  const view = state.first ? 'first' : state.user ? 'tab ' + tab : see && tab !== 'login' ? 'public' : 'login';
  $('nav').hidden = view === 'first' || view === 'login';
  $('#out').hidden = !state.user;
  $('nav').replaceChildren(...(state.user ? TABS : [['', 'Status'], ['login', 'Log in']])
    .map(([id, t]) => h('a', { href: '#' + id, 'aria-current': id === tab ? 'page' : null }, tr(t))));
  if (view === shown && !force) return;
  shown = view;
  const views = { first: showFirst, login: showLogin, public: showStatus, 'tab ': showStatus, 'tab settings': showSettings, 'tab board': showBoard };
  await views[view]();
}

async function refresh() {
  clearTimeout(timer);
  try {
    state = await call('state');
    $('#note').classList.contains('lost') && ($('#note').hidden = true);
    await show();
    status();
  } catch (x) {
    if (!x.text) throw x;
    note(x.text, true);
    $('#note').classList.add('lost');
  }
  timer = setTimeout(refresh, document.hidden ? 5000 : tab === '' && 'online' in state ? 700 : 3000);
}

$('#lang').append(...Object.entries(LANGS).map(([v, t]) => h('option', { value: v }, t)));
$('#lang').onchange = async e => {
  localStorage.setItem('lang', e.target.value);
  await language(e.target.value);
  await show(true);
};
$('#out').onclick = doing(async () => { await call('logout', {}); await refresh(); });
addEventListener('hashchange', doing(() => show()));
language(localStorage.getItem('lang') || navigator.language.slice(0, 2)).then(refresh);
