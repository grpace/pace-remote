// The computer's sound, played (docs/web.md): a short buffer between
// frames that arrive when the network pleases and a speaker that never
// waits. It starts small, grows when it runs dry and gives the time back
// once it is not needed, by playing a hair fast.

/** Seconds of sound kept ready: at the start, and at most. */
const FIRST = 0.03;
const MOST = 0.2;
/** How much each running dry adds, and what is given back a second. */
const GROW = 0.015;
const GIVE_BACK = 0.001;
/** The most the pitch may bend: too little to hear. */
const BEND = 0.005;
/** Samples a pause fades over, so it does not click. */
const FADE = 96;

class Speaker extends AudioWorkletProcessor {
  constructor() {
    super();
    this.size = sampleRate;
    this.rings = [new Float32Array(this.size), new Float32Array(this.size)];
    this.clear();
    this.target = FIRST;
    this.port.onmessage = ({ data }) => this.take(data);
  }

  clear() {
    this.read = 0;
    this.write = 0;
    this.playing = false;
    this.gain = 0;
  }

  take({ port, left, right, missing, stop }) {
    if (port) {
      // The decoder's own line in, past the page.
      port.onmessage = ({ data }) => this.take(data);
      return;
    }
    if (stop) { this.clear(); return; }
    // Lost for good: the buffer is that much shorter, and plays on.
    if (missing) return;
    // More than a second behind: what is oldest is let go.
    if (this.write - this.read + left.length > this.size) this.read = this.write - this.target * sampleRate;
    for (let i = 0; i < left.length; i += 1) {
      const at = this.write % this.size;
      this.rings[0][at] = left[i];
      this.rings[1][at] = right[i];
      this.write += 1;
    }
  }

  process(_, [out]) {
    const held = this.write - this.read;
    const wanted = this.target * sampleRate;
    if (!this.playing) {
      if (held < wanted) return true;
      this.playing = true;
    }
    // A hair fast while more than enough is held, a hair slow while less.
    const off = (held - wanted) / wanted;
    const speed = 1 + Math.max(-BEND, Math.min(BEND, off * BEND));
    const samples = out[0].length;
    for (let i = 0; i < samples; i += 1) {
      const whole = Math.floor(this.read);
      const left = this.write - whole - 1;
      const enough = left > 0;
      this.gain += Math.max(-1 / FADE, Math.min(1 / FADE, (left > FADE ? 1 : 0) - this.gain));
      const part = this.read - whole;
      for (let side = 0; side < 2; side += 1) {
        const ring = this.rings[side];
        const value = enough
          ? ring[whole % this.size] * (1 - part) + ring[(whole + 1) % this.size] * part : 0;
        if (out[side]) out[side][i] = value * this.gain;
      }
      if (enough) this.read += speed;
    }
    if (this.write - this.read <= 1) {
      this.playing = false;
      this.gain = 0;
      this.target = Math.min(MOST, this.target + GROW);
    } else {
      this.target = Math.max(FIRST, this.target - GIVE_BACK * samples / sampleRate);
    }
    return true;
  }
}

registerProcessor('pace-speaker', Speaker);
