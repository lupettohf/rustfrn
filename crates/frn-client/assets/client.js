import { client, describe, head, h, tr, icon, call, act, ask, field, duration, menu, table, messages, message, air, run, link, span, when, Settings, Assistant, assistantLink, toast } from './ui.js';
import { voice, listen, microphone, barred, press } from './voice.js';

// ---- devices of the computer

let found, asked = 0;
/** Looks again every few seconds, so that what is plugged in turns up. */
async function look(now) {
  if (!now && Date.now() - asked < 5000) return;
  asked = Date.now();
  found = await call('devices');
}

const OTHER = '\n';
const free = new Set(); // settings that are typed instead of chosen
const RADIO = 'USRP:auto';
const plainName = (n) => (n === RADIO ? tr('Radio with RadioFoundry') : n).replace(/^(ALSA|MME):/, '').replace(/ \(hw:[\d,]+\)/, '');

function choose(s, common, editor, groups, chosen, onchange) {
  const option = ([v, text]) => h('option', { value: v, selected: v === chosen }, text);
  const change = (ev) => {
    if (ev.target.value === OTHER) { free.add(editor.id(s)); editor.redraw(); } else onchange(ev.target.value);
  };
  return h('select', { ...common, onchange: change }, groups.map(([label, list]) => (label ? h('optgroup', { label }, list.map(option)) : list.map(option))),
    h('option', { value: OTHER }, tr('Other…')));
}
/** Free text, with a way back to the list. */
function typed(s, now, common, editor) {
  return h('div.value.parts', null, h('input', { ...common, value: now ?? '', placeholder: s.help, onchange: (ev) => editor.set(s, ev.target.value.trim()) }),
    h('button', { type: 'button', onclick: () => { free.delete(editor.id(s)); editor.redraw(); } }, tr('List')));
}

function devicePicker(s, now, common, editor) {
  if (!found) return null;
  if (free.has(editor.id(s))) return typed(s, now, common, editor);
  const list = found[s.key.startsWith('In') ? 'input' : 'output'];
  // The number of a card may have changed since.
  const same = now && (list.find((d) => d.name === now) || list.find((d) => d.name.includes(' (hw:') && plainName(d.name) === plainName(now)));
  const label = (d) => {
    const n = plainName(d.name);
    if (d.kind === 'system' && n === 'default') return tr('Default device of the system');
    return list.filter((o) => plainName(o.name) === n).length > 1 ? d.name.replace(/^\w+:/, '') : n;
  };
  const group = (kind, title) => {
    const l = list.filter((d) => d.kind === kind).map((d) => [d === same ? now : d.name, label(d)]);
    return l.length ? [[title, l]] : [];
  };
  return choose(s, common, editor, [
    now ? (same ? null : [tr('Set, but not found now'), [[now, plainName(now)]]]) : [null, [['', tr('Not set')]]],
    ...group('radio', tr('Radios')), ...group('usb', tr('USB sound cards')), ...group('card', tr('Sound cards')), ...group('system', tr('System')),
  ].filter(Boolean), now ?? '', (v) => {
    // Sound both ways, transmitter and signal come from the same radio.
    if (v === RADIO) {
      for (const [id, value] of [['Audio.InDevice', v], ['Audio.OutDevice', v], ['Radio.PTT', `${v}:PTT:N`], ['Radio.COS', `${v}:COS:N`]]) editor.put(editor.find_(id), value);
    }
    editor.set(s, v);
  });
}

const WIRES = { COM: { out: ['RTS', 'DTR'], in: ['CTS', 'DCD', 'DSR', 'RING'] }, CM108: { out: ['GPIO3', 'GPIO1', 'GPIO2', 'GPIO4'], in: ['VOLDN', 'VOLUP'] }, USRP: { out: ['PTT'], in: ['COS'] } };
const FULL = 32767; // loudness of VOX: from 0 to this
const shortPort = (n) => n.replace(/^COM:(\/dev\/)?/, '').replace(/^CM108:(\/dev\/)?(\d+$)?/, (_, dev, n_) => (n_ ? `CM108 ${n_}` : '')).replace(/^USRP:/, '').replace(/^serial\/by-id\//, '');
/** `COM:/dev/ttyUSB0:RTS:N` in its parts, if it is one that the list can show. */
function wire(text) {
  const [, port, kind, line, mode = ''] = /^((COM|CM108|USRP):[^:;\\]+):(\w+)(?::(\w*))?$/i.exec(text) || [];
  if (port) return { port, kind: kind.toUpperCase(), line: line.toUpperCase(), reversed: /^(i|1)/i.test(mode) };
  const vox = /^VOX:(\d+)(:|$)/i.exec(text);
  return vox && { vox: Number(vox[1]) };
}
const portName = (p) => shortPort(p.names.at(-1));
const portLabel = (p) => (p.names[0] === RADIO ? plainName(RADIO) : [p.label || portName(p), p.label && portName(p), !p.allowed && tr('no permission')].filter(Boolean).join(', '));

function wirePicker(s, now, common, editor) {
  if (!found) return null;
  const w = now ? wire(now) : {}, dir = s.key === 'COS' ? 'in' : 'out';
  if (!w || (w.vox && s.key !== 'COS') || free.has(editor.id(s))) return typed(s, now, common, editor);
  // A radio takes no other signal than its own transmitter.
  const groups = found.ports.filter((p) => p.names[0] !== RADIO || ['PTT', 'COS'].includes(s.key)).map((p) => {
    // Keep the name that is set if the port has several.
    const name = p.names.includes(w.port) ? w.port : p.names[0], kind = name.split(':')[0];
    const lines = WIRES[kind][dir];
    const all = name === w.port && !lines.includes(w.line) ? [...lines, w.line] : lines;
    return [portLabel(p), all.map((l) => [`${name}:${l}`, name === RADIO ? plainName(name) : `${portName(p)}: ${l}`])];
  });
  if (w.port && !found.ports.some((p) => p.names.includes(w.port))) groups.unshift([tr('Set, but not found now'), [[`${w.port}:${w.line}`, `${shortPort(w.port)}: ${w.line}`]]]);
  const first = [['', tr('Not used')], ...(s.key === 'COS' ? [['VOX', tr('By loudness (VOX)')]] : [])];
  const chosen = w.port ? `${w.port}:${w.line}` : w.vox ? 'VOX' : '';
  const loud = (percent) => `VOX:${Math.max(1, Math.min(FULL, Math.round(percent * FULL / 100)))}:VOX:N`;
  return h('div.value.parts', null,
    choose(s, common, editor, [[null, first], ...groups], chosen, (v) => editor.set(s, v === 'VOX' ? loud(5) : v && `${v}:${w.reversed ? 'I' : 'N'}`)),
    w.port && w.kind !== 'USRP' ? h('label.check', null, h('input', { type: 'checkbox', checked: w.reversed, 'data-key': `${common['data-key']}r`, onchange: (ev) => editor.set(s, `${chosen}:${ev.target.checked ? 'I' : 'N'}`) }), tr('Reversed')) : null,
    w.vox ? [h('span', null, tr('from')), h('input', { type: 'text', inputmode: 'decimal', 'aria-label': tr('Loudness in percent'), 'data-key': `${common['data-key']}v`, value: String(Math.round(w.vox * 1000 / FULL) / 10),
      onchange: (ev) => { const n = Number(ev.target.value.replace(',', '.')); if (n > 0) editor.set(s, loud(n)); } }), h('span.unit', null, '%')] : null);
}

const editor = () => new Settings({ load: () => call('settings'), save: (changes) => call('save_settings', { changes }), pickers: { device: devicePicker, wire: wirePicker } });
const settings = editor();

const lamp = (s) => (s.transmitting ? 'tx' : s.state === 'online' ? 'rx' : s.work ? 'warn' : null);

function side(s, at) {
  const item = (name, shape, text, extra) => h('a', { href: name ? link(name) : '#/', 'aria-current': at === name ? 'page' : null }, icon(shape), h('span', null, text), extra);
  return h('nav.nav', { 'aria-label': tr('Station') },
    s.setup ? h('a', { href: link('setup'), 'aria-current': !at || at === 'setup' ? 'page' : null }, icon('radio'), h('span', null, tr('Setup')))
      : item('', 'radio', tr('Station'), h('i.lamp', { class: lamp(s), 'aria-hidden': 'true' })),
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
  if (s.transmitting) return air({ kind: 'tx', what: s.from_browser ? tr('From the browser to the server') : tr('From the radio to the server'), who: s.callsign, from: s.room, secs: s.over_secs, limit: s.limit || 300 });
  if (s.receiving) return air({ kind: 'rx', what: tr('From the server to the radio'), who: s.receiving.callsign || tr('Unknown'), from: describe(s.receiving), secs: s.over_secs, limit: s.limit || 300 });
  const c = connection(s);
  return air({ what: s.state === 'online' ? s.room : c.text, who: s.state === 'online' ? (s.carrier ? tr('Signal on the radio') : tr('Quiet')) : tr('Off the air'), from: c.place });
}

/** What keeps the station from working, and where to change it; or only what belongs to one step. */
function problems(s, only) {
  return [
    s.problem && s.state !== 'online' && ['server', message(s.problem)],
    s.sound_problem && ['sound', tr('Sound: {0}', message(s.sound_problem))],
    s.broken.length > 0 && ['radio', tr('The device for {0} does not respond.', s.broken.join(', '))],
  ].filter((p) => p && (!only || p[0] === only)).map(([step, text]) => h('p.note.bad', { role: 'status' }, h('span.grow', null, text),
    only ? null : h('a', { href: link('setup', step) }, tr('Change'))));
}

const meter = (s) => {
  const percent = Math.round(Math.min(s.level, 100));
  return h('div.field', null, h('span', null, tr('Sound from the receiver')),
    h('progress.meter', { max: 100, value: percent, class: percent > 95 ? 'loud' : null, 'aria-label': tr('Sound from the receiver') }));
};
const signal = (s) => h('span.tag', { class: s.ptt_on ? 'tx' : s.carrier ? 'rx' : null }, s.ptt_on ? tr('transmitter on') : s.carrier ? tr('signal') : tr('no signal'));

/** Listening and talking with the browser. The button works like the one of a radio. */
/** `live`: the page itself knows the state, not the program. */
const toggle = (label, help, on, set, disabled, live) => h('label.check', null,
  h('input.switch', { type: 'checkbox', role: 'switch', 'data-live': live, checked: on, disabled, onchange: (ev) => set(ev.target.checked) }),
  h('span', null, label, help ? h('div.soft.small', null, help) : null));
const remote = (method) => (on) => act(() => call(method, { on }));

function talking(s) {
  const label = { wait: tr('Wait…'), on: tr('On the air') }[voice.talk] || tr('Hold to talk');
  return h('section.panel.voice', { 'aria-label': tr('Voice in this browser') }, h('div.pad.row', null,
    toggle(tr('Listen here'), '', voice.listening, listen, false, true),
    toggle(tr('Microphone'), barred(), !!voice.mic, microphone, !!barred(), true),
    voice.mic === 'on' ? [
      h('progress.meter', { id: 'mic-level', max: 100, value: voice.level, 'aria-label': tr('Microphone') }),
      h('button.talk', { type: 'button', class: voice.talk === 'on' ? 'on' : null, disabled: s.state !== 'online',
        onpointerdown: (ev) => { if (ev.button === 0) { ev.target.setPointerCapture(ev.pointerId); press(ev.pointerId); } },
        onkeydown: (ev) => { if (ev.key === ' ' || ev.key === 'Enter') { ev.preventDefault(); if (!ev.repeat) press(ev.key); } }, oncontextmenu: (ev) => ev.preventDefault() }, label)] : null));
}

function station(s) {
  const c = connection(s);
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
    talking(s),
    problems(s),
    s.notice ? h('p.note', null, h('strong', null, tr('Notice of the room:')), s.notice) : null,
    h('div.pair', null,
      h('section.panel', { 'aria-label': tr('In the room') }, h('div.bar', null, h('h2', null, tr('In the room')), h('span.soft.num', null, s.state === 'online' && s.count !== null ? String(s.count) : '')),
        table([tr('Who'), tr('State'), h('th', { scope: 'col', 'aria-label': tr('Actions') })], people, s.state === 'online' ? (s.available ? tr('Nobody else is here.') : tr('The list is not received, see Settings, Protocol.')) : tr('Not connected.'))),
      h('div.stack', null,
        h('section.panel', { 'aria-label': tr('Radio') }, h('div.bar', null, h('h2', null, tr('Radio')), signal(s)),
          h('div.pad.stack', null, meter(s),
            toggle(tr('Use the transmitter'), s.ptt_wired ? '' : tr('Not set up in the settings.'), s.ptt, remote('ptt'), !s.ptt_wired),
            toggle(tr('Listen to the receiver'), '', s.cos, remote('cos')))),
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

// ---- first start

const test = (s) => h('div', null, h('button', { type: 'button', onclick: () => act(() => call('test_sound'), tr('Test sound is playing')) }, s.ptt && s.ptt_wired ? tr('Transmit a test sound') : tr('Play a test sound')));

function register() {
  const manager = setup.value('Manager.ManagerAddress');
  ask({
    title: tr('Request a password?'), ok: tr('Request password'),
    text: tr('The system manager {0} gets your callsign, name, e-mail address, place, band and description, and sends the password by e-mail.', manager),
    onok: async () => {
      if (setup.settings.changes.size) {
        await setup.settings.save([...setup.settings.changes.values()].map(({ section, key, value }) => ({ section, key, value })));
      }
      await call('register');
      toast(tr('The password is on its way to your mailbox.'));
    },
  });
}

const setup = new Assistant({
  settings: editor(),
  poll: look,
  steps: [
    {
      name: 'station', title: tr('Station'), text: tr('This is what others see about you.'),
      keys: (v) => ['Auth.ClientType', 'Auth.Callsign', 'Auth.OperatorName', 'Auth.Country', 'Auth.City', ...(v('Auth.ClientType') === 'GATEWAY' ? ['Auth.BandChannel'] : []), 'Auth.Description'],
      needed: (v) => ['Auth.Callsign', 'Auth.Country', 'Auth.City', ...(v('Auth.ClientType') === 'GATEWAY' ? ['Auth.BandChannel'] : [])],
    },
    {
      name: 'server', title: tr('Server and account'), text: tr('The operator of the server tells you its address and the names of the rooms.'),
      keys: ['Server.ServerAddress', 'Server.ServerPort', 'Server.Network', 'Auth.EMailAddress', 'Auth.Password'],
      needed: ['Server.ServerAddress', 'Server.ServerPort', 'Auth.EMailAddress', 'Auth.Password'],
      labels: { 'Server.ServerAddress': tr('Server address') },
      body: () => h('div.pad.row', null, h('span.soft.grow', null, tr('No account in the FRN network yet, or password forgotten?')), h('button', { type: 'button', onclick: register }, tr('Request a password…'))),
    },
    {
      name: 'sound', title: tr('Sound'), text: tr('Choose where the radio is connected. A device that you plug in now appears by itself.'), live: true,
      keys: ['Audio.InDevice', 'Audio.InGainK', 'Audio.OutDevice', 'Audio.OutGainK'],
      needed: ['Audio.InDevice', 'Audio.OutDevice'],
      labels: { 'Audio.InDevice': tr('Sound from the radio'), 'Audio.InGainK': tr('Gain from the radio'), 'Audio.OutDevice': tr('Sound to the radio'), 'Audio.OutGainK': tr('Gain to the radio') },
      body: (s) => h('div.pad.stack', null, problems(s, 'sound'), meter(s), h('p.soft.small', null, tr('Speech should reach about the middle and never the end.')), test(s)),
    },
    {
      name: 'radio', title: tr('Radio control'), text: tr('How the computer switches the transmitter on, and how it notices that somebody talks on the radio.'), live: true,
      keys: ['Radio.PTT', 'Radio.COS'],
      labels: { 'Radio.PTT': tr('Switches the transmitter (PTT)'), 'Radio.COS': tr('Reports a signal (COS)') },
      body: (s) => h('div.pad.stack', null, problems(s, 'radio'),
        found?.ports.some((p) => !p.allowed) ? h('p.note', null, tr('This program may not use some of the devices. The README says how to allow it.')) : null,
        h('div.row', null, h('span', null, tr('Now:')), signal(s)),
        [setup.value('Radio.PTT'), setup.value('Radio.COS')].every((w) => !w || wire(w)?.kind === 'USRP') ? null : h('p.soft.small', null, tr('If the radio transmits all the time, or shows a signal when it is quiet, change “Reversed”.')),
        meter(s), test(s)),
    },
    {
      name: 'connect', title: tr('Connect'),
      body: (s) => [
        h('dl.facts.pad', null, [[tr('Station'), s.callsign], [tr('Server'), tr('{0}, port {1}', setup.value('Server.ServerAddress'), setup.value('Server.ServerPort'))], [tr('Room'), setup.value('Server.Network') || tr('Default of the server')]]
          .map(([k, v]) => [h('dt', null, k), h('dd', null, v)])),
        s.setup ? null : h('div.pad.stack', null,
          s.state === 'online' ? h('p.note.good', { role: 'status' }, problems(s).length ? tr('Connected') : tr('Connected. The station is ready.')) : h('p', { role: 'status' }, connection(s).text),
          problems(s),
          h('p.soft', null, tr('From now on start the client with “frn-client run”, or in the background with “frn-client daemon”.'))),
      ],
      end: (s) => (s.setup || !s.work
        ? h('button.main', { type: 'button', onclick: () => setup.finish(() => (s.setup ? call('finish_setup') : call('work', { on: true }))) }, tr('Connect'))
        : h('a.button.main', { href: '#/' }, tr('To the station'))),
    },
  ],
});

let last;
run({
  title: 'FRN Client',
  poll: async () => (last = await call('overview')),
  side,
  page: (parts) => {
    if (parts[0] === 'setup' || (!parts[0] && last?.setup)) return setup.page(parts);
    if (parts[0] === 'settings') {
      return {
        open: () => Promise.all([settings.open(), look(true)]), poll: () => look(),
        view: () => [h('div.head', null, h('h1', null, tr('Settings')), assistantLink()), settings.view()],
      };
    }
    if (parts[0] === 'moderation') return { view: moderation };
    return { view: station };
  },
});
