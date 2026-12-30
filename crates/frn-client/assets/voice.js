// Voice in the browser: plays what the station hears, and talks through it.
import { tr, message, toast, render } from './ui.js';

const RATE = 8000, BLOCK = 320; // 40 ms
const DELAY = 0.25; // seconds in reserve against an uneven network

/** Streaming converter between sample rates, with a windowed sinc. */
class Resampler {
  constructor(from, to) {
    this.step = from / to;
    const cut = Math.min(1 / this.step, 1) * 0.95, half = Math.ceil(16 / cut), len = 2 * half;
    this.phases = 128;
    this.rows = Array.from({ length: this.phases + 1 }, (_, p) => {
      const row = Float32Array.from({ length: len }, (_v, i) => {
        const x = i - (half - 1) - p / this.phases, t = x / half;
        if (Math.abs(t) >= 1) return 0;
        const a = Math.PI * x * cut, w = Math.PI * t;
        return (Math.abs(a) < 1e-9 ? 1 : Math.sin(a) / a) * (0.42 + 0.5 * Math.cos(w) + 0.08 * Math.cos(2 * w));
      });
      const sum = row.reduce((a, b) => a + b, 0);
      return row.map((v) => v / sum);
    });
    this.len = len;
    this.rest = new Float32Array(len);
    this.pos = 0;
  }
  run(input) {
    const all = new Float32Array(this.rest.length + input.length), out = [];
    all.set(this.rest);
    all.set(input, this.rest.length);
    while (Math.floor(this.pos) + this.len <= all.length) {
      const at = Math.floor(this.pos), row = this.rows[Math.round((this.pos - at) * this.phases)];
      let sum = 0;
      for (let i = 0; i < this.len; i++) sum += all[at + i] * row[i];
      out.push(sum);
      this.pos += this.step;
    }
    const used = Math.min(Math.floor(this.pos), all.length);
    this.rest = all.slice(used);
    this.pos -= used;
    return out;
  }
}

export const voice = { listening: false, mic: null, talk: null, level: 0 };
let context, socket, retry, up, down, next = 0, pending = [], pressed = false, track;

const wanted = () => voice.listening || voice.mic === 'on';
const send = (data) => { if (socket?.readyState === WebSocket.OPEN) socket.send(data); };

/** Has to be called while a click is handled, or the browser stays silent. */
function wake() {
  context ??= new AudioContext();
  context.resume();
  up ??= new Resampler(RATE, context.sampleRate);
}

// ---- connection to the station

function connect() {
  clearTimeout(retry);
  if (socket || !wanted()) return;
  const at = new URL('api/stream', document.baseURI);
  at.protocol = at.protocol.replace('http', 'ws');
  const s = new WebSocket(at);
  socket = s;
  s.binaryType = 'arraybuffer';
  s.onopen = () => { if (voice.listening) s.send('listen'); };
  s.onmessage = ({ data }) => (typeof data === 'string' ? told(JSON.parse(data)) : play(new Int16Array(data)));
  s.onclose = () => {
    if (socket !== s) return;
    socket = null;
    if (voice.talk) told({ talk: 'off', why: 'The program does not answer.' });
    if (wanted()) retry = setTimeout(connect, 2000);
  };
}
function follow() {
  if (wanted()) return connect();
  clearTimeout(retry);
  const s = socket;
  socket = null;
  s?.close();
}

function told({ talk, why }) {
  // The answer to an earlier press must not end this one.
  if (talk === 'off') pressed = false;
  voice.talk = talk === 'off' ? null : talk;
  if (why) toast(message(why), true);
  render();
}

// ---- listening

function play(pcm) {
  if (!voice.listening) return;
  const sound = up.run(Float32Array.from(pcm, (v) => v / 32768));
  if (!sound.length) return;
  const buffer = context.createBuffer(1, sound.length, context.sampleRate), source = context.createBufferSource();
  buffer.copyToChannel(Float32Array.from(sound), 0);
  source.buffer = buffer;
  source.connect(context.destination);
  if (next < context.currentTime) next = context.currentTime + DELAY;
  // The clocks of both computers differ; do not fall behind for ever.
  if (next > context.currentTime + 4 * DELAY + 1) return;
  source.start(next);
  next += buffer.duration;
}

export function listen(on) {
  voice.listening = on;
  if (on) wake();
  send(on ? 'listen' : 'deaf');
  follow();
  render();
}

// ---- talking

/** Why this page cannot have the microphone, if so. */
export const barred = () => (isSecureContext && navigator.mediaDevices ? '' : tr('The browser gives the microphone only to pages with HTTPS, or on the computer itself.'));

export async function microphone(on) {
  if (!on) return close();
  if (voice.mic) return;
  wake();
  voice.mic = 'asking';
  render();
  try {
    const stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true } });
    [track] = stream.getAudioTracks();
    track.onended = close;
    await context.audioWorklet.addModule('mic.js');
    const source = context.createMediaStreamSource(stream), node = new AudioWorkletNode(context, 'mic', { channelCount: 1, channelCountMode: 'explicit' });
    track.stopAll = () => { source.disconnect(); node.disconnect(); node.port.onmessage = null; };
    down = new Resampler(context.sampleRate, RATE);
    pending = [];
    node.port.onmessage = ({ data }) => recorded(data);
    // Silent, but only connected nodes run in every browser.
    source.connect(node).connect(context.destination);
    voice.mic = 'on';
    follow();
  } catch (e) {
    close();
    toast(e.name === 'NotAllowedError' ? tr('The browser does not allow the microphone. Change that in the settings of this page in the browser.')
      : e.name === 'NotFoundError' ? tr('No microphone was found.') : tr('The microphone does not work: {0}', e.message), true);
  }
  render();
}
function close() {
  release();
  track?.stopAll?.();
  track?.stop();
  track = null;
  voice.mic = null;
  voice.level = 0;
  follow();
  render();
}

function recorded(sound) {
  pending.push(...down.run(sound));
  while (pending.length >= BLOCK) {
    const b = pending.splice(0, BLOCK);
    voice.level = Math.round(100 * Math.max(...b.map(Math.abs)));
    const e = document.getElementById('mic-level');
    if (e) e.value = Math.min(voice.level, 100);
    if (pressed) send(Int16Array.from(b, (v) => Math.max(-1, Math.min(1, v)) * 32767));
  }
}

export function press() {
  if (pressed || voice.mic !== 'on') return;
  if (socket?.readyState !== WebSocket.OPEN) return toast(tr('The program does not answer.'), true);
  pressed = true;
  pending = [];
  voice.talk = 'wait';
  send('talk');
  render();
}
export function release() {
  if (!pressed) return;
  pressed = false;
  send('end');
}
// Whatever takes the page away also lets go of the button.
addEventListener('blur', release);
addEventListener('hashchange', release);
addEventListener('pagehide', release);
document.addEventListener('visibilitychange', () => { if (document.hidden) release(); });
