import { h, icon, call, act, ask, field, duration, menu, table, messages, air, run, link, span, when, clock, Settings } from './ui.js';

const describe = (c) => [c.city, c.country, c.band].filter(Boolean).join(', ');
const TYPES = ['Crosslink', 'Gateway', 'PC'];
const settings = new Settings({ load: () => call('settings'), save: (changes) => call('save_settings', { changes }), devices: () => call('devices') });

const lamp = (s) => (s.transmitting ? 'tx' : s.state === 'online' ? 'rx' : s.work ? 'warn' : null);

function side(s, at) {
  const item = (name, shape, text, extra) => h('a', { href: name ? link(name) : '#/', 'aria-current': at === name ? 'page' : null }, icon(shape), h('span', null, text), extra);
  return h('nav.nav', { 'aria-label': 'Station' },
    item('', 'radio', 'Station', h('i.lamp', { class: lamp(s), 'aria-hidden': 'true' })),
    s.rank > 0 ? item('moderation', 'people', 'Moderation') : null);
}

// ---- station

function connection(s) {
  const place = `${s.server}, port ${s.port}`;
  switch (s.state) {
    case 'online': return { text: s.backup ? 'Connected to the backup server' : 'Connected', place };
    case 'waiting': return { text: `Not connected. Trying again in ${s.wait} s`, place };
    case 'stopped': return { text: 'Disconnected', place };
    default: return { text: s.state === 'connecting' ? 'Connecting…' : 'Logging in…', place };
  }
}

function onAir(s) {
  if (s.transmitting) return air({ kind: 'tx', what: 'From the radio to the server', who: s.callsign, from: s.room, secs: s.over_secs, limit: s.limit || 300 });
  if (s.receiving) return air({ kind: 'rx', what: 'From the server to the radio', who: s.receiving.callsign || 'Unknown', from: describe(s.receiving), secs: s.over_secs, limit: s.limit || 300 });
  const c = connection(s);
  return air({ what: s.state === 'online' ? s.room : c.text, who: s.state === 'online' ? (s.carrier ? 'Signal on the radio' : 'Quiet') : 'Off the air', from: c.place });
}

function station(s) {
  const c = connection(s);
  const percent = Math.round(Math.min(s.level, 100));
  const toggle = (label, help, on, method, disabled) => h('label.check', null, h('input.switch', { type: 'checkbox', role: 'switch', checked: on, disabled, onchange: (ev) => act(() => call(method, { on: ev.target.checked })) }),
    h('span', null, label, h('div.soft.small', null, help)));
  const people = s.clients.map((p) => h('tr', { 'data-key': p.id, class: s.receiving?.id === p.id ? 'rx' : null },
    h('td', null, h('div.call', null, p.callsign || '(no callsign)'), h('div.soft.small', null, describe(p))),
    h('td.wide', null, h('div', null, p.description), h('div.soft.small', null, `${TYPES[p.type] ?? 'PC'}${['', ', not available', ', absent'][p.status] ?? ''}`)),
    h('td', null, h('div.row', null, p.id === s.id ? h('span.tag', null, 'this station') : null, p.muted ? h('span.tag.warn', null, icon('mute'), 'muted') : null, !p.may_talk ? h('span.tag.warn', null, 'listens only') : null)),
    h('td', null, p.id === s.id ? null : actions(p, s))));
  return [
    h('div.head', null, h('div', null, h('h1', null, s.callsign), h('div.soft', null, s.city)),
      h('div.row', null,
        s.work ? [s.state === 'online' ? h('button', { type: 'button', onclick: () => act(() => call('reconnect'), 'Connecting anew') }, 'Reconnect') : null,
          h('button', { type: 'button', onclick: () => act(() => call('work', { on: false }), 'Disconnected') }, 'Disconnect')]
          : h('button.main', { type: 'button', onclick: () => act(() => call('work', { on: true })) }, 'Connect'))),
    onAir(s),
    s.notice ? h('p.note', null, h('strong', null, 'Notice of the room:'), s.notice) : null,
    h('div.pair', null,
      h('section.panel', { 'aria-label': 'In the room' }, h('div.bar', null, h('h2', null, 'In the room'), h('span.soft.num', null, s.state === 'online' ? String(s.count) : '')),
        table(['Who', h('th.wide', { scope: 'col' }, 'Station'), 'State', h('th', { scope: 'col', 'aria-label': 'Actions' })], people, s.state === 'online' ? 'Nobody else is here.' : 'The list appears once the client is connected.')),
      h('div.stack', null,
        h('section.panel', { 'aria-label': 'Radio' }, h('div.bar', null, h('h2', null, 'Radio'), h('span.tag', { class: s.ptt_on ? 'tx' : s.carrier ? 'rx' : null }, s.ptt_on ? 'transmitter on' : s.carrier ? 'signal' : 'no signal')),
          h('div.pad.stack', null,
            h('div', null, h('div.row', null, h('span', null, 'Sound from the receiver'), h('span.soft.num.small', null, `${percent} %`)),
              h('progress.meter', { max: 100, value: percent, class: percent > 95 ? 'loud' : null, 'aria-label': 'Sound from the receiver' })),
            toggle('Use the transmitter', s.ptt_wired ? 'Off: nothing is sent over the radio.' : 'No transmitter is set up in the settings.', s.ptt, 'ptt', !s.ptt_wired),
            toggle('Listen to the receiver', 'Off: nothing from the radio reaches the server.', s.cos, 'cos'))),
        messages(s.messages, s.state === 'online' ? (text) => call('say', { text }) : null,
          s.messages_on ? null : 'Receiving messages is switched off in the settings, under Protocol.'),
        h('section.panel.pad', { 'aria-label': 'Connection' }, h('dl.facts', null, [
          ['State', c.text], ['Server', c.place], ['Room', s.room], ['Role here', s.state === 'online' ? ROLES[s.role] : '–'],
          ['Running for', span(s.uptime)], ['Longest over', s.limit ? clock(s.limit) : '–'], ['Version', s.version],
        ].map(([k, v]) => [h('dt', null, k), h('dd', null, String(v))]))))),
  ];
}
const ROLES = { USER: 'User', ADMIN: 'Admin', NETOWNER: 'Room owner', SERVOWNER: 'Server owner' };

function actions(p, s) {
  const { id } = p, name = p.callsign;
  const time = s.can_time ? [duration()] : [];
  const sanction = (method, verb, text) => ask({ title: `${verb} ${name}?`, text, ok: verb, danger: true, fields: time, onok: (v) => call(method, { id, on: true, secs: Number(v.secs || 0) }) });
  const others = s.rooms.filter((r) => r !== s.room);
  return menu(`Actions for ${name}`, [
    ['Write privately…', () => ask({ title: `Message to ${name}`, ok: 'Send', fields: [h('input', { name: 'text', required: true, maxlength: 400, 'aria-label': 'Message', autocomplete: 'off' })], onok: (v) => call('say', { to: id, text: v.text }) })],
    s.rank > 0 && (p.muted ? ['Lift the mute', () => act(() => call('mute', { id, on: false }), 'Mute lifted')] : ['Mute…', () => sanction('mute', 'Mute', 'Still hears everything, but cannot talk.')]),
    s.rank > 1 && s.can_move && others.length && ['Move to another room…', () => ask({ title: `Move ${name}`, ok: 'Move', fields: [field('To', h('select', { name: 'to' }, others.map((r) => h('option', { value: r }, r))))], onok: (v) => call('move', { id, to: v.to, secs: 0 }) })],
    s.rank > 1 && ['Make admin', () => act(() => call('admin', { id, on: true }), 'Asked the server')],
    s.rank > 0 && ['Block…', () => sanction('block', 'Block', 'Is disconnected and cannot come back into this room.')],
  ]);
}

// ---- moderation, as far as the role on the server goes

function moderation(s) {
  if (!s.rank) return [h('h1', null, 'Moderation'), h('p.soft', null, 'This station is neither admin nor owner of the room it is in.')];
  const who = (i) => h('td', null, h('div.call', null, i.who.callsign || i.email || i.id), h('div.soft.small', null, describe(i.who)));
  const drop = (label, method, args) => h('td', null, h('button.plain', { type: 'button', onclick: () => act(() => call(method, { ...args, on: false }), 'Asked the server') }, label));
  const sanctions = (title, method, list, empty) => h('section.panel', { 'aria-label': title }, h('div.bar', null, h('h2', null, title)),
    table(['Who', 'By', 'Until', ''], list.map((i) => h('tr', null, who(i), h('td', null, i.by), h('td.num', null, i.expires ? when(i.expires) : 'Lifted by hand'), drop('Lift', method, { id: i.id }))), empty));
  const owner = s.rank > 1;
  const limit = (key, label) => h('label.check', null, h('input.switch', { type: 'checkbox', role: 'switch', checked: s[key], onchange: (ev) => act(() => call('limits', { [key]: ev.target.checked }), 'Asked the server') }), label);
  return [
    h('div.head', null, h('h1', null, 'Moderation'), h('div.soft', null, `${s.room} · ${ROLES[s.role]}`)),
    h('div.stack', null,
      sanctions('Mutes', 'mute', s.mutes, 'Nobody is muted.'), sanctions('Blocks', 'block', s.blocks, 'Nobody is blocked.'),
      owner ? [
        h('section.panel', { 'aria-label': 'Limits' }, h('div.bar', null, h('h2', null, 'Limits and notice'), h('button', { type: 'button', onclick: () => ask({
          title: 'Notice for this room', ok: 'Save', fields: [h('textarea', { name: 'text', rows: 4, maxlength: 500, 'aria-label': 'Notice' }, s.notice)], onok: (v) => call('notice', { text: v.text.replace(/\s+/g, ' ').trim() }) }) }, 'Change notice…')),
        h('div.pad.stack', null, limit('connect', 'Only people on the access list may connect'), limit('talk', 'Only marked people may talk'), h('p.soft', null, s.notice || 'No notice.'))),
        h('section.panel', { 'aria-label': 'Access list' }, h('div.bar', null, h('h2', null, 'Access list'), h('button', { type: 'button', onclick: () => ask({
          title: 'Add to the access list', ok: 'Add', fields: [field('E-mail address', h('input', { name: 'email', type: 'email', required: true, autocomplete: 'off' }))], onok: (v) => call('right', { email: v.email.trim(), on: true }) }) }, 'Add…')),
        table(['Who', 'E-mail', 'May talk', ''], s.rights.map((i) => h('tr', null, who(i), h('td', null, i.email),
          h('td', null, h('input', { type: 'checkbox', 'aria-label': `${i.email} may talk`, checked: i.talk, onchange: (ev) => act(() => call('mark', { email: i.email, on: ev.target.checked }), 'Asked the server') })), drop('Remove', 'right', { email: i.email }))), 'Empty.')),
        h('section.panel', { 'aria-label': 'Admins' }, h('div.bar', null, h('h2', null, 'Admins')), table(['Who', ''], s.admins.map((i) => h('tr', null, who(i), drop('Remove', 'admin', { id: i.id }))), 'No admins.')),
      ] : null),
  ];
}

run({
  title: 'FRN Client',
  poll: () => call('overview'),
  side,
  page: (parts) => {
    if (parts[0] === 'settings') return { open: () => settings.open(), view: () => [h('h1', null, 'Settings'), settings.view()] };
    if (parts[0] === 'moderation') return { view: moderation };
    return { view: station };
  },
});
