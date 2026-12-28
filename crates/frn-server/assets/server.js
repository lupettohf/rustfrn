import { client, describe, head, h, tr, icon, call, act, ask, field, duration, menu, table, messages, air, run, link, span, when, count, Settings, Assistant, assistantLink, render, toast } from './ui.js';

const MODES = { FRN: 'FRN network', LIGHT: 'light', NOTIFY: 'only notified' };
let data; // the room that is open
const editors = new Map(); // one editor per room, so that changes survive a look elsewhere
const quietSince = new Map();


// ---- navigation

function side(s, at) {
  const here = at === 'room' || at === '' ? (data?.name ?? null) : null;
  if (s.setup) return h('nav.nav', { 'aria-label': tr('Setup') }, h('a', { href: link('setup'), 'aria-current': !at || at === 'setup' ? 'page' : null }, icon('pulse'), h('span', null, tr('Setup'))));
  return h('nav.nav', { 'aria-label': tr('Rooms') }, h('h2', null, tr('Rooms')),
    s.rooms.map((r) => h('a', { href: link('room', r.name), title: r.name, 'aria-current': here === r.name ? 'page' : null },
      h('i.lamp', { class: r.speaker ? 'rx' : null, role: 'img', 'aria-label': r.speaker ? tr('somebody is talking') : tr('quiet') }), h('span', null, r.name),
      h('span.num.soft', { 'aria-label': count(r.clients, '1 client', '{0} clients') }, String(r.clients)))),
    h('a', { href: '#', onclick: (ev) => { ev.preventDefault(); newRoom(); } }, icon('plus'), h('span', null, tr('New room'))),
    h('a', { href: link('server'), 'aria-current': at === 'server' ? 'page' : null }, icon('pulse'), h('span', null, tr('Server status')),
      s.managers.some((m) => !m.up) ? h('i.lamp.warn', { title: tr('A system manager is not connected') }) : null));
}

function newRoom(stay) {
  ask({
    title: tr('New room'), ok: tr('Create room'),
    fields: [field(tr('Name'), h('input', { name: 'room', required: true, maxlength: 32, autocomplete: 'off' })),
      field(tr('Owners (optional)'), h('input', { name: 'owners', placeholder: tr('E-mail addresses, separated by commas'), autocomplete: 'off' }))],
    onok: async (v) => {
      const room = v.room.trim();
      await call('save_room', { room, create: true, changes: [{ key: 'OwnerEMail', value: v.owners }] });
      if (!stay) location.hash = link('room', room);
    },
  });
}

// ---- a room

const TABS = [['', 'Clients'], ['sanctions', 'Mutes and blocks'], ['access', 'Access'], ['settings', 'Settings']];

function roomPage(parts, s) {
  let name = parts[1] ?? s?.rooms[0]?.name;
  const tab = parts[2] || '';
  const load = async () => {
    // The first room may have been deleted since.
    if (parts[1] === undefined) name = last?.rooms[0]?.name;
    if (last && !last.rooms.some((r) => r.name === name)) return;
    data = await call('room', { room: name });
  };
  const editor = () => {
    if (!editors.has(name)) editors.set(name, new Settings({ inherit: tr('As set for the server'), load: () => call('room_settings', { room: name }), save: (changes) => call('save_room', { room: name, create: false, changes }) }));
    return editors.get(name);
  };
  return {
    open: async () => { data = undefined; await load(); if (tab === 'settings') await editor().open(); },
    poll: load,
    view: (state) => {
      const r = state.rooms.find((x) => x.name === name);
      if (!r) return h('p', null, tr('This room no longer exists.'));
      if (!data || data.name !== name) return h('p.soft', null, tr('Loading…'));
      return [
        h('div.head', null, h('h1', null, name), h('div.soft', null, [
          r.max < 1000 && tr('{0} of {1} places taken', r.clients, r.max), r.hidden && tr('hidden'), r.mode !== 'STANDALONE' && tr('manager: {0}', tr(MODES[r.mode] || r.mode)),
        ].filter(Boolean).join(' · '))),
        onAir(r),
        h('nav.tabs', { 'aria-label': tr('Parts of the room') }, TABS.map(([t, label]) => h('a', { href: t ? link('room', name, t) : link('room', name), 'aria-current': t === tab ? 'page' : null },
          tr(label), t === 'sanctions' && data.mutes.length + data.blocks.length ? ` (${data.mutes.length + data.blocks.length})` : ''))),
        ({ '': clients, sanctions, access: people, settings: () => [editor().view(), removal(state)] }[tab] || clients)(state, r),
      ];
    },
  };
}

function onAir(r) {
  if (r.speaker) {
    quietSince.delete(r.name);
    const c = data.clients.find((x) => x.id === r.speaker.id);
    return air({ kind: 'rx', what: tr('On the air'), who: r.speaker.name, from: c ? describe(c) : '', secs: r.speaker.secs, limit: r.limit });
  }
  if (!quietSince.has(r.name)) quietSince.set(r.name, Date.now());
  const s = (Date.now() - quietSince.get(r.name)) / 1000;
  return air({ what: tr('On the air'), who: tr('Nobody'), from: s > 60 ? tr('Quiet for {0}', span(s)) : '' });
}

function clients(state, r) {
  const room = data.name;
  const tags = (c) => [
    c.role !== 'user' ? h('span.tag', null, tr(c.role)) : null, c.muted ? h('span.tag.warn', null, icon('mute'), tr('muted')) : null,
    c.may_talk ? null : h('span.tag.warn', null, tr('listens only')), c.visitor ? h('span.tag', null, tr('moved here')) : null,
  ].filter(Boolean);
  const rows = data.clients.map((c) => h('tr', { 'data-key': c.id, class: r.speaker?.id === c.id ? 'rx' : null },
    client(c, h('div.narrow', null, h('div.soft.small', null, c.email), h('div.soft.small', null, c.ip), h('div.row', null, tags(c)))),
    h('td.wide', null, h('div.any', null, c.email), h('div.soft.small.num', null, c.ip)),
    h('td.mid.num', null, span(c.secs)),
    h('td.wide', null, h('div.row', null, tags(c))),
    h('td', null, actions(c, state))));
  return h('div.pair', null,
    h('section.panel', { 'aria-label': tr('Clients') }, table([tr('Who'), head('wide', tr('E-mail and address')), head('mid', tr('Here for')), head('wide', tr('State')), h('th', { scope: 'col', 'aria-label': tr('Actions') })], rows,
      tr('Nobody is here.'))),
    messages(data.messages, (text) => call('say', { room, text })));
}

function actions(c, state) {
  const room = data.name, id = c.id, name = c.callsign || c.email;
  const sanction = (method, verb, text) => ask({
    title: tr(`${verb} {0}?`, name), text, ok: tr(verb), danger: true, fields: [duration()],
    onok: (v) => call(method, { room, id, on: true, secs: Number(v.secs) }),
  });
  const others = state.rooms.filter((r) => r.name !== room);
  return menu(tr('Actions for {0}', name), [
    c.muted ? [tr('Lift the mute'), () => act(() => call('mute', { room, id, on: false }), tr('{0} may talk again', name))]
      : [tr('Mute…'), () => sanction('mute', 'Mute', tr('Still hears everything, but cannot talk.'))],
    others.length && [tr('Move to another room…'), () => ask({
      title: tr('Move {0}', name), ok: tr('Move'),
      fields: [field(tr('To'), h('select', { name: 'to' }, others.map((r) => h('option', { value: r.name }, r.name)))),
        field(tr('How long'), h('select', { name: 'secs' }, [[0, 'For good'], [900, '15 minutes'], [3600, '1 hour']].map(([v, t]) => h('option', { value: v }, tr(t)))))],
      onok: (v) => call('move', { room, id, to: v.to, secs: Number(v.secs) }),
    })],
    c.role === 'user' && [tr('Make admin'), () => act(() => call('admin', { room, id, on: true }), tr('{0} is now an admin', name))],
    c.role === 'admin' && [tr('Take admin role away'), () => act(() => call('admin', { room, id, on: false }), tr('{0} is no longer an admin', name))],
    [tr('Disconnect'), () => act(() => call('kick', { room, id }), tr('{0} was disconnected', name))],
    c.role === 'user' && [tr('Block…'), () => sanction('block', 'Block', tr('Is disconnected and cannot come back into this room.'))],
  ]);
}

function noticePanel() {
  const room = data.name;
  return h('section.panel', { 'aria-label': tr('Notice') }, h('div.bar', null, h('h2', null, tr('Notice')), h('button.plain', {
    type: 'button',
    onclick: () => ask({
      title: tr('Notice for this room'), ok: tr('Save'), fields: [h('textarea', { name: 'text', rows: 4, maxlength: 500, 'aria-label': tr('Notice') }, data.notice)], onok: (v) => call('notice', { room, text: v.text.replace(/\s+/g, ' ') }),
    }),
  }, data.notice ? tr('Change') : tr('Write'))), h('p.pad', { class: data.notice ? null : 'soft' }, data.notice || tr('None.')));
}

const personCell = (who, id) => h('td', null, h('div.call', null, who.callsign || id), h('div.soft.small', null, describe(who)));

function sanctions() {
  const room = data.name;
  const list = (title, method, items, verb, empty) => h('section.panel', { 'aria-label': title }, h('div.bar', null, h('h2', null, title),
    h('button', { type: 'button', onclick: () => ask({
      title: tr(`${verb} somebody`), ok: tr(verb), danger: true,
      fields: [field(tr('E-mail address or client ID'), h('input', { name: 'id', required: true, autocomplete: 'off' })), duration()],
      onok: (v) => call(method, { room, id: v.id.trim(), on: true, secs: Number(v.secs) }),
    }) }, tr(`${verb}…`))),
  table([tr('Who'), head('wide', tr('By')), head('wide', tr('Since')), tr('Until'), ''], items.map((s) => h('tr', { 'data-key': s.id }, personCell(s.who, s.id), h('td.wide', null, s.by || tr('Owner')), h('td.wide.num', null, when(s.created)),
    h('td.num', null, s.expires ? when(s.expires) : tr('Lifted by hand')), h('td', null, h('button.plain', { type: 'button', onclick: () => act(() => call(method, { room, id: s.id, on: false }), tr('Lifted')) }, tr('Lift'))))), empty));
  return h('div.stack', null, list(tr('Mutes'), 'mute', data.mutes, 'Mute', tr('Nobody is muted.')), list(tr('Blocks'), 'block', data.blocks, 'Block', tr('Nobody is blocked.')));
}

function people() {
  const room = data.name;
  const limit = (key, label, help) => h('label.check', null, h('input.switch', { type: 'checkbox', role: 'switch', checked: data[key], onchange: (ev) => act(() => call('limits', { room, [key]: ev.target.checked }), tr('Saved')) }),
    h('span', null, label, help ? h('div.soft.small', null, help) : null));
  const add = (title, text, onok) => () => ask({ title, text, ok: tr('Add'), fields: [field(tr('E-mail address'), h('input', { name: 'id', type: 'email', required: true, autocomplete: 'off' }))], onok });
  return h('div.stack', null,
    noticePanel(),
    h('section.panel', { 'aria-label': tr('Limits') }, h('div.pad.stack', null, limit('connect', tr('Only people on the access list may connect'), tr('Disconnects everybody else, except owners.')),
      limit('talk', tr('Only marked people may talk')))),
    h('section.panel', { 'aria-label': tr('Access list') }, h('div.bar', null, h('h2', null, tr('Access list')), h('button', { type: 'button', onclick: add(tr('Add to the access list'), null, (v) => call('right', { room, email: v.id.trim(), on: true })) }, tr('Add…'))),
      table([tr('Who'), head('wide', 'E-mail'), tr('May talk'), ''], data.rights.map((r) => h('tr', { 'data-key': r.email }, personCell(r.who, r.email), h('td.wide', null, r.email),
        h('td', null, h('input', { type: 'checkbox', 'aria-label': tr('{0} may talk', r.email), checked: r.talk, onchange: (ev) => act(() => call('mark', { room, email: r.email, on: ev.target.checked }), tr('Saved')) })),
        h('td', null, h('button.plain', { type: 'button', onclick: () => act(() => call('right', { room, email: r.email, on: false }), tr('Removed')) }, tr('Remove'))))),
      tr('Empty.'))),
    h('section.panel', { 'aria-label': tr('Admins') }, h('div.bar', null, h('h2', null, tr('Admins')), h('button', { type: 'button', onclick: add(tr('Add an admin'), tr('Admins can mute and block in this room.'), (v) => call('admin', { room, id: v.id.trim(), on: true })) }, tr('Add…'))),
      data.owners.length ? h('p.pad.soft', null, tr('Owners, set in the room settings: {0}', data.owners.join(', '))) : null,
      table([tr('Who'), tr('Since'), ''], data.admins.map((a) => h('tr', { 'data-key': a.id }, personCell(a.who, a.id), h('td.num', null, when(a.created)),
        h('td', null, h('button.plain', { type: 'button', onclick: () => act(() => call('admin', { room, id: a.id, on: false }), tr('Removed')) }, tr('Remove'))))), tr('No admins.'))));
}

function removal(state) {
  const room = data.name;
  if (state.rooms.length < 2) return null;
  return h('div', null, h('button.danger', { type: 'button', onclick: () => ask({
    title: tr('Delete the room {0}?', room), text: count(data.clients.length, '1 client is here and will be disconnected.', '{0} clients are here and will be disconnected.'), ok: tr('Delete room'), danger: true,
    onok: async () => { await call('delete_room', { room }); editors.delete(room); last = await call('overview'); location.hash = '#/'; },
  }) }, tr('Delete this room…')));
}

// ---- the whole server

let switches;
const serverPage = {
  open: async () => { switches = await call('switches'); },
  view: (s) => [
    h('h1', null, tr('Server status')),
    closed(s),
    h('div.pair', null,
      h('div.stack', null,
        h('section.panel', { 'aria-label': tr('System managers') }, h('div.bar', null, h('h2', null, tr('System managers'))),
          table([tr('Manager'), tr('State'), tr('Checks passwords'), ''], s.managers.map((m) => h('tr', { 'data-key': m.index }, h('td', null, h('div.call', null, m.address), h('div.soft.small', null, tr('Port {0}', m.port))),
            h('td', null, m.up ? h('span.tag.rx', null, tr('connected')) : h('span.tag.warn', null, tr('not connected'))),
            h('td', null, h('input.switch', { type: 'checkbox', role: 'switch', 'aria-label': tr('{0} checks passwords', m.address), checked: m.auth, onchange: (ev) => act(() => call('manager_auth', { index: m.index, on: ev.target.checked }), tr('Until the next start')) })),
            h('td', null, m.up ? h('button.plain', { type: 'button', onclick: () => act(() => call('manager', { index: m.index }), tr('Connecting anew')) }, tr('Reconnect')) : null))),
          tr('None: every password is accepted.'))),
        h('section.panel', { 'aria-label': tr('Client switches') }, h('div.bar', null, h('h2', null, tr('Client switches')), h('button', { type: 'button', onclick: () => editSwitch(s) }, tr('Add…'))),
          table([tr('Client'), tr('Room'), tr('Switches'), ''], (switches?.switches || []).map((w) => h('tr', null, h('td.any', null, w.name ? h('div.call', null, w.name) : null, h('div', { class: w.name ? 'soft small' : null }, w.who)), h('td', null, w.room === '*' ? tr('All') : w.room), h('td.any', null, h('code', null, w.flags.split(',').join(', '))),
            h('td', null, h('button.plain', { type: 'button', onclick: () => saveSwitch({ ...w, flags: '' }, tr('Removed')) }, tr('Remove'))))),
          tr('None.')))),
      h('section.panel.pad.stack', { 'aria-label': tr('Facts') }, h('dl.facts', null, [
        [tr('Running for'), span(s.uptime)], [tr('Public address'), tr('{0}, port {1}', s.address || tr('not set'), s.port)], [tr('Connections'), tr('{0} of {1}', s.connections, s.max)],
        [tr('Version'), s.version], [tr('Process'), s.pid],
      ].map(([k, v]) => [h('dt', null, k), h('dd.num', null, String(v))])),
      h('button', { type: 'button', onclick: () => act(() => call('reload'), tr('Configuration files read again')) }, tr('Read configuration files again')))),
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
    title: tr('Switches for a client'), ok: tr('Save'),
    fields: [field(tr('E-mail address or client ID'), h('input', { name: 'who', required: true, autocomplete: 'off' })),
      field(tr('Room'), h('select', { name: 'room' }, h('option', { value: '*' }, tr('All rooms')), s.rooms.map((r) => h('option', { value: r.name }, r.name)))),
      h('div', null, switches.names.map((n) => h('label.check', null, h('input', { type: 'checkbox', name: `flag-${n}` }), h('span', null, SWITCH[n] ? tr(SWITCH[n]) : n))))],
    onok: async (v) => {
      const flags = switches.names.filter((n) => v[`flag-${n}`]).join(',');
      if (!flags) throw new Error(tr('Choose at least one.'));
      await call('save_switch', { who: v.who.trim(), room: v.room, flags });
      switches = await call('switches');
      toast(tr('Saved'));
    },
  });
}

const settings = new Settings({ load: () => call('settings'), save: (changes) => call('save_settings', { changes }) });

// ---- first start

const closed = (s) => s.closed_ports.map((p) => h('p.note.bad', { role: 'status' }, tr('Clients cannot connect to port {0}', p)));

function setupRooms(s) {
  const drop = (room) => ask({ title: tr('Delete the room {0}?', room), ok: tr('Delete room'), danger: true, onok: () => call('delete_room', { room }) });
  return [
    table([tr('Room'), ''], s.rooms.map((r) => h('tr', { 'data-key': r.name },
      h('td', null, h('div.call', null, r.name), r.parrot ? h('div.soft.small', null, tr('Repeats what it hears, for testing')) : null),
      h('td', null, s.rooms.length > 1 ? h('button.plain', { type: 'button', 'aria-label': tr('Delete the room {0}?', r.name), onclick: () => drop(r.name) }, tr('Remove')) : null))), ''),
    h('div.pad', null, h('button', { type: 'button', onclick: () => newRoom(true) }, icon('plus'), tr('New room'))),
  ];
}

const network = (v) => (v('Server.ManagerMode') === 'STANDALONE' ? [] : ['Manager.ManagerAddress', 'Manager.ManagerPort', 'Manager.ManagerAuthEMail', 'Manager.ManagerAuthPassword']);
const setup = new Assistant({
  settings: new Settings({ load: () => call('settings'), save: (changes) => call('save_settings', { changes }) }),
  steps: [
    {
      name: 'server', title: tr('Server and owner'),
      keys: ['Server.PresentServerAddress', 'Server.PresentServerPort', 'Server.ServerOwnerEMail', 'Server.ServerOwnerPassword'],
      needed: ['Server.PresentServerPort', 'Server.ServerOwnerEMail', 'Server.ServerOwnerPassword'],
    },
    { name: 'rooms', title: tr('Rooms'), text: tr('Everybody in a room hears each other.'), body: setupRooms },
    {
      name: 'network', title: tr('The FRN network'), text: tr('A system manager checks the passwords of all users and lists this server. For that it needs an account of its own there. Without it, everybody gets in with any password.'),
      keys: (v) => ['Server.ManagerMode', ...network(v)],
      needed: (v) => (network(v).length ? ['Manager.ManagerAuthPassword'] : []),
      labels: { 'Server.ManagerMode': tr('System manager') },
      before: (a) => {
        const on = network(a.value).length > 0;
        if (on !== (a.value('Manager.ManagerEnabled') === 'Yes')) a.set('Manager.ManagerEnabled', on ? 'Yes' : 'No');
      },
    },
    {
      name: 'open', title: tr('Open the server'),
      text: tr('Clients come in on this TCP port. The firewall has to let it through, and at home the router has to forward it to this computer.'),
      body: (s) => [
        h('dl.facts.pad', null, [[tr('Port'), String(s.port)], [tr('Public address'), s.address || tr('not set')], [tr('Rooms'), s.rooms.map((r) => r.name).join(', ')]]
          .map(([k, v]) => [h('dt', null, k), h('dd', null, v)])),
        s.setup ? null : h('div.pad.stack', null,
          s.closed_ports.length ? closed(s) : h('p.note.good', { role: 'status' }, tr('The server is open.')),
          h('p.soft', null, tr('From now on start the server with “frn-server run”, or in the background with “frn-server daemon”.'))),
      ],
      end: (s) => (s.setup ? h('button.main', { type: 'button', onclick: () => setup.finish(() => call('finish_setup')) }, tr('Open the server'))
        : h('a.button.main', { href: '#/' }, tr('To the rooms'))),
    },
  ],
});

let last;
run({
  title: 'FRN Server',
  poll: async () => (last = await call('overview')),
  side,
  page: (parts) => {
    if (parts[0] === 'setup' || (!parts[0] && last?.setup)) return setup.page(parts);
    if (parts[0] === 'server') return serverPage;
    if (parts[0] === 'settings') return { open: () => settings.open(), view: () => [h('div.head', null, h('h1', null, tr('Settings')), assistantLink()), settings.view()] };
    return roomPage(parts[0] === 'room' ? parts : ['room'], last);
  },
});
