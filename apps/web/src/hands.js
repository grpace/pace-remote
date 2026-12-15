// The guest's pointer, keyboard and fingers on the picture. Everything is
// offered to the computer only while its owner lets the guest use the
// keyboard and mouse; the computer holds to that itself, whatever comes
// from here (docs/security.md, "Guests").

import { USAGES } from './keys.js';

const BUTTONS = [1, 2, 3, 4, 5];
/** Fingers, in CSS pixels and milliseconds: as the apps' direct mode has
    them (`pace_client::touch`). */
const TAP_SLOP = 8;
const HOLD_MS = 500;
const CHORD_MS = 50;

export class Hands {
  /** `picture` is the canvas, `sees` gives where the picture is in it, and
      `send` takes what the worker is told. */
  constructor(picture, typing, sees, send) {
    Object.assign(this, { picture, typing, sees, send });
    this.allowed = false;
    this.scroll = [0, 0];
    this.fingers = new Map();
    const on = (target, names, act, options) => {
      for (const name of names) target.addEventListener(name, act, options);
    };
    const move = 'onpointerrawupdate' in window ? 'pointerrawupdate' : 'pointermove';
    on(picture, [move], (e) => this.moved(e));
    on(picture, ['pointerdown'], (e) => {
      if (this.allowed && !this.locked && e.pointerType !== 'touch') picture.setPointerCapture(e.pointerId);
    });
    // Mouse events, not pointer events: those say nothing of a second
    // button pressed while one is held.
    on(picture, ['mousedown', 'mouseup'], (e) => this.pressed(e));
    on(picture, ['contextmenu'], (e) => e.preventDefault());
    on(picture, ['wheel'], (e) => this.wheeled(e), { passive: false });
    on(picture, ['touchstart', 'touchmove', 'touchend', 'touchcancel'], (e) => this.touched(e), { passive: false });
    on(window, ['keydown', 'keyup'], (e) => this.keyed(e));
    on(window, ['blur'], () => this.letGo());
    on(document, ['visibilitychange'], () => { if (document.hidden) this.letGo(); });
    on(typing, ['beforeinput'], (e) => this.typed(e));
    on(document, ['pointerlockchange'], () => {
      this.locked = document.pointerLockElement === picture;
      this.send({ act: 'follow', on: this.locked });
      this.letGo();
    });
  }

  allow(allowed) {
    if (this.allowed && !allowed) {
      this.letGo();
      if (this.locked) document.exitPointerLock();
      this.typing.blur();
    }
    this.allowed = allowed;
    this.picture.classList.toggle('hands', allowed);
  }

  letGo() {
    this.fingers.clear();
    clearTimeout(this.hold);
    this.drag = undefined;
    this.send({ act: 'let-go' });
  }

  /** Where an event is on the picture, as fractions of it. */
  place(event) {
    const { left, top, width, height } = this.sees();
    return { x: (event.clientX - left) / width, y: (event.clientY - top) / height };
  }

  moved(event) {
    if (!this.allowed || event.pointerType === 'touch') return;
    if (this.locked) {
      this.by = [(this.by?.[0] ?? 0) + event.movementX, (this.by?.[1] ?? 0) + event.movementY];
      const [dx, dy] = this.by.map(Math.trunc);
      if (dx || dy) {
        this.by = [this.by[0] - dx, this.by[1] - dy];
        this.send({ act: 'by', dx, dy });
      }
      return;
    }
    this.send({ act: 'move', ...this.place(event) });
  }

  pressed(event) {
    this.picture.focus({ preventScroll: true });
    if (!this.allowed) return;
    event.preventDefault();
    const down = event.type === 'mousedown';
    const button = BUTTONS[event.button];
    if (button) this.send({ act: 'button', button, down, ...(this.locked ? {} : this.place(event)) });
  }

  wheeled(event) {
    event.preventDefault();
    if (!this.allowed) return;
    // A notch is 120: a wheel's is about 100 pixels or 3 lines, and a
    // trackpad's pixels are a fraction of one.
    const unit = [1.2, 40, 800][event.deltaMode] ?? 1.2;
    this.scroll[0] += event.deltaX * unit;
    this.scroll[1] -= event.deltaY * unit;
    const [dx, dy] = this.scroll.map(Math.trunc);
    this.scroll = [this.scroll[0] - dx, this.scroll[1] - dy];
    const cut = (v) => Math.max(-32000, Math.min(32000, v));
    if (dx || dy) this.send({ act: 'wheel', dx: cut(dx), dy: cut(dy) });
  }

  keyed(event) {
    // The page's own fields and buttons keep their keys.
    if (!this.allowed || event.isComposing
      || (document.activeElement !== this.picture && document.activeElement !== this.typing)) return;
    const usage = USAGES.get(event.code);
    if (!usage || (document.activeElement === this.typing && !BY_KEY.has(event.code))) return;
    event.preventDefault();
    if (!event.repeat) this.send({ act: 'key', usage, down: event.type === 'keydown' });
  }

  /** An on-screen keyboard gives text, not keys. */
  typed(event) {
    event.preventDefault();
    const { inputType, data } = event;
    const key = { insertLineBreak: 0x28, insertParagraph: 0x28, deleteContentBackward: 0x2a, deleteContentForward: 0x4c }[inputType];
    if (key) {
      this.send({ act: 'key', usage: key, down: true });
      this.send({ act: 'key', usage: key, down: false });
    } else if (data) {
      this.send({ act: 'text', text: data });
    }
  }

  click(button, at) {
    this.send({ act: 'button', button, down: true, ...at });
    this.send({ act: 'button', button, down: false, ...at });
  }

  /** Fingers land where they are: a tap clicks, two tap or one held right
      clicks, one drags and two scroll. */
  touched(event) {
    event.preventDefault();
    this.picture.focus({ preventScroll: true });
    if (!this.allowed) return;
    const { fingers } = this;
    for (const touch of event.changedTouches) {
      if (event.type === 'touchstart') {
        fingers.set(touch.identifier, { from: touch, at: touch, since: event.timeStamp });
        if (fingers.size === 1) {
          this.most = 1;
          this.scrolled = undefined;
          clearTimeout(this.hold);
          this.hold = setTimeout(() => {
            const [only] = fingers.values();
            if (fingers.size === 1 && !this.drag && only && far(only) < TAP_SLOP) {
              this.most = 0;
              this.click(3, this.place(only.at));
            }
          }, HOLD_MS);
        }
        this.most = this.most && Math.max(this.most, fingers.size);
      } else if (fingers.has(touch.identifier)) {
        fingers.get(touch.identifier).at = touch;
      }
    }
    if (event.type === 'touchmove') this.fingersMoved(event);
    if (event.type === 'touchend' || event.type === 'touchcancel') this.fingersLifted(event);
  }

  fingersMoved(event) {
    const all = [...this.fingers.values()];
    if (all.length >= 2 && !this.drag) {
      const middle = (key) => all.reduce((sum, f) => sum + f.at[key], 0) / all.length;
      const at = [middle('clientX'), middle('clientY')];
      if (this.scrolled) {
        this.wheeled({
          preventDefault() {}, deltaMode: 0,
          deltaX: this.scrolled[0] - at[0], deltaY: this.scrolled[1] - at[1],
        });
        this.most = 0;
      } else if (all.some((f) => far(f) >= TAP_SLOP)) {
        this.send({ act: 'move', ...this.place(all[0].at) });
        this.scrolled = at;
      }
      return;
    }
    const [only] = all;
    if (!only || this.most === 0 && !this.drag) return;
    if (!this.drag && far(only) >= TAP_SLOP && event.timeStamp - only.since >= CHORD_MS) {
      this.drag = true;
      this.most = 0;
      this.send({ act: 'button', button: 1, down: true, ...this.place(only.from) });
    }
    if (this.drag) this.send({ act: 'move', ...this.place(only.at) });
  }

  fingersLifted(event) {
    const lifted = event.changedTouches[0];
    for (const touch of event.changedTouches) this.fingers.delete(touch.identifier);
    if (this.fingers.size) return;
    clearTimeout(this.hold);
    this.scrolled = undefined;
    if (this.drag) {
      this.drag = undefined;
      this.send({ act: 'button', button: 1, down: false, ...this.place(lifted) });
    } else if (event.type === 'touchend' && this.most) {
      this.click([1, 3, 2][this.most - 1] ?? 1, this.place(lifted));
    }
  }
}

/** Keys that are keys on an on-screen keyboard too, where a letter is text. */
const BY_KEY = new Set(['Escape', 'Tab', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Home', 'End', 'PageUp', 'PageDown']);

const far = ({ from, at }) => Math.hypot(at.clientX - from.clientX, at.clientY - from.clientY);
