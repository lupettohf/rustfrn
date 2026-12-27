import { h, icon, call, act, ask, field, duration, menu, table, messages, air, run, link, span, when, count, Settings, render, toast } from './ui.js';

let data; // the room that is open
const editors = new Map(); // one editor per room, so that changes survive a look elsewhere
const quietSince = new Map();

const describe = (c) => [c.city, c.country, c.band].filter(Boolean).join(', ');
const TYPES = ['Crosslink', 'Gateway', 'PC'];

// ---- navigation

function side(s, at) {
  const here = at === 'room' || at === '' ? (data?.name ?? null) : null;
  return h('nav.nav', { 'aria-label': 'Rooms' }, h('h2', null, 'Rooms'),
    s.rooms.map((r) => h('a', { href: link('room', r.name), 'aria-current': here === r.name ? 'page' : null },
      h('i.lamp', { class: r.speaker ? 'rx' : null, role: 'img', 'aria-label': r.speaker ? 'somebody is talking' : 'quiet' }), h('span', null, r.name),
      h('span.num.soft', { 'aria-label': count(r.clients, 'client', 'clients') }, String(r.clients)))),
    h('a', { href: '#', onclick: (ev) => { ev.preventDefault(); newRoom(); } }, icon('plus'), h('span', null, 'New room')),
    h('a', { href: link('server'), 'aria-current': at === 'server' ? 'page' : null }, icon('pulse'), h('span', null, 'Server status'),
      s.managers.some((m) => !m.up) ? h('i.lamp.warn', { title: 'A system manager is not connected' }) : null));
}

function newRoom() {
  ask({
    title: 'New room', ok: 'Create room',
    fields: [field('Name', h('input', { name: 'room', required: true, maxlength: 32, autocomplete: 'off' })),
      field('Owners (optional)', h('input', { name: 'owners', placeholder: 'E-mail addresses, separated by commas', autocomplete: 'off' }))],
    onok: async (v) => {
      const room = v.room.trim();
      await call('save_room', { room, create: true, changes: [{ key: 'OwnerEMail', value: v.owners }] });
      location.hash = link('room', room);
    },
  });
}

// ---- a room

const TABS = [['', 'Clients'], ['sanctions', 'Mutes and blocks'], ['access', 'Admins and access'], ['settings', 'Room settings']];

function roomPage(parts, s) {
  const name = parts[1] ?? s?.rooms[0]?.name;
  const tab = parts[2] || '';
  const load = async () => { data = await call('room', { room: name }); };
  const editor = () => {
    if (!editors.has(name)) editors.set(name, new Settings({ inherit: 'As set for the server', load: () => call('room_settings', { room: name }), save: (changes) => call('save_room', { room: name, create: false, changes }) }));
    return editors.get(name);
  };
  return {
    open: async () => { data = undefined; await load(); if (tab === 'settings') await editor().open(); },
    poll: load,
    view: (state) => {
      if (!data || data.name !== name) return h('p.soft', null, 'Loading…');
      const r = state.rooms.find((x) => x.name === name);
      if (!r) return h('p', null, 'This room no longer exists.');
      return [
        h('div.head', null, h('h1', null, name), h('div.soft', null, [
          r.max < 1000 ? `${r.clients} of at most ${r.max} clients` : count(r.clients, 'client', 'clients'), r.hidden && 'hidden', r.mode !== 'STANDALONE' && `manager: ${r.mode.toLowerCase()}`,
        ].filter(Boolean).join(' · '))),
        onAir(r),
        h('nav.tabs', { 'aria-label': 'Parts of the room' }, TABS.map(([t, label]) => h('a', { href: t ? link('room', name, t) : link('room', name), 'aria-current': t === tab ? 'page' : null },
          label, t === 'sanctions' && data.mutes.length + data.blocks.length ? ` (${data.mutes.length + data.blocks.length})` : ''))),
        ({ '': clients, sanctions, access: people, settings: () => [editor().view(), removal(state)] }[tab] || clients)(state, r),
      ];
    },
  };
}

function onAir(r) {
  if (r.speaker) {
    quietSince.delete(r.name);
    const c = data.clients.find((x) => x.id === r.speaker.id);
    return air({ kind: 'rx', what: 'On the air', who: r.speaker.name, from: c ? describe(c) : '', secs: r.speaker.secs, limit: r.limit });
  }
  if (!quietSince.has(r.name)) quietSince.set(r.name, Date.now());
  const s = (Date.now() - quietSince.get(r.name)) / 1000;
  return air({ what: 'On the air', who: 'Nobody', from: s > 60 ? `Quiet for ${span(s)}` : '' });
}

function clients(state, r) {
  const room = data.name;
  const rows = data.clients.map((c) => h('tr', { 'data-key': c.id, class: r.speaker?.id === c.id ? 'rx' : null },
    h('td', null, h('div.call', null, c.callsign || '(no callsign)'), h('div.soft.small', null, describe(c))),
    h('td.wide', null, h('div', null, c.description), h('div.soft.small', null, `${TYPES[c.type] ?? 'PC'}${['', ', not available', ', absent'][c.status] ?? ''}`)),
    h('td.wide', null, h('div', null, c.email), h('div.soft.small.num', null, c.ip)),
    h('td.num', null, span(c.secs)),
    h('td', null, h('div.row', null, c.role !== 'user' ? h('span.tag', null, c.role) : null, c.muted ? h('span.tag.warn', null, icon('mute'), 'muted') : null,
      !c.may_talk ? h('span.tag.warn', null, 'listens only') : null, c.visitor ? h('span.tag', null, 'moved here') : null)),
    h('td', null, actions(c, state))));
  return h('div.pair', null,
    h('section.panel', { 'aria-label': 'Clients' }, table(['Who', h('th.wide', { scope: 'col' }, 'Station'), h('th.wide', { scope: 'col' }, 'E-mail and address'), 'Here for', 'Role and state', h('th', { scope: 'col', 'aria-label': 'Actions' })], rows,
      'Nobody is here at the moment. Clients appear as soon as they log in.')),
    h('div.stack', null, noticePanel(), messages(data.messages, (text) => call('say', { room, text }))));
}

function actions(c, state) {
  const room = data.name, id = c.id, name = c.callsign || c.email;
  const sanction = (method, verb, text) => ask({
    title: `${verb} ${name}?`, text, ok: verb, danger: true, fields: [duration()],
    onok: (v) => call(method, { room, id, on: true, secs: Number(v.secs) }),
  });
  const others = state.rooms.filter((r) => r.name !== room);
  return menu(`Actions for ${name}`, [
    c.muted ? ['Lift the mute', () => act(() => call('mute', { room, id, on: false }), `${name} may talk again`)]
      : ['Mute…', () => sanction('mute', 'Mute', 'Still hears everything, but cannot talk.')],
    others.length && ['Move to another room…', () => ask({
      title: `Move ${name}`, ok: 'Move',
      fields: [field('To', h('select', { name: 'to' }, others.map((r) => h('option', { value: r.name }, r.name)))),
        field('How long', h('select', { name: 'secs' }, [[0, 'For good'], [900, '15 minutes'], [3600, '1 hour']].map(([v, t]) => h('option', { value: v }, t))))],
      onok: (v) => call('move', { room, id, to: v.to, secs: Number(v.secs) }),
    })],
    c.role === 'user' && ['Make admin', () => act(() => call('admin', { room, id, on: true }), `${name} is now an admin`)],
    c.role === 'admin' && ['Take admin role away', () => act(() => call('admin', { room, id, on: false }), `${name} is no longer an admin`)],
    ['Disconnect', () => act(() => call('kick', { room, id }), `${name} was disconnected`)],
    c.role === 'user' && ['Block…', () => sanction('block', 'Block', 'Is disconnected and cannot come back into this room.')],
  ]);
}

function noticePanel() {
  const room = data.name;
  return h('section.panel', { 'aria-label': 'Notice' }, h('div.bar', null, h('h2', null, 'Notice'), h('button.plain', {
    type: 'button',
    onclick: () => ask({
      title: 'Notice for this room', ok: 'Save', text: 'Shown to clients at login while access is limited, or as set in the room settings.',
      fields: [h('textarea', { name: 'text', rows: 4, maxlength: 500, 'aria-label': 'Notice' }, data.notice)], onok: (v) => call('notice', { room, text: v.text.replace(/\s+/g, ' ') }),
    }),
  }, data.notice ? 'Change' : 'Write')), h('p.pad', { class: data.notice ? null : 'soft' }, data.notice || 'None.'));
}

const personCell = (who, id) => h('td', null, h('div.call', null, who.callsign || '(not seen yet)'), h('div.soft.small', null, describe(who) || id));

function sanctions() {
  const room = data.name;
  const list = (title, method, items, lift, empty) => h('section.panel', { 'aria-label': title }, h('div.bar', null, h('h2', null, title),
    h('button', { type: 'button', onclick: () => ask({
      title: `${lift[1]} somebody`, ok: lift[1], danger: true, text: 'Also works for people who are not here now.',
      fields: [field('E-mail address or client ID', h('input', { name: 'id', required: true, autocomplete: 'off' })), duration()],
      onok: (v) => call(method, { room, id: v.id.trim(), on: true, secs: Number(v.secs) }),
    }) }, `${lift[1]}…`)),
  table(['Who', 'By', 'Since', 'Until', ''], items.map((s) => h('tr', { 'data-key': s.id }, personCell(s.who, s.id), h('td', null, s.by || 'Owner'), h('td.num', null, when(s.created)),
    h('td.num', null, s.expires ? when(s.expires) : 'Lifted by hand'), h('td', null, h('button.plain', { type: 'button', onclick: () => act(() => call(method, { room, id: s.id, on: false }), 'Lifted') }, 'Lift')))), empty));
  return h('div.stack', null, list('Mutes', 'mute', data.mutes, ['Lift', 'Mute'], 'Nobody is muted.'), list('Blocks', 'block', data.blocks, ['Lift', 'Block'], 'Nobody is blocked.'));
}

function people() {
  const room = data.name;
  const limit = (key, label, help) => h('label.check', null, h('input.switch', { type: 'checkbox', role: 'switch', checked: data[key], onchange: (ev) => act(() => call('limits', { room, [key]: ev.target.checked }), 'Saved') }),
    h('span', null, label, h('div.soft.small', null, help)));
  const add = (title, text, onok) => () => ask({ title, text, ok: 'Add', fields: [field('E-mail address', h('input', { name: 'id', type: 'email', required: true, autocomplete: 'off' }))], onok });
  return h('div.stack', null,
    h('section.panel', { 'aria-label': 'Limits' }, h('div.pad.stack', null, limit('connect', 'Only people on the access list may connect', 'Everybody else who is not an owner is disconnected at once.'),
      limit('talk', 'Only marked people may talk', 'Others can listen.'))),
    h('section.panel', { 'aria-label': 'Access list' }, h('div.bar', null, h('h2', null, 'Access list'), h('button', { type: 'button', onclick: add('Add to the access list', null, (v) => call('right', { room, email: v.id.trim(), on: true })) }, 'Add…')),
      table(['Who', 'E-mail', 'May talk', ''], data.rights.map((r) => h('tr', { 'data-key': r.email }, personCell(r.who, ''), h('td', null, r.email),
        h('td', null, h('input', { type: 'checkbox', 'aria-label': `${r.email} may talk`, checked: r.talk, onchange: (ev) => act(() => call('mark', { room, email: r.email, on: ev.target.checked }), 'Saved') })),
        h('td', null, h('button.plain', { type: 'button', onclick: () => act(() => call('right', { room, email: r.email, on: false }), 'Removed') }, 'Remove')))),
      'Empty. The list only matters while one of the limits above is on.')),
    h('section.panel', { 'aria-label': 'Admins' }, h('div.bar', null, h('h2', null, 'Admins'), h('button', { type: 'button', onclick: add('Add an admin', 'Admins can mute and block in this room.', (v) => call('admin', { room, id: v.id.trim(), on: true })) }, 'Add…')),
      data.owners.length ? h('p.pad.soft', null, `Owners, set in the room settings: ${data.owners.join(', ')}`) : null,
      table(['Who', 'Since', ''], data.admins.map((a) => h('tr', { 'data-key': a.id }, personCell(a.who, a.id), h('td.num', null, when(a.created)),
        h('td', null, h('button.plain', { type: 'button', onclick: () => act(() => call('admin', { room, id: a.id, on: false }), 'Removed') }, 'Remove')))), 'No admins.')));
}

function removal(state) {
  const room = data.name;
  if (state.rooms.length < 2) return null;
  return h('div', null, h('button.danger', { type: 'button', onclick: () => ask({
    title: `Delete the room ${room}?`, text: `${count(data.clients.length, 'client is', 'clients are')} here and will be disconnected.`, ok: 'Delete room', danger: true,
    onok: async () => { await call('delete_room', { room }); editors.delete(room); location.hash = '#/'; },
  }) }, 'Delete this room…'));
}

// ---- the whole server

let switches;
const serverPage = {
  open: async () => { switches = await call('switches'); },
  view: (s) => [
    h('h1', null, 'Server status'),
    h('div.pair', null,
      h('div.stack', null,
        h('section.panel', { 'aria-label': 'System managers' }, h('div.bar', null, h('h2', null, 'System managers')),
          table(['Manager', 'State', 'Checks passwords', ''], s.managers.map((m) => h('tr', { 'data-key': m.index }, h('td', null, h('div.call', null, m.address), h('div.soft.small', null, `Port ${m.port}`)),
            h('td', null, m.up ? h('span.tag.rx', null, 'connected') : h('span.tag.warn', null, 'not connected')),
            h('td', null, h('input.switch', { type: 'checkbox', role: 'switch', 'aria-label': `${m.address} checks passwords`, checked: m.auth, onchange: (ev) => act(() => call('manager_auth', { index: m.index, on: ev.target.checked }), 'Until the next start') })),
            h('td', null, m.up ? h('button.plain', { type: 'button', onclick: () => act(() => call('manager', { index: m.index }), 'Connecting anew') }, 'Reconnect') : null))),
          'This server works on its own: every password is accepted. To check users against the FRN network, set up a system manager in the settings.')),
        h('section.panel', { 'aria-label': 'Client switches' }, h('div.bar', null, h('h2', null, 'Client switches'), h('button', { type: 'button', onclick: () => editSwitch(s) }, 'Add…')),
          table(['Client', 'Room', 'Switches', ''], (switches?.switches || []).map((w) => h('tr', null, h('td', null, w.who), h('td', null, w.room === '*' ? 'All' : w.room), h('td', null, h('code', null, w.flags)),
            h('td', null, h('button.plain', { type: 'button', onclick: () => saveSwitch({ ...w, flags: '' }, 'Removed') }, 'Remove')))),
          'None. Switches change what a single client gets, for example no client list for a simple gateway.'))),
      h('section.panel.pad', { 'aria-label': 'Facts' }, h('dl.facts', null, [
        ['Running for', span(s.uptime)], ['Public address', `${s.address || 'not set'}, port ${s.port}`], ['Connections', `${s.connections} of ${s.max}`],
        ['Version', s.version], ['Process', s.pid],
      ].map(([k, v]) => [h('dt', null, k), h('dd.num', null, String(v))])),
      h('p.pad', null), h('button', { type: 'button', onclick: () => act(() => call('reload'), 'Configuration files read again') }, 'Read configuration files again'))),
  ],
};
async function saveSwitch(w, done) {
  if (await act(() => call('save_switch', w), done)) { switches = await call('switches'); render(); }
}
const SWITCH = {
  NOLIST: 'Gets no client list', AGGREGATELIST: 'Sees everybody else as one', NOSERVERSOUNDS: 'Gets no sound', NOSERVERMESSAGES: 'Gets no messages',
  IGNORECLIENTSOUNDS: 'What it says is ignored', IGNORECLIENTMESSAGES: 'What it writes is ignored', DUMMY: 'Neither hears nor is heard', SVX: 'For SvxLink: no list, no messages',
};
function editSwitch(s) {
  ask({
    title: 'Switches for a client', ok: 'Save',
    fields: [field('E-mail address or client ID', h('input', { name: 'who', required: true, autocomplete: 'off' })),
      field('Room', h('select', { name: 'room' }, h('option', { value: '*' }, 'All rooms'), s.rooms.map((r) => h('option', { value: r.name }, r.name)))),
      h('div', null, switches.names.map((n) => h('label.check', null, h('input', { type: 'checkbox', name: `flag-${n}` }), h('span', null, SWITCH[n] || n))))],
    onok: async (v) => {
      const flags = switches.names.filter((n) => v[`flag-${n}`]).join(',');
      if (!flags) throw new Error('Choose at least one.');
      await call('save_switch', { who: v.who.trim(), room: v.room, flags });
      switches = await call('switches');
      toast('Saved');
    },
  });
}

const settings = new Settings({ load: () => call('settings'), save: (changes) => call('save_settings', { changes }) });

let last;
run({
  title: 'FRN Server',
  poll: async () => (last = await call('overview')),
  side,
  page: (parts) => {
    if (parts[0] === 'server') return serverPage;
    if (parts[0] === 'settings') return { open: () => settings.open(), view: () => [h('h1', null, 'Settings'), settings.view()] };
    return roomPage(parts[0] === 'room' ? parts : ['room'], last);
  },
});
