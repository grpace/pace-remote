// The guest's one game controller, through the Gamepad API
// (docs/protocol.md, section 6.1). The computer lets a guest use one, so
// the first with a button pressed is it, until it leaves. The Guide button
// stays with this device.

/** The standard mapping's buttons, by their bits on the wire; the two
    triggers (6 and 7) are axes there. */
const BITS = [0, 1, 2, 3, 9, 10, -1, -1, 4, 6, 7, 8, 11, 12, 13, 14];
const RUMBLE = 1;

/** What kind it is, by its maker, for a computer that can present one
    like it: 0 generic, 1 Xbox, 2 PlayStation, 3 Nintendo. */
function kindOf(id) {
  if (/054c|sony|playstation|dualshock|dualsense/i.test(id)) return 2;
  if (/057e|nintendo|switch pro/i.test(id)) return 3;
  if (/045e|xbox|xinput/i.test(id)) return 1;
  return 0;
}

export class Pads {
  /** `send` takes what the worker is told; `changed` hears which
      controller is used now, by name, or none. */
  constructor(send, changed) {
    this.send = send;
    this.changed = changed;
    this.index = undefined;
    this.last = '';
    this.running = false;
  }

  start() {
    if (this.running || !navigator.getGamepads) return;
    this.running = true;
    const look = () => {
      if (!this.running) return;
      this.look();
      // A timer, not the display's frames: a controller is read more often
      // than a picture is drawn, and while the page is being resized.
      this.timer = setTimeout(look, this.index === undefined ? 100 : 4);
    };
    look();
  }

  stop() {
    this.running = false;
    clearTimeout(this.timer);
    this.gone();
  }

  /** Says again what is connected, to a session that is new. */
  again() {
    const pad = this.pad();
    this.last = '';
    if (pad) this.announce(pad);
  }

  pad() {
    if (this.index === undefined) return undefined;
    const pad = navigator.getGamepads()[this.index];
    return pad?.connected ? pad : undefined;
  }

  announce(pad) {
    this.send({ act: 'pad', kind: kindOf(pad.id), caps: pad.vibrationActuator ? RUMBLE : 0 });
  }

  gone() {
    if (this.index === undefined) return;
    this.index = undefined;
    this.last = '';
    this.send({ act: 'pad', kind: null });
    this.changed(null);
  }

  look() {
    let pad = this.pad();
    if (!pad) {
      this.gone();
      pad = [...navigator.getGamepads()].find((p) => p?.connected && p.mapping === 'standard'
        && p.buttons.some((b) => b.pressed));
      if (!pad) return;
      this.index = pad.index;
      this.announce(pad);
      this.changed(pad.id.replace(/\s*\((?:STANDARD GAMEPAD|Vendor).*$/i, '').trim() || 'A controller');
    }
    let buttons = 0;
    for (const [at, bit] of BITS.entries()) {
      if (bit >= 0 && pad.buttons[at]?.pressed) buttons |= 1 << bit;
    }
    const axes = [
      pad.axes[0] ?? 0, pad.axes[1] ?? 0, pad.axes[2] ?? 0, pad.axes[3] ?? 0,
      pad.buttons[6]?.value ?? 0, pad.buttons[7]?.value ?? 0,
    ];
    const read = `${buttons}/${axes.join()}`;
    if (read === this.last) return;
    this.last = read;
    this.send({ act: 'pad-state', buttons, axes });
  }

  rumble({ low, high, ms }) {
    const motors = this.pad()?.vibrationActuator;
    if (!motors) return;
    if (ms === 0) { motors.reset?.(); return; }
    motors.playEffect?.('dual-rumble', { duration: Math.min(ms, 5000), strongMagnitude: low, weakMagnitude: high })
      .catch(() => {});
  }
}
