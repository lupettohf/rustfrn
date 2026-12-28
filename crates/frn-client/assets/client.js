import { client, describe, head, h, tr, icon, call, act, ask, field, duration, menu, table, messages, air, run, link, span, when, Settings } from './ui.js';

const settings = new Settings({ load: () => call('settings'), save: (changes) => call('save_settings', { changes }), devices: () => call('devices') });

const lamp = (s) => (s.transmitting ? 'tx' : s.state === 'online' ? 'rx' : s.work ? 'warn' : null);

function side(s, at) {
  const item = (name, shape, text, extra) => h('a', { href: name ? link(name) : '#/', 'aria-current': at === name ? 'page' : null }, icon(shape), h('span', null, text), extra);
  return h('nav.nav', { 'aria-label': tr('Station') },
    item('', 'radio', tr('Station'), h('i.lamp', { class: lamp(s), 'aria-hidden': 'true' })),
    s.rank > 0 ? item('moderation', 'people', tr('Moderation')) : null);
}

// ---- station

function connection(s) {
  const place = tr('{0}, port {1}', s.server, s.port);
  switch (s.state) {
    case 'online': return { text: s.backup ? tr('Connected to the backup server') : tr('Connected'), place };
    case 'waiting': return { text: tr('Not connected. Trying again in {0} s', s.wait), place };
    case 'stopped': return { text: tr('Disconnected'), place };
    default: return { text: s.state === 'connecting' ? tr('Connecting…') : tr('Logging in…'), place };
  }
}

function onAir(s) {
  if (s.transmitting) return air({ kind: 'tx', what: tr('From the radio to the server'), who: s.callsign, from: s.room, secs: s.over_secs, limit: s.limit || 300 });
  if (s.receiving) return air({ kind: 'rx', what: tr('From the server to the radio'), who: s.receiving.callsign || tr('Unknown'), from: describe(s.receiving), secs: s.over_secs, limit: s.limit || 300 });
  const c = connection(s);
  return air({ what: s.state === 'online' ? s.room : c.text, who: s.state === 'online' ? (s.carrier ? tr('Signal on the radio') : tr('Quiet')) : tr('Off the air'), from: c.place });
}

function station(s) {
  const c = connection(s);
  const percent = Math.round(Math.min(s.level, 100));
  const toggle = (label, help, on, method, disabled) => h('label.check', null, h('input.switch', { type: 'checkbox', role: 'switch', checked: on, disabled, onchange: (ev) => act(() => call(method, { on: ev.target.checked })) }),
    h('span', null, label, help ? h('div.soft.small', null, help) : null));
  const people = s.clients.map((p) => h('tr', { 'data-key': p.id, class: s.receiving?.id === p.id ? 'rx' : null },
    client(p),
    h('td', null, h('div.row', null, p.id === s.id ? h('span.tag', null, tr('this station')) : null, p.muted ? h('span.tag.warn', null, icon('mute'), tr('muted')) : null, !p.may_talk ? h('span.tag.warn', null, tr('listens only')) : null)),
    h('td', null, p.id === s.id ? null : actions(p, s))));
  return [
    h('div.head', null, h('div', null, h('h1', null, s.callsign), h('div.soft', null, s.city)),
      h('div.row', null,
        s.work ? [s.state === 'online' ? h('button', { type: 'button', onclick: () => act(() => call('reconnect')) }, tr('Reconnect')) : null,
          h('button', { type: 'button', onclick: () => act(() => call('work', { on: false })) }, tr('Disconnect'))]
          : h('button.main', { type: 'button', onclick: () => act(() => call('work', { on: true })) }, tr('Connect')))),
    onAir(s),
    s.notice ? h('p.note', null, h('strong', null, tr('Notice of the room:')), s.notice) : null,
    h('div.pair', null,
      h('section.panel', { 'aria-label': tr('In the room') }, h('div.bar', null, h('h2', null, tr('In the room')), h('span.soft.num', null, s.state === 'online' && s.count !== null ? String(s.count) : '')),
        table([tr('Who'), tr('State'), h('th', { scope: 'col', 'aria-label': tr('Actions') })], people, s.state === 'online' ? (s.available ? tr('Nobody else is here.') : tr('The list is not received, see Settings, Protocol.')) : tr('Not connected.'))),
      h('div.stack', null,
        h('section.panel', { 'aria-label': tr('Radio') }, h('div.bar', null, h('h2', null, tr('Radio')), h('span.tag', { class: s.ptt_on ? 'tx' : s.carrier ? 'rx' : null }, s.ptt_on ? tr('transmitter on') : s.carrier ? tr('signal') : tr('no signal'))),
          h('div.pad.stack', null,
            h('div.field', null, h('span', null, tr('Sound from the receiver')),
              h('progress.meter', { max: 100, value: percent, class: percent > 95 ? 'loud' : null, 'aria-label': tr('Sound from the receiver') })),
            toggle(tr('Use the transmitter'), s.ptt_wired ? '' : tr('Not set up in the settings.'), s.ptt, 'ptt', !s.ptt_wired),
            toggle(tr('Listen to the receiver'), '', s.cos, 'cos'))),
        messages(s.messages, s.state === 'online' ? (text) => call('say', { text }) : null,
          s.messages_on ? null : tr('Receiving is off, see Settings, Protocol.')),
        h('section.panel', { 'aria-label': tr('Connection') }, h('div.bar', null, h('h2', null, tr('Connection')), h('button', { type: 'button', onclick: () => act(() => call('reload'), tr('Configuration files read again')) }, tr('Read configuration files again'))), h('dl.facts.pad', null, [
          [tr('Server'), c.place], [tr('Room'), s.room], [tr('Role here'), s.state === 'online' ? ROLES[s.role] : '–'],
          [tr('Running for'), span(s.uptime)], [tr('Version'), s.version],
        ].map(([k, v]) => [h('dt', null, k), h('dd', null, String(v))]))))),
  ];
}
const ROLES = { USER: tr('User'), ADMIN: tr('Admin'), NETOWNER: tr('Room owner'), SERVOWNER: tr('Server owner') };

function actions(p, s) {
  const { id } = p, name = p.callsign;
  const time = s.can_time ? [duration()] : [];
  const sanction = (method, verb, text) => ask({ title: tr(`${verb} {0}?`, name), text, ok: tr(verb), danger: true, fields: time, onok: (v) => call(method, { id, on: true, secs: Number(v.secs || 0) }) });
  const others = s.rooms.filter((r) => r !== s.room);
  return menu(tr('Actions for {0}', name), [
    [tr('Write privately…'), () => ask({ title: tr('Message to {0}', name), ok: tr('Send'), fields: [h('input', { name: 'text', required: true, maxlength: 400, 'aria-label': tr('Message'), autocomplete: 'off' })], onok: (v) => call('say', { to: id, text: v.text }) })],
    s.rank > 0 && (p.muted ? [tr('Lift the mute'), () => act(() => call('mute', { id, on: false }), tr('Mute lifted'))] : [tr('Mute…'), () => sanction('mute', 'Mute', tr('Still hears everything, but cannot talk.'))]),
    s.rank > 1 && s.can_move && others.length && [tr('Move to another room…'), () => ask({ title: tr('Move {0}', name), ok: tr('Move'), fields: [field(tr('To'), h('select', { name: 'to' }, others.map((r) => h('option', { value: r }, r))))], onok: (v) => call('move', { id, to: v.to, secs: 0 }) })],
    s.rank > 1 && [tr('Make admin'), () => act(() => call('admin', { id, on: true }), tr('Asked the server'))],
    s.rank > 0 && [tr('Block…'), () => sanction('block', 'Block', tr('Is disconnected and cannot come back into this room.'))],
  ]);
}

// ---- moderation, as far as the role on the server goes

function moderation(s) {
  if (!s.rank) return [h('h1', null, tr('Moderation')), h('p.soft', null, tr('This station is neither admin nor owner of the room it is in.'))];
  const who = (i) => h('td', null, h('div.call', null, i.who.callsign || i.email || i.id), h('div.soft.small', null, describe(i.who)));
  const drop = (label, method, args) => h('td', null, h('button.plain', { type: 'button', onclick: () => act(() => call(method, { ...args, on: false }), tr('Asked the server')) }, label));
  const sanctions = (title, method, list, empty) => h('section.panel', { 'aria-label': title }, h('div.bar', null, h('h2', null, title)),
    table([tr('Who'), head('wide', tr('By')), tr('Until'), ''], list.map((i) => h('tr', null, who(i), h('td.wide', null, i.by), h('td.num', null, i.expires ? when(i.expires) : tr('Lifted by hand')), drop(tr('Lift'), method, { id: i.id }))), empty));
  const owner = s.rank > 1;
  const limit = (key, label) => h('label.check', null, h('input.switch', { type: 'checkbox', role: 'switch', checked: s[key], onchange: (ev) => act(() => call('limits', { [key]: ev.target.checked }), tr('Asked the server')) }), label);
  return [
    h('div.head', null, h('h1', null, tr('Moderation')), h('div.soft', null, `${s.room} · ${ROLES[s.role]}`)),
    h('div.stack', null,
      sanctions(tr('Mutes'), 'mute', s.mutes, tr('Nobody is muted.')), sanctions(tr('Blocks'), 'block', s.blocks, tr('Nobody is blocked.')),
      owner ? [
        h('section.panel', { 'aria-label': tr('Limits') }, h('div.bar', null, h('h2', null, tr('Limits and notice')), h('button', { type: 'button', onclick: () => ask({
          title: tr('Notice for this room'), ok: tr('Save'), fields: [h('textarea', { name: 'text', rows: 4, maxlength: 500, 'aria-label': tr('Notice') }, s.notice)], onok: (v) => call('notice', { text: v.text.replace(/\s+/g, ' ').trim() }) }) }, tr('Change notice…'))),
        h('div.pad.stack', null, limit('connect', tr('Only people on the access list may connect')), limit('talk', tr('Only marked people may talk')), h('p.soft', null, s.notice || tr('No notice.')))),
        h('section.panel', { 'aria-label': tr('Access list') }, h('div.bar', null, h('h2', null, tr('Access list')), h('button', { type: 'button', onclick: () => ask({
          title: tr('Add to the access list'), ok: tr('Add'), fields: [field(tr('E-mail address'), h('input', { name: 'email', type: 'email', required: true, autocomplete: 'off' }))], onok: (v) => call('right', { email: v.email.trim(), on: true }) }) }, tr('Add…'))),
        table([tr('Who'), head('wide', 'E-mail'), tr('May talk'), ''], s.rights.map((i) => h('tr', null, who(i), h('td.wide', null, i.email),
          h('td', null, h('input', { type: 'checkbox', 'aria-label': tr('{0} may talk', i.email), checked: i.talk, onchange: (ev) => act(() => call('mark', { email: i.email, on: ev.target.checked }), tr('Asked the server')) })), drop(tr('Remove'), 'right', { email: i.email }))), tr('Empty.'))),
        h('section.panel', { 'aria-label': tr('Admins') }, h('div.bar', null, h('h2', null, tr('Admins'))), table([tr('Who'), ''], s.admins.map((i) => h('tr', null, who(i), drop(tr('Remove'), 'admin', { id: i.id }))), tr('No admins.'))),
      ] : null),
  ];
}

run({
  title: 'FRN Client',
  poll: () => call('overview'),
  side,
  page: (parts) => {
    if (parts[0] === 'settings') return { open: () => settings.open(), view: () => [h('h1', null, tr('Settings')), settings.view()] };
    if (parts[0] === 'moderation') return { view: moderation };
    return { view: station };
  },
});
