// A visit in this browser: joining, the picture, and its end. The words
// are the apps' own, from the Rust they run (`say`); the connection and
// the decoders are the worker's (worker.js); what the guest does is read
// by hands.js and pads.js.

import init, { say, shownText } from './pace_web.js';
import { Hands } from './hands.js';
import { Pads } from './pads.js';

const $ = (id) => document.getElementById(id);
const heard = (text) => JSON.parse(text);

// Trusted Types: the page's headers let a script start only from an
// address this policy made, and it makes them for this page's own files
// alone. A browser without Trusted Types is held by the headers'
// script-src, which says the same.
const scripts = globalThis.trustedTypes?.createPolicy('pace-remote', {
  createScriptURL: (url) => {
    if (new URL(url).origin !== location.origin) throw new TypeError('not one of this page\'s scripts');
    return url;
  },
}) ?? { createScriptURL: (url) => url };
const script = (path) => scripts.createScriptURL(new URL(path, import.meta.url).href);
let worker;
let visit;
let ready;

/** Fetches what a visit needs before it is asked for. */
export function prepare() {
  ready ??= init().then(() => {
    worker = new Worker(script('./worker.js'), { type: 'module' });
    const canvas = $('picture').transferControlToOffscreen();
    worker.postMessage({ type: 'canvas', canvas }, [canvas]);
    worker.addEventListener('message', ({ data }) => visit?.told(data));
  });
  return ready;
}

/** Shows the invite's form, for the computer `link` names. */
export async function watch({ link, places }) {
  await prepare();
  visit ??= new Visit(link, places);
  visit.form();
}

/** A place that is on a local network, or on this device: a browser may
    ask before a page reaches one. */
const isLocal = (at) => /^(10\.|127\.|192\.168\.|169\.254\.|172\.(1[6-9]|2\d|3[01])\.|100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7])\.|::1$|f[cd]|fe80)/i.test(at)
  || at === 'localhost';

/** How the browser's person answered about the local network: 'granted',
    'denied', 'prompt', or nothing where no browser asks. */
async function localLeave() {
  for (const name of ['local-network', 'local-network-access']) {
    try {
      return (await navigator.permissions.query({ name })).state;
    } catch { /* not a permission this browser knows */ }
  }
  return undefined;
}

class Visit {
  constructor(link, places) {
    this.link = link;
    // A browser asks before a page from the internet reaches a device on
    // a local network; a page that is itself local asks nobody.
    this.local = places.some(isLocal) && !isLocal(location.hostname);
    // The owner's name for it, from the link: words like any other machine's.
    this.computer = shownText(new URLSearchParams(link.slice(link.indexOf('?'))).get('name') || '', 40).trim();
    this.live = false;
    this.seat = { controller: false, keyboard_mouse: false };
    this.muted = false;
    this.act = (act) => worker.postMessage({ type: 'do', ...act });
    this.hands = new Hands($('picture'), $('typing'), () => this.sees(), (act) => {
      if (act.act === 'move' || act.x !== undefined) $('pointer').hidden = true;
      if (this.live) this.act(act);
    });
    this.pads = new Pads(this.act, (name) => this.padChanged(name));

    $('join-title').textContent = say('join-title', '', '', 0);
    $('name-label').textContent = say('name-label', '', '', 0);
    $('name').placeholder = say('name-placeholder', '', '', 0);
    try { $('name').value = localStorage.getItem('pace-guest-name') || ''; } catch { /* kept nowhere */ }
    $('name').addEventListener('input', () => this.hint());
    this.hint();
    $('step-join').addEventListener('submit', (event) => { event.preventDefault(); this.join(); });
    $('back').addEventListener('click', () => this.step('step-choose'));
    $('stop').addEventListener('click', () => { worker.postMessage({ type: 'leave' }); this.form(); });
    $('leave').addEventListener('click', () => this.leave());
    $('banner-leave').addEventListener('click', () => this.leave());
    $('banner-again').addEventListener('click', () => worker.postMessage({ type: 'retry' }));
    $('panel-close').addEventListener('click', () => this.put());
    $('panel-again').addEventListener('click', () => { this.put(); this.join(); });
    this.bar();
  }

  // ---- Joining ----

  step(name) {
    for (const id of ['step-choose', 'step-join', 'step-wait']) $(id).hidden = id !== name;
  }

  async form(problem) {
    this.step('step-join');
    $('problem').hidden = !problem;
    if (problem) {
      $('problem').querySelector('strong').textContent = problem.title;
      $('problem').querySelector('span').textContent = problem.detail;
    }
    $('name').focus();
    this.leave_ = this.local ? await localLeave() : undefined;
    const name = this.computer || 'The computer';
    $('local').hidden = !['prompt', 'denied'].includes(this.leave_);
    $('local').textContent = this.leave_ === 'denied'
      ? `${name} is on your local network, and this browser keeps this page from reaching it. Allow Local Network Access for this site in the browser's site settings, then choose Join.`
      : `${name} is on your local network. Your browser asks whether this page may reach devices there: choose Allow.`;
  }

  hint() {
    $('name-hint').textContent = say('name-hint', $('name').value.trim(), '', 0);
    $('name-hint').classList.remove('wrong');
  }

  join() {
    const name = $('name').value.trim();
    if (!name) {
      $('name-hint').textContent = say('name-missing', '', '', 0);
      $('name-hint').classList.add('wrong');
      $('name').focus();
      return;
    }
    try { localStorage.setItem('pace-guest-name', name); } catch { /* kept nowhere */ }
    // Sound may start only from something its person did: this is it.
    this.openSound();
    $('waiting').textContent = say('asking', this.computer, '', 0);
    this.step('step-wait');
    worker.postMessage({
      type: 'join',
      link: this.link,
      name: `${name} (${browser()})`,
      prompting: this.leave_ === 'prompt',
      screen: { ...size(), fps: 60, metered: navigator.connection?.saveData === true || navigator.connection?.type === 'cellular' },
    });
  }

  openSound() {
    if (this.audio) { this.audio.resume(); return; }
    this.audio = new AudioContext({ sampleRate: 48000, latencyHint: 'interactive' });
    this.audio.resume();
    this.audio.audioWorklet.addModule(script('./sound.js')).then(() => {
      const speaker = new AudioWorkletNode(this.audio, 'pace-speaker', { numberOfInputs: 0, outputChannelCount: [2] });
      const { port1, port2 } = new MessageChannel();
      speaker.port.postMessage({ port: port1 }, [port1]);
      worker.postMessage({ type: 'speaker', port: port2 }, [port2]);
      this.volume = new GainNode(this.audio, { gain: this.muted ? 0 : 1 });
      speaker.connect(this.volume).connect(this.audio.destination);
    }, () => { /* this browser plays none: the picture goes on */ });
  }

  // ---- What the worker says ----

  told(message) {
    const act = {
      asking: () => { if (!this.live) $('waiting').textContent = message.words; },
      seat: () => this.seated(message),
      welcome: () => this.welcomed(message),
      size: () => {
        this.picture = { width: message.width, height: message.height };
        this.layout();
      },
      pictured: () => {
        this.pictured = true;
        if (!this.hiddenBy) this.panel(null);
      },
      unseen: () => this.unseen(message.unseen),
      cursor: () => this.cursor(message),
      pointer: () => this.pointer(message),
      rumble: () => this.pads.rumble(message),
      notice: () => this.notice(message.title, message.detail),
      asking_owner: () => {},
      statistics: () => this.statistics(message),
      quiet: () => this.quiet(message.said),
      'no-picture': () => {
        if (this.hiddenBy || !this.live) return;
        if (message.said) this.panel(message.said);
        else if (this.pictured) this.panel(null);
      },
      reconnecting: () => this.banner(message.said, true, message.attempting),
      ended: () => this.ended(message),
    }[message.type];
    act?.();
  }

  seated({ seat, label, detail, first }) {
    const was = this.seat;
    this.seat = seat;
    $('seat').textContent = label;
    $('seat').title = detail;
    this.allow();
    if (!first && (was.controller !== seat.controller || was.keyboard_mouse !== seat.keyboard_mouse)) {
      this.notice(label, detail);
    }
  }

  allow() {
    const hands = this.live && this.seat.keyboard_mouse;
    this.hands.allow(hands);
    if (hands && this.shapeCss) $('picture').style.cursor = this.shapeCss;
    $('type').hidden = !hands || !matchMedia('(any-pointer: coarse)').matches;
    $('grab').hidden = !hands || !document.body.requestPointerLock;
    if (!hands) $('picture').style.cursor = '';
  }

  welcomed(message) {
    this.pictured = false;
    this.computer = message.computer;
    this.live = true;
    this.controllersOff = message.controllers_off;
    $('who').textContent = message.computer;
    $('picture').setAttribute('aria-label', `${message.computer}'s screen`);
    this.picture ??= { width: message.width, height: message.height };
    document.title = `${message.computer} · Pace Remote`;
    $('page').inert = true;
    $('stage').hidden = false;
    document.documentElement.classList.add('watching');
    this.banner(null);
    this.layout();
    this.allow();
    this.unseen(message.unseen);
    if (!message.unseen && !this.pictured) this.panel({ title: `Connecting to ${message.computer}…`, detail: '' }, { working: true });
    this.pads.start();
    this.pads.again();
    this.show();
    $('picture').focus({ preventScroll: true });
    $('sound').hidden = !message.sound;
    if (document.hidden) this.act({ act: 'hidden', hidden: true });
  }

  /** The computer shows a screen this guest may not see, or again one it
      may. */
  unseen(said) {
    this.hiddenBy = said;
    this.panel(said);
  }

  quiet(said) {
    this.banner(said);
    $('lamp').classList.toggle('waiting', Boolean(said));
  }

  ended({ refused, said, problem, otherBuild, cannot, unreached }) {
    const was = this.live;
    if (document.fullscreenElement) document.exitFullscreen();
    this.live = false;
    this.pads.stop();
    this.allow();
    this.banner(null);
    const computer = this.computer || 'The computer';
    if (cannot) {
      this.form({ title: 'This browser can\'t show the picture.', detail: 'It has no video decoder Pace Remote can use. Open the invite in Pace Remote.' });
    } else if (problem && !was) {
      if (unreached && this.leave_ === 'prompt') {
        localLeave().then((state) => this.form(state === 'denied' ? undefined : problem));
      } else {
        this.form(problem);
      }
    } else {
      const words = otherBuild !== undefined
        ? { title: `Couldn't read what ${computer} sent`, detail: `It has Pace Remote ${otherBuild}, which this page can't talk to. Update ${computer}, then join again.` }
        : problem ?? heard(say(refused ? 'ended-refused' : 'ended-said', computer, said ?? '', 0));
      this.put();
      if (was) {
        $('stage').hidden = false;
        this.panel(words, { close: true, again: words.again });
      } else {
        this.form(words);
      }
    }
  }

  /** The guest leaves: the invite waits a while for it to come back. */
  leave() {
    worker.postMessage({ type: 'leave' });
    if (document.fullscreenElement) document.exitFullscreen();
    this.live = false;
    this.pads.stop();
    this.allow();
    this.banner(null);
    const words = heard(say('ended-left', this.computer, '', 0));
    this.panel(words, { close: true, again: words.again });
  }

  /** Puts the visit away, back to the invite. */
  put() {
    this.panel(null);
    this.picture = undefined;
    $('stage').hidden = true;
    $('page').inert = false;
    $('statistics').hidden = true;
    document.documentElement.classList.remove('watching');
    this.step('step-choose');
  }

  // ---- The picture ----

  /** Where the picture is in the window: whole, in its own shape. */
  sees() { return this.at ?? { left: 0, top: 0, width: innerWidth, height: innerHeight }; }

  layout() {
    const { width, height } = this.picture ?? { width: 16, height: 9 };
    const stage = $('stage').getBoundingClientRect();
    const part = Math.min(stage.width / width, stage.height / height);
    const [w, h] = [width * part, height * part];
    this.at = { left: (stage.width - w) / 2, top: (stage.height - h) / 2, width: w, height: h };
    const { style } = $('picture');
    [style.left, style.top, style.width, style.height] = ['left', 'top', 'width', 'height'].map((k) => `${this.at[k]}px`);
    this.part = part;
  }

  cursor({ width, height, hot_x: hotX, hot_y: hotY, rgba }) {
    const shape = $('pointer');
    shape.width = width;
    shape.height = height;
    shape.getContext('2d').putImageData(new ImageData(new Uint8ClampedArray(rgba), width, height), 0, 0);
    this.hot = { x: hotX, y: hotY };
    // As the browser's own pointer it moves with no delay. The shape is in
    // the computer's pixels, and is drawn as large as the picture is.
    const scale = Math.max(this.part ?? 1, 1 / devicePixelRatio);
    const [w, h] = [width, height].map((v) => Math.max(1, Math.min(128, Math.round(v * scale))));
    const drawn = new OffscreenCanvas(w, h);
    drawn.getContext('2d').drawImage(shape, 0, 0, w, h);
    drawn.convertToBlob().then((blob) => {
      if (this.shape) URL.revokeObjectURL(this.shape);
      this.shape = URL.createObjectURL(blob);

      const [x, y] = [hotX, hotY].map((v) => Math.round(v * scale));
      this.shapeCss = `url(${this.shape}) ${Math.min(x, w - 1)} ${Math.min(y, h - 1)}, default`;
      if (this.live && this.seat.keyboard_mouse) $('picture').style.cursor = this.shapeCss;
    });
  }

  /** The computer's own pointer, while another device moves it. */
  pointer({ shown, x, y }) {
    const pointer = $('pointer');
    pointer.hidden = !shown || !this.hot;
    if (pointer.hidden) return;
    const { left, top, width, height } = this.sees();
    pointer.style.transform = `translate(${left + x * width}px, ${top + y * height}px) scale(${this.part}) translate(${-this.hot.x}px, ${-this.hot.y}px)`;
  }

  // ---- The Session Bar and what stands over the picture ----

  bar() {
    const press = (id, act) => $(id).addEventListener('click', () => {
      act();
      if (this.live) $('picture').focus({ preventScroll: true });
    });
    press('full', async () => {
      if (document.fullscreenElement) { await document.exitFullscreen(); return; }
      await $('stage').requestFullscreen?.({ navigationUI: 'hide' });
      // Where the browser can, every key goes to the computer too.
      navigator.keyboard?.lock?.().catch(() => {});
    });
    $('full').hidden = !$('stage').requestFullscreen;
    document.addEventListener('fullscreenchange', () => {
      const full = Boolean(document.fullscreenElement);
      const label = full ? 'Exit Full Screen' : 'Full Screen';
      $('full').querySelector('use').setAttribute('href', full ? '#i-unfull' : '#i-full');
      $('full').title = label;
      $('full').setAttribute('aria-label', label);
      this.layout();
    });
    press('grab', () => $('picture').requestPointerLock());
    $('type').addEventListener('click', () => $('typing').focus());
    press('sound', () => {
      this.muted = !this.muted;
      if (this.volume) this.volume.gain.value = this.muted ? 0 : 1;
      this.audio?.resume();
      $('sound').setAttribute('aria-pressed', String(!this.muted));
      $('sound').title = this.muted ? 'Sound Off' : 'Sound';
      $('sound').querySelector('use').setAttribute('href', this.muted ? '#i-mute' : '#i-sound');
    });
    press('pads', () => this.notice(this.padName ?? 'Controllers', this.controllersOff
      ?? (this.seat.controller ? 'It plays on the computer you\'re watching.' : $('seat').title)));
    press('stats', () => {
      const open = $('statistics').hidden;
      $('statistics').hidden = !open;
      $('stats').setAttribute('aria-expanded', String(open));
    });
    const stage = $('stage');
    const near = (e) => e.clientY < 72 || $('bar').contains(e.target);
    stage.addEventListener('pointermove', (e) => { if (near(e) && !this.hands.locked) this.show(); });
    $('handle').addEventListener('click', () => this.show());
    $('bar').addEventListener('focusin', () => this.show());
    new ResizeObserver(() => {
      this.layout();
      clearTimeout(this.sizing);
      this.sizing = setTimeout(() => { if (this.live) this.act({ act: 'display', ...size() }); }, 400);
    }).observe(stage);
    document.addEventListener('visibilitychange', () => {
      if (this.live) this.act({ act: 'hidden', hidden: document.hidden });
    });
    addEventListener('pagehide', () => worker.postMessage({ type: 'leave' }));
  }

  /** Brings the bar in, and puts it away again when the pointer has left
      it a while. */
  show() {
    $('stage').classList.add('bar');
    clearTimeout(this.away);
    this.away = setTimeout(() => {
      if ($('bar').matches(':hover, :has(:focus-visible)') || !$('statistics').hidden || this.live === false) this.show();
      else $('stage').classList.remove('bar');
    }, 4000);
  }

  banner(said, again = false, attempting = false) {
    $('banner').hidden = !said;
    if (!said) { $('lamp').classList.remove('waiting'); return; }
    this.show();
    $('lamp').classList.add('waiting');
    $('banner').querySelector('strong').textContent = said.title;
    $('banner').querySelector('p span').textContent = said.detail;
    $('banner-again').hidden = !again;
    $('banner-again').disabled = attempting;
    $('banner-again').textContent = attempting ? 'Connecting…' : 'Reconnect Now';
    $('delay').textContent = '– ms';
  }

  panel(said, { working = false, close = false, again = false } = {}) {
    $('panel').hidden = !said;
    if (!said) return;
    $('panel').querySelector('h2').textContent = said.title;
    $('panel').querySelector('p').textContent = said.detail;
    $('panel').querySelector('p').hidden = !said.detail;
    $('panel').querySelector('.spinner').hidden = !working;
    $('panel').querySelector('.actions').hidden = !close && !again;
    $('panel-close').hidden = !close;
    $('panel-close').className = again ? 'btn btn-secondary' : 'btn btn-primary';
    $('panel-again').hidden = !again;
    $('panel-again').textContent = say('join-again', '', '', 0);
    if (again || close) (again ? $('panel-again') : $('panel-close')).focus();
  }

  notice(title, detail) {
    $('notice').querySelector('strong').textContent = title;
    $('notice').querySelector('span').textContent = detail;
    $('notice').hidden = false;
    clearTimeout(this.noticed);
    this.noticed = setTimeout(() => { $('notice').hidden = true; }, 4000 + 40 * detail.length);
  }

  padChanged(name) {
    this.padName = name ?? undefined;
    $('pads').hidden = !name;
    if (name && this.controllersOff) this.notice(name, this.controllersOff);
  }

  statistics(s) {
    if (s.delayMs !== null) this.delay = s.delayMs;
    if ($('banner').hidden) $('delay').textContent = this.delay === undefined ? '– ms' : `${Math.max(0, Math.round(this.delay))} ms`;
    const mbps = (kbps) => `${(kbps / 1000).toFixed(1)} Mb/s`;
    const rows = [
      ['Delay', this.delay === undefined ? '–' : `${this.delay.toFixed(1)} ms`],
      ['Round Trip', `${s.rttMs.toFixed(1)} ms`],
      ['Frame Rate', `${s.frames} fps`],
      ['Bitrate', mbps(s.bytes * 8 / 1000)],
      ['Codec', s.codec ?? '–'],
      ['Picture', this.picture ? `${this.picture.width} × ${this.picture.height}` : '–'],
      ['Rebuilt', `${s.rebuilt}`],
      ['Sent Again', `${s.resent}`],
    ];
    $('statistics').replaceChildren(...rows.flatMap(([name, value]) => {
      const [dt, dd] = [document.createElement('dt'), document.createElement('dd')];
      dt.textContent = name;
      dd.textContent = value;
      return [dt, dd];
    }));
  }
}

/** The window in physical pixels, and the display's scale. */
function size() {
  const stage = $('stage');
  const [width, height] = [stage.clientWidth || innerWidth, stage.clientHeight || innerHeight];
  return {
    width: Math.round(width * devicePixelRatio),
    height: Math.round(height * devicePixelRatio),
    scale: Math.round(devicePixelRatio * 100),
  };
}

/** What the computer's owner is told this is: "Chrome on Windows". */
function browser() {
  const ua = navigator.userAgent;
  const name = /Edg(e|A|iOS)?\//.test(ua) ? 'Edge'
    : /Firefox\/|FxiOS\//.test(ua) ? 'Firefox'
    : /OPR\//.test(ua) ? 'Opera'
    : /Chrome\/|CriOS\//.test(ua) ? 'Chrome'
    : /Safari\//.test(ua) ? 'Safari' : 'Browser';
  const on = /iPhone|iPod/.test(ua) ? 'iPhone'
    : /iPad/.test(ua) || (/Macintosh/.test(ua) && navigator.maxTouchPoints > 1) ? 'iPad'
    : /Android/.test(ua) ? 'Android'
    : /Windows/.test(ua) ? 'Windows'
    : /Macintosh/.test(ua) ? 'Mac'
    : /CrOS/.test(ua) ? 'Chromebook'
    : /Linux|X11/.test(ua) ? 'Linux' : '';
  return on ? `${name} on ${on}` : name;
}
