// The guest's connection and its decoders, off the page's own thread so a
// busy page never holds up a picture (docs/web.md).
//
// It connects straight to the computer the invite names, over WebTransport,
// and to nothing else. Every byte of Pace Remote's protocol is made and
// read by the Rust the apps run (`crates/pace-web`, compiled to
// `pace_web.js`); this file is the browser's half: connections, decoders
// and a canvas.

import init, {
  Exchange, Guest, Invite, Proof,
  certificateHash, constants, overForGood, pictureHash, recoveryProbes, samples, say, shownText,
} from './pace_web.js';

/** How long each place an invite names gets to answer, as in the apps. */
const PLACE_MS = 3000;
/** The same while the browser is asking its person about the local network. */
const ASKED_MS = 60000;
/** How long a guest that was in keeps trying to get back in. */
const OUT_MS = 90000;
/** The pauses between those tries. */
const PAUSES_MS = [0, 250, 500, 1000, 2000, 3000];

const tell = (type, more = {}, transfer = []) => postMessage({ type, ...more }, transfer);
/** Microseconds since 1970, on this browser's clock. */
const now = () => (performance.timeOrigin + performance.now()) * 1000;
const sleep = (ms) => new Promise((done) => { setTimeout(done, ms); });
const ready = init();
let known;

/** What the page's canvas is drawn on, and where its sound goes. */
let canvas;
let pen;
let speaker;
/** The visit under way, if any. */
let visit;

addEventListener('message', ({ data }) => {
  const act = {
    canvas: () => {
      canvas = data.canvas;
      pen = canvas.getContext('2d', { alpha: false, desynchronized: true });
    },
    speaker: () => { speaker = data.port; },
    join: () => {
      visit?.leave();
      visit = new Visit(data);
      visit.run();
    },
    leave: () => { visit?.leave(); visit = undefined; },
    retry: () => visit?.nudge?.(),
    do: () => visit?.live?.do(data),
  }[data.type];
  act?.();
});

// ---- What this browser can do ----

/** Decodes one sample picture. Resolves with whether it came at once. */
function shows(sample, hardware) {
  return new Promise((done) => {
    let timer;
    let decoder;
    const finish = (result) => {
      clearTimeout(timer);
      try { decoder?.close(); } catch { /* closed by its own error */ }
      done(result);
    };
    timer = setTimeout(() => finish(false), 2000);
    try {
      decoder = new VideoDecoder({
        output: (frame) => { frame.close(); finish(true); },
        error: () => finish(false),
      });
      decoder.configure({ codec: sample.name, optimizeForLatency: true, hardwareAcceleration: hardware });
      decoder.decode(new EncodedVideoChunk({ type: 'key', timestamp: 0, data: sample.data }));
    } catch { finish(false); }
  });
}

/** Whether the decoder takes an H.264 frame that refers back past ones it
    never had: every probe ends in the pictures it names. */
async function recovers() {
  for (const probe of recoveryProbes()) {
    const last = [];
    let decoder;
    try {
      decoder = new VideoDecoder({
        output: (frame) => { last.push(frame); if (last.length > 3) last.shift().close(); },
        error: () => {},
      });
      decoder.configure({ codec: probe.name, optimizeForLatency: true });
      for (let i = 0; i < probe.length; i += 1) {
        decoder.decode(new EncodedVideoChunk({
          type: i === 0 ? 'key' : 'delta', timestamp: i, data: probe.frame(i),
        }));
      }
      await Promise.race([decoder.flush(), sleep(2000).then(() => { throw new Error('slow'); })]);
      const pictures = [];
      for (const frame of last) pictures.push(pictureHash(await planes(frame)));
      if (pictures.join() !== probe.pictures().join()) return false;
    } catch {
      return false;
    } finally {
      for (const frame of last) frame.close();
      try { decoder?.close(); } catch { /* closed by its own error */ }
    }
  }
  return true;
}

/** A picture's samples: luma, then Cb, then Cr, each row by row, of what
    it shows (a decoder may say its picture is taller than it is). */
async function planes(frame) {
  const { x: left, y: top, width, height } = frame.visibleRect;
  const held = new Uint8Array(frame.allocationSize());
  const layout = await frame.copyTo(held);
  const out = new Uint8Array(width * height * 3 / 2);
  let at = 0;
  const row = (plane, y, length, step, from, x0) => {
    const start = layout[plane].offset + y * layout[plane].stride + x0 * step + from;
    for (let x = 0; x < length; x += 1) out[at++] = held[start + x * step];
  };
  for (let y = 0; y < height; y += 1) row(0, top + y, width, 1, 0, left);
  const halves = frame.format === 'NV12' ? [[1, 2, 0], [1, 2, 1]] : [[1, 1, 0], [2, 1, 0]];
  for (const [plane, step, from] of halves) {
    for (let y = 0; y < height / 2; y += 1) row(plane, top / 2 + y, width / 2, step, from, left / 2);
  }
  return out;
}

/** What `hello` says of this browser, from what it really does. */
async function abilities() {
  const found = { codecs: [], codecsHw: [], h264Baseline: false, h264Recovery: false, sound: false };
  for (const sample of samples()) {
    if (sample.baseline) {
      // Asked only of a decoder that held back the other kind.
      if (!found.codecs.includes('h264') && await shows(sample, 'no-preference')) {
        found.codecs.push('h264');
        found.h264Baseline = true;
      }
      continue;
    }
    if (!await shows(sample, 'no-preference')) continue;
    found.codecs.push(sample.wire);
    const hardware = await VideoDecoder.isConfigSupported({
      codec: sample.name, hardwareAcceleration: 'prefer-hardware', codedWidth: 1920, codedHeight: 1080,
    }).catch(() => null);
    if (hardware?.supported && hardware.config.hardwareAcceleration === 'prefer-hardware'
      && await shows(sample, 'prefer-hardware')) found.codecsHw.push(sample.wire);
  }
  // On the processor, H.264 costs the least.
  if (!found.codecsHw.length) found.codecs.reverse();
  if (found.codecs.includes('h264')) found.h264Recovery = await recovers();
  found.sound = typeof AudioDecoder === 'function'
    && await AudioDecoder.isConfigSupported(OPUS).then((s) => s.supported, () => false);
  return found;
}

const OPUS = { codec: 'opus', sampleRate: 48000, numberOfChannels: 2 };

/** Frames a decoder may hold before it is behind beyond doubt; a side
    larger than any screen's; sound frames waiting to decode (20 ms each);
    and how often the pointer's shape is redrawn at most. */
const QUEUE_MOST = 32;
const SIDE_MOST = 8192;
const SOUND_QUEUE_MOST = 25;
const SHAPES_MS = 50;
/** The most characters of a computer's reason for an end that are shown. */
const REASON_MOST = 300;

// ---- The key this browser is known by ----

/** A P-256 key made here, which no page can read: it only signs. One for
    each invite, kept under `name` so that the invite, once used, knows this
    browser when it comes back, and no two computers are told the same
    key. */
async function deviceKey(name) {
  const made = () => crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign', 'verify']);
  let keys;
  try {
    keys = await stored(name);
    if (!keys) {
      keys = await made();
      await store(name, keys);
    }
  } catch {
    // A private window may keep nothing: the key then lasts as long as the
    // page does.
    deviceKey.held ??= new Map();
    keys = deviceKey.held.get(name) ?? await made();
    deviceKey.held.set(name, keys);
  }
  return {
    spki: new Uint8Array(await crypto.subtle.exportKey('spki', keys.publicKey)),
    sign: async (text) => new Uint8Array(
      await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, keys.privateKey, text),
    ),
  };
}

function database() {
  return new Promise((done, failed) => {
    const open = indexedDB.open('pace-remote-guest', 1);
    open.onupgradeneeded = () => open.result.createObjectStore('kept');
    open.onsuccess = () => done(open.result);
    open.onerror = () => failed(open.error);
  });
}

async function kept(mode, act) {
  const db = await database();
  try {
    return await new Promise((done, failed) => {
      const asked = act(db.transaction('kept', mode).objectStore('kept'));
      asked.onsuccess = () => done(asked.result);
      asked.onerror = () => failed(asked.error);
    });
  } finally {
    db.close();
  }
}
const stored = (name) => kept('readonly', (all) => all.get(name));
const hex = (bytes) => [...new Uint8Array(bytes)].map((b) => b.toString(16).padStart(2, '0')).join('');
const store = (name, value) => kept('readwrite', (all) => all.put(value, name));

// ---- A visit: from asking to its end, whatever the link does ----

class Visit {
  constructor({ link, name, screen, prompting }) {
    Object.assign(this, { link, name, screen, prompting });
    this.over = false;
  }

  leave() {
    if (this.over) return;
    this.over = true;
    this.live?.close(known?.viewerClosed ?? '');
    this.wt?.close({ closeCode: 0, reason: known?.viewerClosed ?? '' });
    this.nudge?.();
  }

  tell(type, more, transfer) {
    if (!this.over) tell(type, more, transfer);
  }

  /** Over, for a reason that is not the guest's. */
  end(said) {
    this.tell('ended', said);
    this.over = true;
  }

  async run() {
    try {
      await ready;
      known ??= JSON.parse(constants());
      this.invite = new Invite(this.link);
    } catch {
      this.end({ problem: JSON.parse(say('damaged', '', '', 0)) });
      return;
    }
    this.computer = this.invite.computer();
    [this.key, this.can] = await Promise.all([
      deviceKey(`key ${await this.linkHash()}`),
      (abilities.found ??= abilities()),
    ]);
    if (!this.can.codecs.length) {
      this.end({ cannot: 'video' });
      return;
    }
    let lostAt = 0;
    let tries = 0;
    let why = '';
    while (!this.over) {
      const outcome = await this.once(lostAt > 0);
      if (this.over) return;
      if (outcome.final) {
        // What this browser keeps for the invite (its key, a certificate
        // the computer named) goes only when the invite will never let it
        // in again: ended, removed, or another device's. A computer that is
        // full, an owner who didn't answer or turned visits in a browser
        // off are passing: Join Again needs the same key the invite holds.
        if (outcome.forget) this.forget();
        this.end(outcome.final);
        return;
      }
      if (outcome.worked) {
        lostAt = Date.now();
        tries = 0;
        why = outcome.why;
      } else if (!lostAt) {
        this.end(outcome.first);
        return;
      } else if (Date.now() - lostAt > OUT_MS) {
        this.end({ said: say('not-back', this.name_(), '', 0) });
        return;
      }
      const pause = PAUSES_MS[Math.min(tries, PAUSES_MS.length - 1)];
      tries += 1;
      const since = new Date(lostAt).toLocaleTimeString();
      this.tell('reconnecting', {
        said: JSON.parse(say('reconnecting', this.name_(), `${since}\n${why}`, 0)),
        attempting: pause === 0,
      });
      await Promise.race([sleep(pause), new Promise((go) => { this.nudge = go; })]);
      this.nudge = undefined;
    }
  }

  name_() { return this.computer || 'the computer'; }

  /** One connection, to its end. */
  async once(again) {
    this.tell('asking', { again, words: say('asking', this.computer, '', 0) });
    const wt = await this.connect();
    if (this.over) { wt?.close(); return {}; }
    if (!wt) return { first: { problem: JSON.parse(say('no-answer', '', '', 0)), unreached: true } };
    this.wt = wt;
    const closed = wt.closed.then((end) => end, () => null);
    let seat;
    try {
      seat = await this.prove(wt, again);
    } catch (e) {
      wt.close();
      const end = await Promise.race([closed, sleep(300)]);
      if (end?.closeCode === known.closeInviteEnded) return { final: { refused: true }, forget: true };
      if (end?.closeCode === known.closeFull) {
        // As many here as the computer holds: try again, as for a lost
        // connection, with the computer's reason.
        const full = { problem: JSON.parse(say('full', this.name_(), '', 0)), again: true };
        return again ? { why: full.problem.detail } : { first: full };
      }
      const lost = { problem: JSON.parse(say('connection-lost', String(e?.message || e), '', 0)) };
      return again ? { why: lost.problem.detail } : { first: lost };
    }
    if (seat.refused) {
      wt.close();
      // Turned away after it was in: the computer's word is the last.
      return {
        final: again ? { said: seat.said } : { problem: seat.refused },
        forget: overForGood(seat.said),
      };
    }
    this.live = new Live(this, wt, seat.seat);
    const end = await this.live.run(closed);
    this.live = undefined;
    // Closed by the computer, the connection is over already.
    if (!end.closedByComputer) {
      try { wt.close({ closeCode: 0, reason: known.viewerBack }); } catch { /* closed already */ }
    }
    return end;
  }

  /** The first place the invite names that answers with the certificate it
      names. The browser checks the certificate itself, so what answers is
      the computer that made the invite, or nothing is sent to it. */
  async connect() {
    this.renewed ??= await stored(await this.renewalName()).catch(() => undefined);
    const certificates = [...this.invite.certificates()];
    // The link's own first: one the computer told of later is tried only
    // when the link's are gone.
    if (this.renewed && !certificates.includes(this.renewed)) certificates.push(this.renewed);
    for (const place of this.reached ? [this.reached] : this.invite.places()) {
      for (const certificate of certificates) {
        if (this.over) return undefined;
        let wt;
        try {
          wt = new WebTransport(place, {
            serverCertificateHashes: [{ algorithm: 'sha-256', value: certificateHash(certificate) }],
            requireUnreliable: true,
            congestionControl: 'low-latency',
          });
          wt.closed.catch(() => {});
          const patience = this.prompting && !this.reached ? ASKED_MS : PLACE_MS;
          await Promise.race([wt.ready, sleep(patience).then(() => { throw new Error('no answer'); })]);
          this.reached = place;
          this.certificate = certificate;
          return wt;
        } catch {
          try { wt?.close(); } catch { /* never opened */ }
        }
      }
    }
    this.reached = undefined;
    return undefined;
  }

  /** Where the certificate the computer told of later is kept: under a
      name only this link gives (its hash), so no other invite's visit
      finds it, nor anything that doesn't hold the link. */
  async renewalName() {
    return `certificate ${await this.linkHash()}`;
  }

  /** The link's SHA-256: what this browser keeps of an invite is kept
      under it, found only by a page that holds the link. */
  async linkHash() {
    this.hashed ??= hex(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(this.link)));
    return this.hashed;
  }

  /** The certificate that takes the place of the link's, for a visit that
      outlives it: kept for this visit, and for a reload of the page. */
  async renew(sha256) {
    this.renewed = sha256;
    store(await this.renewalName(), sha256).catch(() => {});
  }

  /** The invite is over for this browser: nothing of it is kept. */
  async forget() {
    this.renewed = undefined;
    const hash = await this.linkHash();
    for (const name of [`certificate ${hash}`, `key ${hash}`]) {
      kept('readwrite', (all) => all.delete(name)).catch(() => {});
    }
  }

  /** Proves the invite, and waits to be let in. */
  async prove(wt, again) {
    const proof = new Proof(this.invite, this.certificate, this.key.spki, this.name);
    try {
      return await this.proved(wt, again, proof);
    } finally {
      proof.free();
    }
  }

  async proved(wt, again, proof) {
    const stream = await wt.createBidirectionalStream();
    const writer = stream.writable.getWriter();
    const messages = exchangeOf(stream.readable);
    // Of this connection alone: a reconnect proves the invite again.
    let proved = false;
    await writer.write(proof.opening());
    const refused = (reason) => ({ refused: JSON.parse(say('not-let-in', reason, '', 0)), said: reason });
    for await (const message of messages) {
      switch (message.type) {
        case 'pair_start': {
          const signs = proof.heard(new Uint8Array(message.spake));
          if (!signs) throw new Error('the computer sent something else');
          await writer.write(proof.confirm(await this.key.sign(signs)));
          writer.close().catch(() => {});
          break;
        }
        case 'pair_confirm':
          if (!proof.check(new Uint8Array(message.mac))) {
            return { refused: JSON.parse(say('not-the-one', '', '', 0)), said: '' };
          }
          proved = true;
          break;
        case 'waiting':
          if (!again) this.tell('asking', { words: say('waiting', this.computer, '', 0), waiting: true });
          break;
        case 'welcome':
          // Only a computer that proved the invite back is believed.
          if (!proved) throw new Error('the computer sent something else');
          this.computer = message.computer || this.computer;
          return { seat: message.seat };
        case 'bye':
          return refused(message.reason);
        default:
          throw new Error('the computer sent something else');
      }
    }
    throw new Error('the computer closed the connection');
  }
}

async function* exchangeOf(readable) {
  const reader = readable.getReader();
  const said = new Exchange();
  try {
    for (;;) {
      for (let next = said.next(); next; next = said.next()) yield JSON.parse(next);
      const { value, done } = await reader.read();
      if (done) return;
      said.push(value);
    }
  } finally {
    said.free();
  }
}

// ---- A session: the picture, the sound and what the guest does ----

class Live {
  constructor(visit, wt, seat) {
    this.visit = visit;
    this.wt = wt;
    this.guest = new Guest(visit.name_(), JSON.stringify(seat), now());
    const datagrams = wt.datagrams;
    datagrams.incomingHighWaterMark = 4096;
    datagrams.outgoingMaxAge = 200;
    this.out = (datagrams.createWritable?.() ?? datagrams.writable).getWriter();
    this.frames = 0;
    this.ages = [];
    this.pictured = false;
    this.quiet = false;
    this.ended = false;
    visit.tell('seat', this.seated(seat));
  }

  seated(seat) {
    const text = JSON.stringify(seat);
    return { seat, label: say('seat-label', text, '', 0), detail: say('seat-detail', text, '', 0), first: true };
  }

  /** Runs until the connection ends. */
  async run(closed) {
    const { can, screen, name } = this.visit;
    const stream = await this.wt.createBidirectionalStream();
    this.control = stream.writable.getWriter();
    this.guest.hello(JSON.stringify({
      name,
      codecs: can.codecs,
      codecsHw: can.codecsHw,
      width: screen.width,
      height: screen.height,
      scale: screen.scale,
      maxFps: screen.fps,
      audio: can.sound,
      gamepads: true,
      h264Recovery: can.h264Recovery,
      h264Baseline: can.h264Baseline,
      metered: screen.metered,
    }));
    this.pump();
    const reads = [this.readControl(stream.readable), this.readDatagrams()];
    const statistics = setInterval(() => this.statistics(), 1000);
    const said = await Promise.race([closed.then((end) => ({ end })), ...reads, this.left()]);
    // The close says why, and may be a moment behind what it ended.
    const end = said.end ?? await Promise.race([closed, sleep(1000)]);
    this.ended = true;
    clearTimeout(this.timer);
    clearInterval(statistics);
    this.stopDecoders();
    this.guest.free();
    return { ...this.why(end, said.error), closedByComputer: Boolean(end) };
  }

  left() { return new Promise((done) => { this.leave = () => done({}); }); }

  close(reason) {
    this.guest.letGo?.();
    this.pump();
    this.wt.close({ closeCode: 0, reason });
    this.leave?.();
  }

  /** What the end of a connection means: its code is the computer's word. */
  why(end, error) {
    const name = this.visit.name_();
    const code = end?.closeCode ?? 0;
    // The computer's words: cleaned as the apps clean them.
    const reason = shownText(end?.reason || this.bye || '', REASON_MOST);
    if (code === known.closeInviteEnded) return { final: { refused: true }, forget: true };
    if (code === known.closeFull) return { final: { problem: JSON.parse(say('full', name, '', 0)), again: true } };
    if (code === known.closeOtherBuild) return { final: { otherBuild: reason } };
    if (code !== 0 || this.bye) return { final: { said: reason || say('stopped', name, '', 0) } };
    const why = end ? say('stopped', name, reason, 0) : `${error || 'The connection was lost'}.`.replace(/\.\.$/, '.');
    return this.welcomed ? { worked: true, why } : { why, first: { problem: JSON.parse(say('connection-lost', why, '', 0)) } };
  }

  async readControl(readable) {
    const reader = readable.getReader();
    try {
      for (;;) {
        const { value, done } = await reader.read();
        if (done || this.ended) return {};
        this.guest.control(value, now());
        for (let next = this.guest.message(now()); next; next = this.guest.message(now())) {
          this.heard(JSON.parse(next));
        }
        this.pump();
      }
    } catch (e) {
      return { error: String(e?.message || e) };
    }
  }

  async readDatagrams() {
    const reader = this.wt.datagrams.readable.getReader();
    try {
      for (;;) {
        const { value, done } = await reader.read();
        if (done || this.ended) return {};
        this.guest.datagram(value, now());
        this.pump();
      }
    } catch (e) {
      return { error: String(e?.message || e) };
    }
  }

  heard(message) {
    const { visit } = this;
    switch (message.type) {
      case 'welcome':
        this.welcomed = true;
        this.label = message.codec;
        this.welcomedAt = performance.now();
        this.wt.createUnidirectionalStream().then((stream) => {
          this.input = stream.getWriter();
          // A browser says nothing of a stream until something is written
          // on it: a motion mark naming no motion, which moves nothing
          // (docs/protocol.md, section 6.2), so the computer knows it now.
          this.input.write(new Uint8Array(13).fill(0, 1).fill(11, 0, 1)).catch(() => {});
          this.pump();
        }, () => {});
        if (message.sound && this.visit.can.sound) this.openSound();
        visit.tell('welcome', message);
        break;
      case 'certificate':
        // The one that takes the place of the link's, for a visit that
        // outlives it.
        visit.renew(message.sha256);
        break;
      case 'stats':
        this.host = message;
        break;
      case 'upcoming':
        this.openAhead(message.id, message.codec);
        break;
      case 'cursor':
        this.shape({ ...message, rgba: this.guest.cursorImage() });
        break;
      case 'bye':
        this.bye = message.reason;
        break;
      case 'other':
        break;
      default:
        visit.tell(message.type, message);
    }
  }

  /** The pointer's shape, to the page: as bytes, and no more often than
      `SHAPES_MS`, the latest winning. */
  shape(cursor) {
    this.cursorNext = cursor;
    if (this.cursorTimer) return;
    const due = Math.max(0, (this.cursorAt ?? 0) + SHAPES_MS - performance.now());
    this.cursorTimer = setTimeout(() => {
      this.cursorTimer = undefined;
      this.cursorAt = performance.now();
      const next = this.cursorNext;
      if (this.ended || !next) return;
      this.visit.tell('cursor', next, [next.rgba.buffer]);
    }, due);
  }

  /** Sends what is ready, decodes what has come, and sets the next look. */
  pump() {
    if (this.ended) return;
    const { guest } = this;
    const due = guest.tick(now());
    this.drain();
    clearTimeout(this.timer);
    this.timer = setTimeout(() => this.pump(), due);
    const silent = guest.silentMs(now());
    const quiet = this.welcomed && silent >= known.quietMs;
    if (quiet || quiet !== this.quiet) {
      const seconds = Math.floor(silent / 1000);
      if (quiet !== this.quiet || seconds !== this.quietFor) {
        this.quietFor = seconds;
        this.visit.tell('quiet', { said: quiet ? JSON.parse(say('quiet', this.visit.name_(), '', seconds)) : null });
      }
      this.quiet = quiet;
    }
  }

  drain() {
    const { guest } = this;
    const lost = () => {};
    const input = guest.outInput();
    if (input) (this.input ? this.input.write(input).catch(lost) : undefined);
    const control = guest.outControl();
    if (control) this.control.write(control).catch(lost);
    for (let d = guest.outDatagram(); d; d = guest.outDatagram()) this.out.write(d).catch(lost);
    for (let p = guest.picture(); p; p = guest.picture()) this.decode(p);
    for (let s = guest.sound(); s; s = guest.sound()) this.play(s);
    const [shown, x, y] = guest.pointer();
    if (x !== undefined) this.visit.tell('pointer', { shown: shown === 1, x, y });
  }

  decode(picture) {
    const { codec, key, capturedUs, ahead } = picture;
    const data = picture.data();
    picture.free();
    try {
      const queued = this.video?.decodeQueueSize ?? 0;
      if (queued > QUEUE_MOST) {
        if (!key) {
          // Behind by more than any honest stream puts it: nothing more
          // until a keyframe, asked for.
          this.guest.decoderFailed();
          return;
        }
        // A keyframe starts again from nothing: what it waited on goes.
        this.video.reset();
        this.codec = undefined;
      }
      if (ahead && this.ahead?.decoder.state === 'configured') {
        // The change a decoder was opened for: it takes over, already
        // started, and the old one goes with what it still held.
        const old = this.video;
        ({ decoder: this.video, codec: this.codec } = this.ahead);
        this.ahead = undefined;
        try { old?.close(); } catch { /* closed by its own error */ }
      } else if (key && (codec !== this.codec || this.video?.state !== 'configured')) {
        this.codec = codec;
        this.openVideo(codec);
      }
      if (this.video?.state !== 'configured') return;
      this.video.decode(new EncodedVideoChunk({ type: key ? 'key' : 'delta', timestamp: capturedUs, data }));
    } catch {
      this.failed();
    }
  }

  openVideo(codec) {
    if (this.video?.state !== 'configured') {
      const decoder = new VideoDecoder({
        output: (frame) => this.show(frame),
        error: () => { if (this.video === decoder) this.failed(); },
      });
      this.video = decoder;
    }
    this.video.configure({ codec, optimizeForLatency: true });
  }

  /** The stream is about to change (docs/protocol.md, `upcoming`): a
      second decoder, opened now and started on a blank keyframe made as
      the stream to come is, so the change costs no pause. The computer is
      answered once that is decoded, or at once if it can't be: it waits
      for a page no longer than for an app, and a failure here only means
      the change is made as before, in the decoder in use. */
  openAhead(id, codec) {
    this.dropAhead();
    const start = this.guest.upcomingStart();
    let answered = false;
    const ready = () => {
      if (answered || this.ended) return;
      answered = true;
      this.guest.upcomingReady(id);
      this.pump();
    };
    try {
      const decoder = new VideoDecoder({
        // The blank start (timestamp 0) is never shown.
        output: (frame) => {
          if (this.video === decoder && frame.timestamp !== 0) this.show(frame);
          else frame.close();
        },
        error: () => {
          if (this.video === decoder) this.failed();
          else if (this.ahead?.decoder === decoder) this.ahead = undefined;
          ready();
        },
      });
      decoder.configure({ codec, optimizeForLatency: true });
      decoder.decode(new EncodedVideoChunk({ type: 'key', timestamp: 0, data: start }));
      this.ahead = { decoder, codec };
      decoder.flush().then(ready, ready);
    } catch {
      this.dropAhead();
      ready();
    }
  }

  dropAhead() {
    try { this.ahead?.decoder.close(); } catch { /* closed by its own error */ }
    this.ahead = undefined;
  }

  failed() {
    this.video = undefined;
    this.guest.decoderFailed();
    this.drain();
  }

  /** The newest picture, drawn the moment it is decoded. */
  show(frame) {
    const at = frame.timestamp;
    if (this.ended) { frame.close(); return; }
    if (frame.displayWidth > SIDE_MOST || frame.displayHeight > SIDE_MOST) {
      // Larger than any screen: the computer is not to be believed.
      frame.close();
      this.failed();
      return;
    }
    if (canvas) {
      const { displayWidth: width, displayHeight: height } = frame;
      if (canvas.width !== width || canvas.height !== height) {
        canvas.width = width;
        canvas.height = height;
        this.visit.tell('size', { width, height });
      }
      pen.drawImage(frame, 0, 0, width, height);
    }
    frame.close();
    this.frames += 1;
    this.ages.push(this.guest.age(at, now()));
    this.guest.decoded(at);
    if (!this.pictured && this.welcomed) {
      this.pictured = true;
      this.visit.tell('pictured');
    }
  }

  openSound() {
    const decoder = new AudioDecoder({
      output: (sound) => {
        if (speaker) {
          const left = new Float32Array(sound.numberOfFrames);
          const right = new Float32Array(sound.numberOfFrames);
          sound.copyTo(left, { planeIndex: 0, format: 'f32-planar' });
          sound.copyTo(right, { planeIndex: Math.min(1, sound.numberOfChannels - 1), format: 'f32-planar' });
          speaker.postMessage({ left, right }, [left.buffer, right.buffer]);
        }
        sound.close();
      },
      error: () => { this.sound = undefined; },
    });
    decoder.configure(OPUS);
    this.sound = decoder;
  }

  play(frame) {
    const { capturedUs, missing } = frame;
    const data = frame.data();
    frame.free();
    if (this.sound?.state !== 'configured') return;
    if (missing) speaker?.postMessage({ missing });
    // Behind: this frame goes, and the speaker's buffer covers the gap.
    if (this.sound.decodeQueueSize > SOUND_QUEUE_MOST) return;
    try {
      this.sound.decode(new EncodedAudioChunk({ type: 'key', timestamp: capturedUs, data }));
    } catch {
      this.sound = undefined;
    }
  }

  stopDecoders() {
    this.dropAhead();
    for (const decoder of [this.video, this.sound]) {
      try { decoder?.close(); } catch { /* closed by its own error */ }
    }
    speaker?.postMessage({ stop: true });
  }

  statistics() {
    const s = JSON.parse(this.guest.stats(now()));
    const ages = this.ages.sort((a, b) => a - b);
    this.visit.tell('statistics', {
      ...s,
      frames: this.frames,
      delayMs: ages.length ? ages[ages.length >> 1] : null,
      codec: this.label,
      host: this.host,
    });
    this.frames = 0;
    this.ages = [];
    const waited = Math.floor((performance.now() - this.welcomedAt) / 1000);
    const none = this.host?.no_picture
      ?? (this.welcomed && !this.pictured && waited >= 5
        ? JSON.parse(say('no-picture', this.visit.name_(), '', waited)) : null);
    this.visit.tell('no-picture', { said: none });
  }

  /** What the guest does, from the page. */
  do(act) {
    const { guest } = this;
    const at = now();
    switch (act.act) {
      case 'move': guest.pointerTo(act.x, act.y, at); break;
      case 'by': guest.pointerBy(act.dx, act.dy, at); break;
      case 'button':
        if (act.x !== undefined) guest.pointerTo(act.x, act.y, at);
        guest.button(act.button, act.down, at);
        break;
      case 'wheel': guest.wheel(act.dx, act.dy, at); break;
      case 'key': guest.key(act.usage, act.down, at); break;
      case 'text': guest.text(act.text, at); break;
      case 'let-go': guest.letGo(); break;
      case 'pad': guest.controller(act.kind ?? undefined, act.caps ?? 0); break;
      case 'pad-state': guest.controllerState(act.buttons, act.axes); break;
      case 'hidden': guest.hidden(act.hidden); break;
      case 'display': guest.display(act.width, act.height, act.scale); break;
      case 'follow': guest.followPointer(act.on); break;
      default: return;
    }
    this.pump();
  }
}
