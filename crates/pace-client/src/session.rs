//! An open session, as the app holds it: input, sharing, monitors, sound
//! and the other devices here, each a call the app makes.

use super::*;
use pace_network::lock::Locked;

/// A session with one host. Input methods never block: events are queued
/// for the network task.
#[derive(uniffi::Object)]
pub struct Session {
    pub(super) input: Mutex<Option<mpsc::UnboundedSender<InputEvent>>>,
    /// What the decoder's side asks of the network task.
    pub(super) asks: mpsc::UnboundedSender<net::Ask>,
    /// Cuts a reconnect's wait short.
    pub(super) wake: mpsc::UnboundedSender<()>,
    /// Wakes the computer while reconnecting (`wake_computer`).
    pub(super) rouse: mpsc::UnboundedSender<()>,
    /// Clipboard and files, to the sharing job.
    pub(super) share: mpsc::UnboundedSender<share::ShareCmd>,
    pub(super) shared: Arc<net::Shared>,
    pub(super) meter: Arc<Mutex<Meter>>,
    pub(super) pointer: Mutex<Pointer>,
    /// Whether a hardware keyboard's Cmd presses Ctrl on a host that is
    /// not a Mac (`set_command_as_control`).
    pub(super) cmd_as_ctrl: std::sync::atomic::AtomicBool,
    /// An Apple keyboard on a Linux or Windows host: Control presses the
    /// Super (Windows) key, where Command presses Ctrl.
    pub(super) control_swapped: std::sync::atomic::AtomicBool,
    /// The fleet's devices as people named them, for Here Now.
    pub(super) shown: here::Shown,
    /// Ctrl, Alt and Shift waiting to see whether they start a shortcut
    /// of this device's (`crate::held_back`).
    pub(super) held_back: Mutex<crate::held_back::HeldBack>,
    /// When Paste last sent something, so a second soon after reads as
    /// "nothing pasted".
    pub(super) pasted_at: Mutex<Option<Instant>>,
    /// Where its picture is kept for the computer's card (`crate::pictures`).
    pub(super) pictures: Option<Arc<crate::pictures::Keeper>>,
}

/// Where this device last put the remote pointer.
#[derive(Debug)]
pub(super) struct Pointer {
    pub(super) x: f64,
    pub(super) y: f64,
    /// Relative motion not yet sent: the wire carries whole pixels.
    rest: (f64, f64),
    /// The left button is down, through `button`.
    left_down: bool,
    /// A tablet's picture has no window edge to cross: the edge of the
    /// picture stands for it (`set_drag_out_at_edge`).
    edge_asks: bool,
    /// Asked during this press.
    edge_asked: bool,
    /// Trackpad mode: the steered path the pointer is drawn along.
    path: crate::trackpad::Path,
}

impl Default for Pointer {
    fn default() -> Self {
        Self {
            x: 0.5,
            y: 0.5,
            rest: (0.0, 0.0),
            left_down: false,
            edge_asks: false,
            edge_asked: false,
            path: Default::default(),
        }
    }
}

impl Session {
    /// How many controller slots the host takes right now: 0 when it
    /// takes none, or while there is no connection.
    pub fn controller_slots(&self) -> u8 {
        self.shared.gamepads.slots()
    }

    /// Why the host takes no controllers, in words, when it said why.
    pub fn controllers_off(&self) -> Option<String> {
        self.shared.gamepads.off_reason()
    }

    /// A button is held and the pointer left the picture: asks the host
    /// what is being dragged there. The answer reaches the listener
    /// (`dragged`).
    pub fn drag_ask(&self) {
        let _ = self.share.send(share::ShareCmd::DragAsk);
    }

    /// The drag was given up on: fetches still under way stop.
    pub fn drag_stop(&self) {
        let _ = self.share.send(share::ShareCmd::DragStop);
    }

    pub(super) fn send(&self, event: InputEvent) {
        let mut held = self.held_back.locked();
        held.pass(event, Instant::now(), |event| self.deliver(event));
    }

    fn deliver(&self, event: InputEvent) {
        // This device is the one moving the pointer from here: it draws
        // its own, whatever the host last said of where it is.
        if matches!(
            event,
            InputEvent::PointerAbs { .. } | InputEvent::PointerRel { .. }
        ) && event != (InputEvent::PointerRel { dx: 0, dy: 0 })
        {
            self.shared.pointer.moved_here();
        }
        if let Some(tx) = &*self.input.locked() {
            let _ = tx.send(event);
        }
    }
}

/// A fraction of the stream, 0 to 1, as the wire's 0 to 65535.
fn fraction(f: f64) -> u16 {
    (f.clamp(0.0, 1.0) * 65535.0).round() as u16
}

impl Session {
    /// With the left button down and the pointer at the picture's edge,
    /// asks once per press what is being dragged.
    fn drag_at_edge(&self) {
        /// How near the edge counts, as a fraction of the picture.
        const EDGE: f64 = 0.004;
        let ask = {
            let mut p = self.pointer.locked();
            let at_edge = p.x <= EDGE || p.x >= 1.0 - EDGE || p.y <= EDGE || p.y >= 1.0 - EDGE;
            let ask = p.edge_asks && p.left_down && !p.edge_asked && at_edge;
            p.edge_asked |= ask;
            ask
        };
        if ask {
            self.drag_ask();
        }
    }

    /// Connects again at once, with nothing changed: for measuring what a
    /// reconnect costs.
    pub fn connect_again(&self) {
        self.shared.redial.notify_waiters();
    }

    /// Gives this session something that can hold the device's clipboard
    /// for a large copy from the host, fetched when something pastes.
    /// Without one, what the host copies is fetched at once.
    pub fn set_claimer(&self, claimer: Option<Arc<dyn pace_clipboard::Claimer>>) {
        *self.shared.claimer.locked() = claimer;
    }
}

/// What Next Monitor goes to: a monitor by its id, or every monitor as
/// one picture when `id` is `None`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MonitorPick {
    pub id: Option<String>,
}

#[uniffi::export]
impl Session {
    /// Moves the pointer to a point given as fractions of the stream's
    /// width and height (0 is the left or top edge, 1 the right or bottom).
    pub fn pointer(&self, x: f64, y: f64) {
        {
            let mut p = self.pointer.locked();
            (p.x, p.y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
            p.path.clear();
        }
        self.send(InputEvent::PointerAbs {
            x: fraction(x),
            y: fraction(y),
        });
        self.drag_at_edge();
    }

    /// On a tablet, where a picture fills the app and the pointer has no
    /// window to leave: a press carried to the picture's edge asks what is
    /// being dragged (`drag_ask`).
    pub fn set_drag_out_at_edge(&self, on: bool) {
        self.pointer.locked().edge_asks = on;
    }

    /// The host said files are being dragged, and this device takes the
    /// drag over: Escape cancels it there, on every desktop, and then the
    /// button comes up, so nothing is dropped on the host.
    pub fn drag_take_over(&self) {
        const ESCAPE: u16 = 0x29;
        self.send(InputEvent::Key {
            usage: ESCAPE,
            down: true,
        });
        self.send(InputEvent::Key {
            usage: ESCAPE,
            down: false,
        });
        self.button(MouseButton::Left, false);
    }

    /// Trackpad mode: moves the remote pointer by (`dx`, `dy`) points, as
    /// `touch.rs` gives them with acceleration applied, between `since_ms`
    /// and `at_ms` on the touches' clock (`TouchAction::PointerBy`), and
    /// says where it now is. `shown_width` and `shown_height` are the
    /// picture's size as drawn now, in the same points (on another display,
    /// about one width of this view, in the picture's shape): a point of
    /// movement crosses a point of the picture, the same distance on the
    /// computer across as down, whatever the shape or size of the screen
    /// it shows. Not the stream's size from the welcome, which goes stale
    /// as the computer shows another monitor or sends the picture smaller.
    ///
    /// From where the computer last said its pointer is, when that is newer
    /// than this device's own movement: someone moved it there.
    ///
    /// On one monitor the pointer stays on it and moves freely up to its
    /// edges; on every monitor as one picture it stays on the monitors
    /// (`trackpad::step`). It never goes on to another monitor by itself:
    /// a person picks one. Draw the pointer where `pointer_drawn` says,
    /// each display frame.
    pub fn trackpad_move(
        &self,
        dx: f64,
        dy: f64,
        shown_width: f64,
        shown_height: f64,
        since_ms: f64,
        at_ms: f64,
    ) -> StreamPoint {
        // With the mouse locked the computer's word is drawn even while
        // this device moves it: never a place to start from.
        let pointer = &self.shared.pointer;
        let told = if pointer.followed() {
            None
        } else {
            pointer.place()
        };
        let (x, y) = {
            let m = self.shared.monitors.locked();
            let mut p = self.pointer.locked();
            if let Some((x, y)) = told {
                (p.x, p.y) = (x, y);
                p.path.clear();
            }
            let from = (p.x, p.y);
            let shown = (shown_width.max(1.0), shown_height.max(1.0));
            let list = m.list.as_ref();
            let at = crate::trackpad::step(
                list,
                list.map(|l| &l.shown),
                from,
                (dx / shown.0, dy / shown.1),
            );
            (p.x, p.y) = at;
            p.path.push(since_ms, at_ms, from, at);
            at
        };
        self.send(InputEvent::PointerAbs {
            x: fraction(x),
            y: fraction(y),
        });
        self.drag_at_edge();
        StreamPoint { x, y }
    }

    /// Where to draw the pointer for a display frame shown at `time_ms` on
    /// the touches' clock (the display link's target time on an iPhone,
    /// the Choreographer's frame time on Android), as fractions of the
    /// picture: where this device steered it, along its path, a short lag
    /// behind the finger so each frame's step follows the finger's speed
    /// (`trackpad.rs`); where the computer says it is once someone else
    /// moved it; `None` while neither is known or the pointer is not in
    /// the picture. Cheap: ask at every frame.
    pub fn pointer_drawn(&self, time_ms: f64) -> Option<StreamPoint> {
        if self.shared.pointer.ours() {
            let mut p = self.pointer.locked();
            let (x, y) = p.path.drawn(time_ms).unwrap_or((p.x, p.y));
            return Some(StreamPoint { x, y });
        }
        self.remote_pointer()
    }

    /// Relative motion, for a game or 3D program that captures the
    /// pointer (a mouse on an iPad with the pointer locked): (`dx`, `dy`)
    /// in host pixels since the last call. Fractions are carried to the
    /// next call. To a host that takes it, motion travels as a running
    /// total, so a lost packet costs nothing once the next arrives, and a
    /// click lands where the motion before it took the pointer.
    pub fn pointer_motion(&self, dx: f64, dy: f64) {
        let (dx, dy) = {
            let mut p = self.pointer.locked();
            p.rest.0 += dx;
            p.rest.1 += dy;
            let whole = (p.rest.0.trunc(), p.rest.1.trunc());
            p.rest.0 -= whole.0;
            p.rest.1 -= whole.1;
            whole
        };
        if dx != 0.0 || dy != 0.0 {
            let clamp = |v: f64| v.clamp(i16::MIN as f64, i16::MAX as f64) as i16;
            self.send(InputEvent::PointerRel {
                dx: clamp(dx),
                dy: clamp(dy),
            });
        }
    }

    /// Says whether this session's picture is on the device's screen. One
    /// open behind another is sent no video, so neither the host nor the
    /// link does work for it; shown again, it starts from a keyframe.
    pub fn set_stream_hidden(&self, hidden: bool) {
        let was = self.shared.unseen();
        self.shared.stream_hidden.store(hidden, Ordering::Relaxed);
        self.shared.tell_unseen(was);
        if was && !self.shared.unseen() {
            self.meter.locked().seen_again();
        }
    }

    /// The app left the device's screen, or came back to it. Away, the
    /// computer sends no video: nothing shows it, and once the system
    /// suspends the app nothing would even take it in, which the computer
    /// would read as a link that stopped. Back, the picture starts from a
    /// keyframe, a session waiting to reconnect tries at once, and one
    /// whose connection the system dropped meanwhile, so that nothing is
    /// heard on it within a second, connects again without waiting for
    /// it to time out.
    pub fn set_away(&self, away: bool) {
        /// A round trip on a phone's slowest link, its radio just woken.
        const HEARD_WITHIN: Duration = Duration::from_secs(1);
        let shared = self.shared.clone();
        // A suspended app hears nothing: silence counts from now, or the
        // session would say it is quiet, and drop what is typed, as it
        // comes back.
        let heard = now_micros();
        let connected = shared.last_heard_us.load(Ordering::Relaxed) != 0;
        if !away && connected {
            shared.last_heard_us.store(heard, Ordering::Relaxed);
        }
        let was = shared.unseen();
        let left = shared.away.swap(away, Ordering::Relaxed);
        shared.tell_unseen(was);
        if was && !shared.unseen() {
            self.meter.locked().seen_again();
        }
        if away {
            return;
        }
        self.resume();
        if !left || !connected {
            return;
        }
        runtime().spawn(async move {
            tokio::time::sleep(HEARD_WITHIN).await;
            if shared.last_heard_us.load(Ordering::Relaxed) == heard
                && !shared.away.load(Ordering::Relaxed)
            {
                tracing::info!("nothing heard since the app came back: connecting again");
                shared.redial.notify_waiters();
            }
        });
    }

    /// How fast the device's screen really refreshes now, told after each
    /// `stats` while the picture shows. A screen held below the rate asked
    /// of it (Low Power Mode, a hot phone, a setting) shows only some of
    /// the pictures that come faster, unevenly: the computer is asked for
    /// as many as it shows, until `screen_let_go`. True when that begins,
    /// for the app's log.
    pub fn screen_runs_at(&self, hz: f64) -> bool {
        let coming = self.meter.locked().rates().0;
        let mut ask = self.shared.device_ask.locked();
        let Some(held) = self.shared.held_screen.locked().runs_at(hz, coming, *ask) else {
            return false;
        };
        *ask = held;
        drop(ask);
        self.shared.tell_preset(false);
        true
    }

    /// What may have held the screen back changed (Low Power Mode went off,
    /// the device cooled, the app came back): all it shows is asked for
    /// again.
    pub fn screen_let_go(&self) {
        let Some(full) = self.shared.held_screen.locked().let_go() else {
            return;
        };
        *self.shared.device_ask.locked() = full;
        self.shared.tell_preset(false);
    }

    /// Whether this device's link costs money by the byte: on iOS, the
    /// current path's `isExpensive` (cellular, a personal hotspot) or
    /// `isConstrained` (Low Data Mode). Call it after `connect` and
    /// whenever the path changes. A host that hears it sends nothing to
    /// learn the network while the screen is idle, and starts the next
    /// connection lower.
    pub fn set_metered(&self, metered: bool) {
        let mut m = self.shared.metered.locked();
        m.metered = metered;
        m.tell_host();
    }

    /// Whether this session shares this device's clipboard with the host:
    /// Settings' choice, given once after `connect`. Off, what the host
    /// copies does not reach this device, `paste` sends nothing, and the
    /// host is told so it offers nothing. Settings changing later is for
    /// sessions opened after; only the Session Bar's switch
    /// (`share_clipboard_here`) changes an open one.
    pub fn set_clipboard_shared(&self, on: bool) {
        self.shared.clipboard.set(on);
    }

    /// The Session Bar's Share the Clipboard, on every app: for this
    /// session alone, at once. Returns what the notice says.
    pub fn share_clipboard_here(&self, on: bool) -> Vec<String> {
        self.shared.clipboard.set(on);
        crate::says(crate::Moment::ClipboardForSession { on })
    }

    /// Whether this session shares the clipboard now.
    pub fn clipboard_shared(&self) -> bool {
        self.shared.clipboard.is_on()
    }

    /// Whether this session has the keyboard: the app's window has the
    /// focus and, among several open screens, this is the one in front.
    /// What the host copies is taken only while it does (`crate::share`),
    /// so a computer open behind another never replaces what the one in
    /// front copied. A session starts with it.
    pub fn set_focused(&self, focused: bool) {
        self.shared.unfocused.store(!focused, Ordering::Relaxed);
    }

    /// A key from a hardware keyboard, as its HID usage. Cmd (the GUI keys,
    /// a PC keyboard's Windows key) is the Super key on a Linux or Windows
    /// host, as that keyboard's key is there, unless
    /// `set_command_as_control(true)` asked for Ctrl, so the shortcuts a Mac
    /// or iPad keyboard's fingers know (Cmd+C, Cmd+V, Cmd+Z) do what they
    /// mean there; on a Mac host it stays Cmd. The
    /// accessory row's Cmd button always sends the GUI key as itself.
    /// Release a key with the same usage it was pressed with.
    pub fn hardware_key(&self, usage: u16, down: bool) {
        let mac = self.shared.host_os.locked().as_str() == "macos";
        let swap = !mac && self.cmd_as_ctrl.load(Ordering::Relaxed);
        let exchange = swap && self.control_swapped.load(Ordering::Relaxed);
        let usage = match usage {
            0xE3 if swap => 0xE0,     // left GUI to left Ctrl
            0xE7 if swap => 0xE4,     // right GUI to right Ctrl
            0xE0 if exchange => 0xE3, // left Ctrl to left GUI
            0xE4 if exchange => 0xE7, // right Ctrl to right GUI
            other => other,
        };
        // Ctrl+Alt+Shift+N, as on every desktop viewer: the next monitor,
        // and none of its keys reach the computer.
        if down && usage == 0x11 {
            let mut held = self.held_back.locked();
            if held.chord_held() {
                held.chord_taken(Some(usage));
                drop(held);
                self.next_monitor();
                return;
            }
        }
        self.key(usage, down);
    }

    /// A shortcut of this device's took the keys held now (Ctrl+Alt+Shift
    /// and a key or a click): Ctrl, Alt and Shift, held back until another
    /// key showed what they were for, never reach the computer, and
    /// neither does their release. Call it as the shortcut is taken, before
    /// letting go of anything.
    pub fn chord_taken(&self) {
        self.held_back.locked().chord_taken(None);
    }

    /// Whether a hardware keyboard's Cmd presses Ctrl on a Linux or
    /// Windows host (true) or the Super (Windows) key itself (false, the
    /// default).
    /// Change it only while no key is held.
    pub fn set_command_as_control(&self, on: bool) {
        self.cmd_as_ctrl.store(on, Ordering::Relaxed);
    }

    /// With Command pressing Ctrl, whether Control presses Super (the
    /// Windows key) in exchange: the two keys swapped, for an Apple
    /// keyboard on a Linux or Windows host. Change it only while no key is
    /// held.
    pub fn set_control_swapped(&self, on: bool) {
        self.control_swapped.store(on, Ordering::Relaxed);
    }

    /// The audio device wants `frames` samples per channel; `ahead_us` is
    /// how long it holds what it was given before it is heard. Called on
    /// the app's audio thread. Interleaved stereo at 48 kHz, to play as it
    /// is: the buffer has already sped it up or slowed it down to follow
    /// the host's clock. Silence when there is no sound.
    pub fn audio_render(&self, frames: u32, ahead_us: u64) -> Vec<f32> {
        let mut samples = vec![0.0; frames as usize * pace_protocol::audio::CHANNELS];
        if let Some(sound) = &self.shared.sound {
            sound.render(
                &mut samples,
                ahead_us,
                self.shared.clock_offset_us.load(Ordering::Relaxed),
            );
        }
        samples
    }

    /// `audio_render`, as bytes: 32-bit floats in this device's byte
    /// order, for an app whose bindings would box each sample (Kotlin's):
    /// one array, handed to the audio device as it is.
    pub fn audio_render_pcm(&self, frames: u32, ahead_us: u64) -> Vec<u8> {
        self.audio_render(frames, ahead_us)
            .iter()
            .flat_map(|s| s.to_ne_bytes())
            .collect()
    }

    /// Turns this device's microphone on or off for the computer. The
    /// app records and hands samples to `microphone_feed` while
    /// `microphone().on`.
    pub fn set_microphone(&self, on: bool) {
        self.shared.mic.set(on);
    }

    /// What the app's microphone recorder does next, `recording` or not,
    /// and what it says, for the session with `host` as the app shows it:
    /// the same steps and words on every platform.
    pub fn microphone_step(&self, host: String, recording: bool) -> MicrophoneStep {
        self.shared.mic.step(&host, recording)
    }

    /// This device's microphone did not open (`problem`, in words): it is
    /// turned off, and the lines say so.
    pub fn microphone_failed(&self, problem: String) -> Vec<String> {
        self.shared.mic.set(false);
        says(Moment::MicrophoneWontOpen { problem })
    }

    /// How the microphone stands, and why the computer refused it if so.
    pub fn microphone(&self) -> MicrophoneState {
        self.shared.mic.state()
    }

    /// Mono samples at 48 kHz from the device's microphone, as
    /// little-endian 32-bit floats: bytes cross to Swift and Kotlin in one
    /// piece, where a list of floats is boxed one by one.
    pub fn microphone_feed(&self, pcm: Vec<u8>) {
        let samples: Vec<f32> = pcm
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        self.shared.mic.feed(&samples);
    }

    /// Mutes or unmutes the host's sound on this device.
    pub fn set_muted(&self, muted: bool) {
        if let Some(sound) = &self.shared.sound {
            sound.set_muted(muted);
        }
    }

    /// Presses a mouse button where the pointer is, or lets it go.
    pub fn button(&self, button: MouseButton, down: bool) {
        let button = match button {
            MouseButton::Left => 1,
            MouseButton::Middle => 2,
            MouseButton::Right => 3,
            MouseButton::Back => 4,
            MouseButton::Forward => 5,
        };
        if button == 1 {
            let mut p = self.pointer.locked();
            p.left_down = down;
            p.edge_asked = false;
        }
        self.send(InputEvent::Button { button, down });
    }

    /// Moves the pointer there and clicks: down and up.
    pub fn click(&self, button: MouseButton, x: f64, y: f64) {
        self.pointer(x, y);
        self.button(button, true);
        self.button(button, false);
    }

    /// Scrolls, in 1/120ths of a wheel notch. Positive `dy` scrolls up.
    pub fn wheel(&self, dx: i32, dy: i32) {
        let clamp = |v: i32| v.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        self.send(InputEvent::Wheel {
            dx: clamp(dx),
            dy: clamp(dy),
        });
    }

    /// A physical key, as a USB HID usage from the keyboard page: what
    /// UIKit's `UIKey.keyCode` holds.
    pub fn key(&self, usage: u16, down: bool) {
        self.send(InputEvent::Key { usage, down });
    }

    /// A key pressed and released.
    pub fn tap_key(&self, usage: u16) {
        self.key(usage, true);
        self.key(usage, false);
    }

    /// Text to type as-is, from the on-screen keyboard, dictation or an
    /// input method.
    pub fn text(&self, text: String) {
        if !text.is_empty() {
            self.send(InputEvent::Text(text));
        }
    }

    /// Asks the host for a keyframe, after a frame failed to decode or
    /// the decoder started again. Never because the decoder is behind:
    /// the session handles that (`crate::keeping_up`).
    pub fn request_keyframe(&self) {
        let _ = self.asks.send(net::Ask::Keyframe);
    }

    /// A decoder is ready for the change `SessionListener::upcoming` told
    /// of, or none is needed: the host may make it.
    pub fn upcoming_ready(&self, id: u32) {
        let _ = self.asks.send(net::Ask::Ready(id));
    }

    /// The screen changed size mid-session (the device turned, or moved
    /// to an external display): its physical pixels, as the picture will
    /// be shown, so not turned to landscape the way `ConnectOptions`'s
    /// size is. A host that can scale restarts its stream at the size
    /// that fits. Does nothing when the size is unchanged or either side
    /// is 0. A reconnect asks for this size.
    pub fn set_display(&self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        let mut d = self.shared.display.locked();
        d.latest = Some([width, height]);
        d.tell_host();
    }

    /// The screen's display scale changed mid-session (the app moved to a
    /// display of another density): the new `ConnectOptions::display_scale`.
    /// A computer showing a screen it made for this device gives it the
    /// new scale. Does nothing when it is unchanged or 0.
    pub fn set_display_scale(&self, scale: u32) {
        if scale == 0 {
            return;
        }
        let mut d = self.shared.display.locked();
        d.scale = Some(scale);
        d.tell_host();
    }

    /// The host's monitors and which the picture shows, as the host last
    /// said; `None` before it answered. Changes arrive
    /// with a new picture size, so reading this when the decoded size
    /// changes is enough.
    pub fn monitors(&self, host_name: String) -> Option<MonitorList> {
        use pace_protocol::monitor::Shown;
        let os = self.shared.host_os.locked().clone();
        let state = self.shared.monitors.locked();
        let list = state.list.as_ref()?;
        Some(MonitorList {
            monitors: list
                .monitors
                .iter()
                .enumerate()
                .map(|(i, m)| MonitorInfo {
                    id: m.id.clone(),
                    name: monitors::shown_name(&m.name, i),
                    x: m.x,
                    y: m.y,
                    width: m.width,
                    height: m.height,
                    primary: m.primary,
                    shown: list.shown == Shown::Monitor(m.id.clone()),
                })
                .collect(),
            all_shown: list.shown == Shown::All,
            can_show_all: list.all,
            chosen_on_host: list.chosen_on_host,
            all_scale: list.all_scale(),
            fitted_shown: list.shown == Shown::Fitted,
            can_fit: list.can_fit(),
            cannot_fit: monitors::why_not(list.fitted.as_ref()),
            privacy_on: list.privacy_on(),
            can_blank: list.privacy.as_ref().is_some_and(|p| p.can.is_yes()),
            cannot_blank: monitors::why_not(list.privacy.as_ref().map(|p| &p.can)),
            one_screen_on: list.one_screen_on(),
            // Asked for: a note says what came of it, taken or not.
            one_screen_sized: list
                .one_screen
                .as_ref()
                .is_some_and(|o| o.sized || o.sized_note.is_some()),
            can_one_screen: list.one_screen.as_ref().is_some_and(|o| o.can.is_yes()),
            cannot_one_screen: monitors::why_not(list.one_screen.as_ref().map(|o| &o.can)),
            says_one_screen: list.one_screen.is_some(),
            one_screen_note: list
                .one_screen
                .as_ref()
                .and_then(|o| o.sized_note.as_deref())
                .map(|n| {
                    if n.contains('×') {
                        format!("Sized to {n}.")
                    } else {
                        monitors::sentence(n)
                    }
                })
                .unwrap_or_default(),
            withheld: list
                .withheld
                .as_deref()
                .map(monitors::sentence)
                .unwrap_or_default(),
            menu: monitors::screen_menu(&host_name, &os, list, state.second_screen),
        })
    }

    /// What to offer as this device goes full screen on a display of
    /// `display_width` × `display_height` pixels: a screen added at its
    /// size, when the computer's screen does not fill it well
    /// (`monitors::fit_offer`). Offered once for each computer on this
    /// device, never to a guest or a second screen; asking again for the
    /// same computer gives `None`. `accept_full_screen_offer` is the yes.
    pub fn full_screen_offer(
        &self,
        host_name: String,
        display_width: u32,
        display_height: u32,
    ) -> Option<monitors::FitOffer> {
        if self.shared.seat.locked().is_some() {
            return None;
        }
        let state = self.shared.monitors.locked();
        if state.second_screen {
            return None;
        }
        let (screens, host) = state.screens.as_ref()?;
        let list = state.list.as_ref()?;
        if screens.get(*host).fit_offered {
            return None;
        }
        let offer = monitors::fit_offer(&host_name, list, [display_width, display_height])?;
        screens.change(*host, |asked| asked.fit_offered = true);
        Some(offer)
    }

    /// Takes the full-screen offer: a screen added at this device's size,
    /// joined as the computer decides (the main one only while nobody is
    /// using it), and remembered for it as choosing an added screen is.
    pub fn accept_full_screen_offer(&self) {
        self.shared
            .monitors
            .locked()
            .choose(pace_protocol::monitor::Shown::Fitted);
    }

    /// Shows a screen the computer adds at this device's size, joined to
    /// its desktop this way, or changes how the one shown joins. Remembered
    /// for this computer and asked for again the next time; `show_monitor`
    /// goes back to the computer's own. What came of it is in `monitors()`.
    /// The main way first asks the computer whether someone is using it
    /// (`take_main_confirm`).
    pub fn add_screen(&self, way: monitors::JoinWay) {
        self.shared.monitors.locked().add_screen(way.into());
    }

    /// The question to put to the person before a screen becomes the
    /// main one: of a computer someone is using, once the host has said
    /// so, or of a computer with no monitor of its own lit, where it is
    /// the only screen and the whole desktop moves to it.
    /// `confirm_main` is the yes; a no needs nothing.
    pub fn take_main_confirm(&self, host_name: String) -> Option<monitors::MainConfirm> {
        let os = self.shared.host_os.locked().clone();
        let only = self.shared.monitors.locked().take_main_confirm()?;
        Some(if only {
            monitors::only_confirm(&host_name, &os)
        } else {
            monitors::main_confirm(&host_name, &os)
        })
    }

    /// The person said yes to `take_main_confirm`.
    pub fn confirm_main(&self) {
        self.shared.monitors.locked().confirm_main();
    }

    /// What came of a change asked of the computer's screens (an added
    /// screen, One Screen that did not go on), in a notice's lines (the
    /// first says what happened), once the computer has answered.
    pub fn take_screen_answer(&self, host_name: String) -> Option<Vec<String>> {
        let os = self.shared.host_os.locked().clone();
        self.shared
            .monitors
            .locked()
            .take_screen_answer(&host_name, &os)
    }

    /// What came of the privacy screen last asked for (`set_privacy`), in
    /// a notice's lines (blank, shown again, or why it can't blank), once
    /// the computer has answered.
    pub fn take_privacy_answer(&self, host_name: String) -> Option<Vec<String>> {
        self.shared
            .monitors
            .locked()
            .take_privacy_answer(&host_name)
    }

    /// What to tell the person of how this session opened from what the
    /// computer remembers, once; `None` when there is nothing to say.
    pub fn take_restored(&self, host_name: String) -> Option<monitors::RestoredWords> {
        self.shared.monitors.locked().take_restored(&host_name)
    }

    /// Asks the computer to make the screen this device chose again, while
    /// the picture is black because it is not there
    /// (`MonitorList::withheld`): the panel's Try Again. Does nothing
    /// otherwise. What came of it is in `monitors()`.
    pub fn try_again(&self) {
        self.shared.monitors.locked().try_again();
    }

    /// Turns the privacy screen on or off: the computer blanks its own
    /// monitors while this session lasts, so nobody in the room reads
    /// along. Remembered for the computer. What came of it is in
    /// `monitors()` (`privacy_on`, and `cannot_blank` when it could not),
    /// and said in `take_privacy_answer`.
    pub fn set_privacy(&self, on: bool) {
        self.shared.monitors.locked().set_privacy(on);
    }

    /// One Screen on or off: while this session is open the computer keeps
    /// just the screen shown, its other monitors off, and with `sized` in
    /// this device's shape. Remembered for the computer and asked for
    /// again at every connection. What came of it is in
    /// `monitors().one_screen_on` and `one_screen_note`.
    pub fn set_one_screen(&self, on: bool, sized: bool) {
        self.shared.monitors.locked().set_one_screen(on, sized);
    }

    /// Shows the monitor with this `id`, or every monitor as one picture
    /// when `id` is `None`. The host restarts its stream at the new size,
    /// with no reconnect, and a reconnect asks for the same.
    pub fn show_monitor(&self, id: Option<String>) {
        use pace_protocol::monitor::Shown;
        self.shared
            .monitors
            .locked()
            .choose(id.map_or(Shown::All, Shown::Monitor));
    }

    /// Shows the next monitor, or every monitor after the last where the
    /// host can. Does nothing when there is nothing else to show.
    pub fn next_monitor(&self) {
        let mut state = self.shared.monitors.locked();
        if let Some(next) = state.next() {
            state.choose(next);
        }
    }

    /// What Next Monitor goes to, for an app that shows it itself
    /// (`show_monitor`): each press steps on from the one before, however
    /// quickly they come. `None` when there is nothing else to show.
    pub fn next_monitor_pick(&self) -> Option<MonitorPick> {
        use pace_protocol::monitor::Shown;
        match self.shared.monitors.locked().next()? {
            Shown::Monitor(id) => Some(MonitorPick { id: Some(id) }),
            Shown::All => Some(MonitorPick { id: None }),
            Shown::Fitted => None,
        }
    }

    /// The app showed the frame captured at `capture_us` (host clock):
    /// its decoder finished it, and every frame before it.
    pub fn frame_shown(&self, capture_us: u64) {
        self.shared.backlog.locked().finished(capture_us);
        let offset = self.shared.clock_offset_us.load(Ordering::Relaxed);
        let host_now = now_micros() as i64 + offset;
        let latency = (host_now - capture_us as i64).max(0) as u64;
        let now = std::time::Instant::now();
        let mut meter = self.meter.locked();
        meter.shown = true;
        meter.undecodable = None;
        // A still screen's frame the decoder held for the next one says how
        // long the screen was still, not how far away the computer is.
        if meter.held_for_next(capture_us, now) {
            return;
        }
        if meter.latency_us.len() == LATENCY_WINDOW {
            meter.latency_us.pop_front();
        }
        meter.latency_us.push_back((now, latency));
    }

    /// A frame arrived and the app's decoder could not decode it, for
    /// `why`. Said to the person once no picture has shown for a few
    /// seconds and frames are still failing; the next picture shown clears
    /// it.
    pub fn decode_failed(&self, why: String) {
        let now = Instant::now();
        let mut meter = self.meter.locked();
        match &mut meter.undecodable {
            Some(failing) => (failing.why, failing.last) = (why, now),
            none => {
                *none = Some(Undecodable {
                    why,
                    since: now,
                    last: now,
                })
            }
        }
    }

    /// The other devices that have this computer open now, in the order
    /// they joined: all of them see the same picture and control it at
    /// once. Empty when this device is alone. For the Session Bar's Here
    /// Now; ask again about once a second.
    pub fn here_now(&self) -> Vec<OtherDevice> {
        // The monitors' names, read before the list of who is here.
        let monitors = self
            .shared
            .monitors
            .locked()
            .list
            .as_ref()
            .map(|l| l.monitors.clone())
            .unwrap_or_default();
        let screen = |screens: Option<&pace_protocol::control::GuestScreens>| {
            let id = screens.and_then(|s| s.monitor())?;
            // Named as the Monitors menu names it.
            Some(
                monitors
                    .iter()
                    .position(|m| m.id == id)
                    .map_or("One Monitor".to_owned(), |i| {
                        monitors::shown_name(&monitors[i].name, i)
                    }),
            )
        };
        self.shared
            .here
            .locked()
            .iter()
            .flatten()
            .filter(|here| !here.you)
            .map(|here| OtherDevice {
                id: here.id,
                // A guest's is the name it gave itself.
                name: if here.guest {
                    here.name.clone()
                } else {
                    self.shown.name(&here.name)
                },
                guest: here.guest,
                controller: here.seat.is_some_and(|seat| seat.controller),
                keyboard_mouse: here.seat.is_some_and(|seat| seat.keyboard_mouse),
                // What a guest is told of the owner's devices: one entry,
                // no name, no number.
                owner: !here.guest && here.id == 0 && here.name.is_empty(),
                screen: screen(here.screens.as_ref()).unwrap_or_default(),
                sees_nothing: here.guest && here.unseen.is_some(),
            })
            .collect()
    }

    /// For the computer's owner: a guest that went from seeing the picture
    /// to seeing nothing since this was last asked, because what the
    /// computer shows is not the monitor it may see. Said once for each
    /// time it happens, with what puts it right; `None` when nothing new.
    /// `host` is the computer's name as the app shows it. Ask about once a
    /// second, beside `here_now_news`.
    pub fn take_guest_blank(&self, host: String) -> Option<crate::guest::GuestBlank> {
        let here = self.shared.here.locked().clone()?;
        let mut told = self.shared.blank_told.locked();
        // One that sees again, or left, may be told again later.
        told.retain(|id| here.iter().any(|h| h.id == *id && h.unseen.is_some()));
        let guest = here
            .iter()
            .find(|h| h.guest && h.unseen.is_some() && !told.contains(&h.id))?;
        told.push(guest.id);
        let why = guest.unseen?;
        let id = guest.screens.as_ref().and_then(|s| s.monitor());
        let name = self
            .here_now()
            .into_iter()
            .find(|o| o.id == guest.id)
            .map(|o| o.screen)
            .unwrap_or_default();
        Some(crate::guest::blank_words(
            &guest.name,
            &name,
            id,
            &host,
            why,
        ))
    }

    /// For a guest's session: what this device may do at the computer
    /// now. `None` for a session of the
    /// person's own device, and until the computer has let a guest in.
    /// The computer enforces it; this is for saying so. Ask about once a
    /// second: the owner changes it at any moment.
    pub fn guest_seat(&self) -> Option<GuestSeat> {
        let mut seat = (*self.shared.seat.locked())?;
        // A controller the computer takes none of is not one the guest
        // has: never promised.
        seat.controller &= self.controllers_off().is_none();
        Some(guest::seat(seat))
    }

    /// What changed among the other devices since this was last asked, as
    /// the lines of a notice to show for a few seconds: a heading and,
    /// sometimes, a sentence under it. Empty when nothing did. `host` is
    /// the computer's name as the app shows it. The first answer after
    /// opening a computer says who was there already ("studio is open on
    /// tablet too."); later ones, who arrived ("Tablet opened studio
    /// too.") and who left. Ask about once a second, beside `here_now`.
    pub fn here_now_news(&self, host: String) -> Vec<String> {
        // Nothing to say until the host has listed who is there.
        if self.shared.here.locked().is_none() {
            return Vec::new();
        }
        let now = self.here_now();
        let mut told = self.shared.here_told.locked();
        let lines = match told.take() {
            None => here::found_here(&host, &now),
            Some(before) => here::here_now_notice(host, before, now.clone()),
        };
        *told = Some(now);
        lines
    }

    /// Ends every other device's session on this computer, for one left
    /// open in another room. Each is told this device disconnected it,
    /// and does not come back by itself. Returns what to say: who is being
    /// disconnected ("Disconnecting laptop and tablet…").
    pub fn disconnect_others(&self) -> Vec<String> {
        // The person's own other devices: a guest is removed on purpose,
        // with its invite, never swept out with them.
        let others: Vec<OtherDevice> = self
            .here_now()
            .into_iter()
            .filter(|other| !other.guest && !other.owner)
            .collect();
        if let Some(tx) = &*self.shared.to_host.locked() {
            for other in &others {
                let _ = tx.try_send(pace_protocol::control::Control::RemoveViewer { id: other.id });
            }
        }
        vec![format!("Disconnecting {}…", here::listed(&others))]
    }

    /// Where the computer's pointer is, as fractions of the picture, when
    /// this device is not the one moving it: another device moved it, or
    /// someone at the computer did. Draw the host's cursor there. `None`
    /// while this device moved the pointer last (its own is where its
    /// hand is) or the pointer is not in the picture. Cheap: ask each
    /// time the picture is drawn.
    pub fn remote_pointer(&self) -> Option<StreamPoint> {
        self.shared
            .pointer
            .place()
            .map(|(x, y)| StreamPoint { x, y })
    }

    /// The host's last word on its pointer, drawn or not: for a trace of
    /// trackpad steering (the iPhone app's `TouchTrace`).
    pub fn pointer_heard(&self) -> Option<crate::records::PointerHeard> {
        self.shared
            .pointer
            .heard()
            .map(|(at, told_us, own_us)| crate::records::PointerHeard {
                seq: at.seq,
                shown: at.shown,
                x: at.x as f64 / 65535.0,
                y: at.y as f64 / 65535.0,
                told_us,
                own_us,
            })
    }

    /// The Pointer setting for this session (`PointerChoice`): asked of the
    /// computer as it connects and whenever it changes. Phones and tablets
    /// say it right after connecting; a desktop never does, and keeps its
    /// own pointer.
    pub fn set_pointer_choice(&self, choice: PointerChoice) {
        use std::sync::atomic::Ordering;
        let on = choice == PointerChoice::ComputersPointer;
        if self.shared.pointer_wanted.swap(on, Ordering::Relaxed) == on {
            return;
        }
        if !on {
            self.shared
                .pointer_in_picture
                .store(false, Ordering::Relaxed);
        }
        if let Some(tx) = &*self.shared.to_host.locked() {
            let _ = tx.try_send(pace_protocol::control::Control::DrawPointer { on });
        }
    }

    /// Whether this device draws the pointer itself (in trackpad mode):
    /// not while the computer draws its own into the picture for Computer's
    /// Pointer, which a computer that cannot draw it never says. Cheap:
    /// ask at every frame.
    pub fn pointer_drawn_here(&self) -> bool {
        use std::sync::atomic::Ordering;
        !(self.shared.pointer_wanted.load(Ordering::Relaxed)
            && self.shared.pointer_in_picture.load(Ordering::Relaxed))
    }

    /// The mouse was locked to this window, or let go: while locked this
    /// device has no pointer of its own, so `remote_pointer` says where
    /// the host's is even as this device moves it.
    pub fn set_pointer_followed(&self, on: bool) {
        self.shared.pointer.set_followed(on);
        if let Some(tx) = &*self.shared.to_host.locked() {
            let _ = tx.try_send(pace_protocol::control::Control::FollowPointer { on });
        }
    }

    /// The picture's state while it is less than it could be: turned
    /// down to fit a connection, or so a device keeps up, or this device
    /// still behind it (`picture_state`). Every app draws it as a mark
    /// beside the Session Bar's Meter (and on a desktop, a chip at the
    /// picture's corner while the bar is away), never as a notice over the
    /// picture; its label shows as a cue when `cue` says. `None` while the
    /// picture is all it can be. `host` is the computer's name as the app
    /// shows it, `device` this device's word ("iPhone", "device"). Ask
    /// about once a second.
    pub fn picture_state(&self, host: String, device: String) -> Option<PictureState> {
        let s = &self.shared;
        let rate = s.rate_shown(s.host.locked().rate);
        let held_by = s.held_by.locked().clone();
        let behind = s.lagging.locked().behind(Instant::now());
        crate::picture_state::state(
            &s.picture_state,
            rate,
            held_by.as_deref(),
            behind,
            s.agreed_fps.load(Ordering::Relaxed),
            &host,
            &device,
        )
    }

    /// What the panel says while the session is connected and shows no
    /// picture of `host`: pictures that arrive and won't decode here, the
    /// screen this device chose missing (a guest's: one it may not see),
    /// what the computer said makes none, or how long none has come.
    /// `None` while there is one, or it is too soon to say.
    pub fn no_picture(&self, host: String) -> Option<NoPicturePanel> {
        use pace_cli::for_ai::Trouble;
        use pace_protocol::control::Stage;
        let s = &self.shared;
        let copy =
            |trouble| crate::for_ai::session(s, s.seat.locked().is_some(), Some(trouble)).text();
        let meter = self.meter.locked();
        if let Some(why) = meter.undecodable.as_ref().and_then(Undecodable::said) {
            return Some(NoPicturePanel {
                title: format!("Can't decode the picture from {host}"),
                body: cannot_decode_words(&host, why),
                try_again: false,
                for_ai: copy(Trouble::CannotDecode),
            });
        }
        let guest = s.seat.locked().is_some();
        let withheld = s.monitors.locked().list.as_ref()?.withheld.clone();
        if let Some(why) = withheld {
            return Some(match guest {
                // Shows a screen it was not invited to see: nothing to try.
                true => NoPicturePanel {
                    title: monitors::unseen_title(),
                    body: monitors::unseen_words(&why),
                    try_again: false,
                    for_ai: String::new(),
                },
                false => NoPicturePanel {
                    title: format!("No picture from {host}"),
                    body: monitors::withheld_words(&why),
                    try_again: true,
                    for_ai: copy(Trouble::MissingScreen),
                },
            });
        }
        let body = no_picture_words(
            &host,
            s.no_picture.locked().as_ref(),
            // Behind another, it is sent no video: none is late.
            meter.stream_since.filter(|_| !meter.shown && !s.unseen()),
        );
        (!body.is_empty()).then(|| NoPicturePanel {
            title: format!("No picture from {host}"),
            body,
            try_again: false,
            for_ai: copy(match s.no_picture.locked().as_ref().map(|n| n.stage) {
                Some(Stage::Capture) => Trouble::NoPictureCapture,
                Some(Stage::Encoder) => Trouble::NoPictureEncoder,
                _ => Trouble::NoPicture,
            }),
        })
    }

    /// How the session is doing. Rates cover the time since the last call.
    pub fn stats(&self) -> SessionStats {
        let s = &self.shared;
        let host = *s.host.locked();
        let mut meter = self.meter.locked();
        let seconds = meter.since.elapsed().as_secs_f64().max(0.001);
        let delay_ms = meter.delay_ms(std::time::Instant::now());
        let mut sorted: Vec<u64> = meter.latency_us.iter().map(|(_, l)| *l).collect();
        sorted.sort_unstable();
        let (device_fps, device_kbps, screen_fps) = *s.device_ask.locked();
        let panel_fps = meter.panel.next(
            host.rate.map_or(0, |r| r.fps),
            s.preset_now()
                .ask(device_fps, device_kbps, screen_fps)
                .max_fps,
            screen_fps,
            Instant::now(),
        );
        let stats = SessionStats {
            fps: meter.frames as f64 / seconds,
            video_kbps: meter.bytes as f64 * 8.0 / 1000.0 / seconds,
            rtt_ms: s.rtt_us.load(Ordering::Relaxed) as f64 / 1000.0,
            latency_p50_ms: Meter::percentile(&sorted, 0.5),
            delay_ms,
            latency_p95_ms: Meter::percentile(&sorted, 0.95),
            frames_rebuilt: s.frames_rebuilt.load(Ordering::Relaxed),
            packets_resent: s.packets_resent.load(Ordering::Relaxed),
            frames_given_up: s.frames_given_up.load(Ordering::Relaxed),
            keyframe_requests: s.keyframe_requests.load(Ordering::Relaxed),
            host_capture_ms: host.capture_ms as f64,
            host_encode_ms: host.encode_ms as f64,
            target_kbps: host.rate.map_or(0, |r| r.target_kbps),
            target_fps: host.rate.map_or(0, |r| r.fps),
            panel_fps,
            reduced: host.rate.is_some_and(|r| r.reduced),
            link_reduced: s
                .rate_shown(host.rate)
                .is_some_and(|r| !r.decoder && !r.encoder)
                && s.held_by.locked().is_none(),
            scale_percent: host.rate.map_or(100, |r| r.scale_percent as u32),
            queue_ms: host.rate.map_or(0.0, |r| r.queue_ms as f64),
            loss_percent: host.rate.map_or(0.0, |r| r.loss_percent as f64),
            held_by: s.held_by.locked().clone().unwrap_or_default(),
            path_label: s.path_label.locked().clone(),
            codec_label: s.codec_label.locked().clone(),
            codec_note: s.codec_note.locked().clone().unwrap_or_default(),
            audio_frames: 0,
            audio_underruns: 0,
            audio_lost: 0,
            audio_delay_ms: 0.0,
            audio_muted: false,
            silent_ms: crate::reconnecting::silent_for(s).as_millis() as u64,
        };
        let stats = match &s.sound {
            Some(sound) => {
                let (c, delay) = sound.counts();
                SessionStats {
                    audio_frames: c.frames,
                    audio_underruns: c.underruns,
                    audio_lost: c.lost,
                    audio_delay_ms: delay as f64,
                    audio_muted: sound.muted(),
                    ..stats
                }
            }
            None => stats,
        };
        meter.last_rates = (stats.fps, stats.video_kbps);
        meter.since = Instant::now();
        meter.frames = 0;
        meter.bytes = 0;
        stats
    }

    /// The keys Paste presses on the computer now, in words ("Cmd+V"):
    /// `keys` unless `Automatic`, then the computer's own (`paste`).
    pub fn paste_keys(&self, terminal: bool, keys: PasteKeys) -> String {
        match keys {
            PasteKeys::CtrlV => "Ctrl+V",
            PasteKeys::CtrlShiftV => "Ctrl+Shift+V",
            PasteKeys::ShiftInsert => "Shift+Insert",
            PasteKeys::Automatic => match self.shared.host_os.locked().as_str() {
                "macos" => "Cmd+V",
                "linux" if terminal => "Ctrl+Shift+V",
                _ => "Ctrl+V",
            },
        }
        .to_owned()
    }

    /// Puts this device's clipboard on the host's and pastes it there with
    /// the host's own shortcut, once the host has taken it. Call it only
    /// when the user asked to paste: this is the only way the phone's
    /// clipboard leaves it.
    ///
    /// The shortcut is Cmd+V on a Mac and Ctrl+V on Windows, whose
    /// terminals take it too. On Linux it is Ctrl+V, except when
    /// `terminal` says the paste is for a terminal (the Terminal Keyboard
    /// is on for this computer): there Ctrl+V types a literal ^V, and the
    /// terminal's own paste key is Ctrl+Shift+V. Pasting through the
    /// clipboard, rather than typing the text, keeps any length and any
    /// script whole and lets the terminal mark it as a paste, so a shell
    /// does not run a multi-line paste line by line.
    ///
    /// `keys` other than `Automatic` presses those instead, whatever the
    /// host: the person chose them for this computer.
    ///
    /// Returns what to say: what was sent and pressed, with a hint where
    /// another key may be wanted, or "Nothing pasted?" for a second paste
    /// soon after the first; or why nothing was sent, when the content is
    /// too large or an image is refused: then nothing is pasted. `host`
    /// is the computer's name as the app shows it.
    pub fn paste(
        &self,
        host: String,
        text: Option<String>,
        png: Option<Vec<u8>>,
        terminal: bool,
        keys: PasteKeys,
    ) -> Pasted {
        // One line, so it can be typed in instead (each typed line runs).
        let typable = text
            .as_ref()
            .is_some_and(|t| !t.contains('\n') && t.chars().count() <= 4096);
        let clip = pace_protocol::share::Clip {
            text,
            png,
            withheld: None,
        }
        .within_limits();
        if clip.is_empty() {
            let [title, detail] = clip.withheld.map_or_else(
                || [format!("Nothing was sent to {host}."), String::new()],
                |why| {
                    let mut lines = crate::says(crate::Moment::CopyTooLarge {
                        host: host.clone(),
                        what: why.what().to_owned(),
                        why: why.reason(),
                        phone: true,
                    });
                    let detail = lines.pop().unwrap_or_default();
                    [lines.pop().unwrap_or_default(), detail]
                },
            );
            return Pasted {
                title,
                detail,
                type_label: String::new(),
            };
        }
        let said = self.pasted_words(&host, terminal, keys, typable);
        // As long as the host may take to fetch this much, and no longer.
        let wait = pace_network::share::fetch_time(&clip.items());
        let (set, in_place) = tokio::sync::oneshot::channel();
        if self
            .share
            .send(share::ShareCmd::Paste { clip, set })
            .is_err()
        {
            return said;
        }
        let Some(input) = self.input.locked().clone() else {
            return said;
        };
        // Ctrl 0xE0, Shift 0xE1, Cmd 0xE3; V is 0x19, Insert 0x49.
        let (modifiers, key): (&'static [u16], u16) = match keys {
            PasteKeys::CtrlV => (&[0xE0], 0x19),
            PasteKeys::CtrlShiftV => (&[0xE0, 0xE1], 0x19),
            PasteKeys::ShiftInsert => (&[0xE1], 0x49),
            PasteKeys::Automatic => match self.shared.host_os.locked().as_str() {
                "macos" => (&[0xE3], 0x19),
                "linux" if terminal => (&[0xE0, 0xE1], 0x19),
                _ => (&[0xE0], 0x19),
            },
        };
        runtime().spawn(async move {
            // No paste unless the host says the content is on its clipboard:
            // pasting whatever was there before would be worse than nothing.
            if let Ok(Ok(true)) = tokio::time::timeout(wait, in_place).await {
                let keys = modifiers
                    .iter()
                    .map(|&m| (m, true))
                    .chain([(key, true), (key, false)])
                    .chain(modifiers.iter().rev().map(|&m| (m, false)));
                for (usage, down) in keys {
                    let _ = input.send(InputEvent::Key { usage, down });
                }
            }
        });
        said
    }

    /// Fetches one item of the drag `serial` into `folder`, which must
    /// exist. Blocks until it is all there: call it off the interface
    /// thread. What the host names is held to the rules for an untrusted
    /// name, and nothing lands outside `folder`.
    pub fn drag_fetch(&self, serial: u64, index: u32, folder: String) -> DragFetched {
        let (done, answer) = tokio::sync::oneshot::channel();
        let sent = self.share.send(share::ShareCmd::DragFetch {
            serial,
            index,
            folder: PathBuf::from(folder),
            done,
        });
        let result = if sent.is_err() {
            Err("the session has ended".to_owned())
        } else {
            answer
                .blocking_recv()
                .unwrap_or_else(|_| Err("the session has ended".to_owned()))
        };
        match result {
            Ok(path) => DragFetched {
                path: Some(path.to_string_lossy().into_owned()),
                error: None,
            },
            Err(why) => DragFetched {
                path: None,
                error: Some(why),
            },
        }
    }

    /// Sends files (paths in this app's own storage) to the host's
    /// Downloads. Progress and the outcome reach the listener.
    pub fn send_files(&self, paths: Vec<String>) {
        let paths = paths.into_iter().map(PathBuf::from).collect();
        let _ = self.share.send(share::ShareCmd::SendFiles(paths));
    }

    /// The app came back to the foreground: if the session is waiting to
    /// reconnect, try now. A link that died while the app was suspended is
    /// noticed within seconds and reconnected by itself.
    pub fn resume(&self) {
        let _ = self.wake.send(());
    }

    /// Reconnect Now, on a banner: a session reconnecting tries at once
    /// (`resume`); one that has heard nothing for a while
    /// (`quiet_banner`) lets go of the connection nothing arrives on and
    /// connects again at once, instead of waiting for it to time out. A
    /// computer that restarted is back in a moment; one that is gone
    /// shows Reconnecting.
    pub fn reconnect_now(&self) {
        if crate::ended::quiet(crate::reconnecting::silent_for(&self.shared)) {
            self.shared.redial.notify_waiters();
        }
        self.resume();
    }

    /// The reconnecting banner's Wake: wakes the computer, saying so on
    /// the banner, and tries again once it answers. Does nothing while
    /// the session isn't reconnecting.
    pub fn wake_computer(&self) {
        let _ = self.rouse.send(());
    }

    /// A game controller connected to this device, in `slot` (0 to 3, the
    /// lowest free one). `caps` says what it has. It reaches the host
    /// whenever the host takes controllers, again after every reconnect.
    pub fn controller_arrived(&self, slot: u8, kind: ControllerKind, caps: ControllerCaps) {
        self.shared.gamepads.arrived(slot, kind, caps);
    }

    /// A reading of the motion sensors of the controller in `slot`. Call
    /// it with every reading while the listener's `features` has motion
    /// on; the library decides when it is sent.
    pub fn controller_motion(&self, slot: u8, motion: ControllerMotion) {
        self.shared.gamepads.motion(slot, motion);
    }

    /// The fingers now on the touch surface of the controller in `slot`,
    /// up to two. Call it on every change while the listener's `features`
    /// has the touchpad on, and with none when the last one lifts.
    pub fn controller_touch(
        &self,
        slot: u8,
        first: Option<ControllerFinger>,
        second: Option<ControllerFinger>,
    ) {
        self.shared.gamepads.touch(slot, [first, second]);
    }

    /// The controller in `slot` now reads `state`. Call on every change;
    /// the library decides when it is sent.
    pub fn controller_state(&self, slot: u8, state: ControllerState) {
        self.shared.gamepads.state(slot, state);
    }

    /// The controller in `slot` went away. Call it too for every controller
    /// when the app stops passing them on (it goes to the background): the
    /// host then lets go of everything it held.
    pub fn controller_left(&self, slot: u8) {
        self.shared.gamepads.left(slot);
    }

    /// Where rumble, lights and the host's ask for motion and touch go
    /// for this session's controllers; `None` for nowhere.
    pub fn set_controller_listener(&self, listener: Option<Arc<dyn ControllerListener>>) {
        self.shared.gamepads.set_listener(listener);
    }

    /// Why the touch controller can't play on `computer` (its name as the
    /// app shows it) now, for the Session Bar's Touch Controller button,
    /// which stays in the bar, disabled, with these words beside it, and
    /// how to turn it on where there is a way. `None` while it can, or
    /// before the computer has said.
    pub fn touch_controller_off(&self, computer: String) -> Option<String> {
        let why = self.controllers_off()?;
        // A guest can't change the owner's computer: it is told how
        // things stand, not what to turn on.
        if self.shared.seat.locked().is_some() {
            return Some(format!("{computer} isn't taking game controllers now."));
        }
        Some(if why.contains("turned off") {
            format!(
                "Game controllers are off on {computer}. Turn on Game Controllers in Pace \
                 Remote's This Computer page there."
            )
        } else {
            format!(
                "Game controllers can't play on {computer}: {}.",
                pace_protocol::text::shown(&why)
            )
        })
    }

    /// Why the controller called `name`, just given `slot`, does not reach
    /// the computer, as a sentence for a notice: the host takes no
    /// controllers (with its reason, which names the fix where there is
    /// one), or no more than it has slots for. `None` when it does reach
    /// it, or while there is no connection to ask. Every app shows these
    /// words, so a refused controller reads the same everywhere.
    pub fn controller_refused(&self, slot: u8, name: String) -> Option<String> {
        if let Some(why) = self.controllers_off() {
            return Some(format!(
                "{name} connected, but game controllers can't reach the computer: {why}."
            ));
        }
        let slots = self.controller_slots();
        (slots > 0 && slot >= slots)
            .then(|| format!("{name} connected, but the computer takes only {slots} controllers."))
    }

    /// The picture preset of this session's computer.
    pub fn picture_preset(&self) -> PicturePreset {
        self.shared.preset_now()
    }

    /// The presets for this session's Picture menu, as each reads on this
    /// device.
    pub fn picture_presets(&self) -> Vec<crate::PresetInfo> {
        crate::preset::listed(*self.shared.device_ask.locked())
    }

    /// Games offered to someone playing: a game controller plays on the
    /// computer, or the mouse was locked to its picture (`mouse_locked`
    /// now) and is free again to press the button. Once for each computer on this device, never to a guest or on a
    /// second screen, and not where the preset already favors motion. Ask
    /// about once a second, while no notice is up or the mouse is locked; `set_picture_preset(Games)` is the yes.
    pub fn take_games_offer(&self, mouse_locked: bool) -> Option<crate::GamesOffer> {
        let played = &self.shared.mouse_played;
        played.fetch_or(mouse_locked, Ordering::Relaxed);
        // A locked mouse can press no button: asked once it is free.
        if mouse_locked || !(played.load(Ordering::Relaxed) || self.shared.gamepads.playing()) {
            return None;
        }
        if self.shared.seat.locked().is_some() {
            return None;
        }
        let ask = *self.shared.device_ask.locked();
        let offer = self.shared.preset_now().games_offer(ask)?;
        let state = self.shared.monitors.locked();
        let (screens, host) = state.screens.as_ref().filter(|_| !state.second_screen)?;
        if screens.get(*host).games_offered {
            return None;
        }
        screens.change(*host, |asked| asked.games_offered = true);
        Some(offer)
    }

    /// Whether the active picture preset prefers fast bilinear scaling over
    /// the extra sharp-filter shader pass (true for Games).
    pub fn prefers_bilinear(&self) -> bool {
        self.shared.preset_now().prefers_bilinear()
    }

    /// Whether pictures are paced to the display's refresh (`PresentPacer`):
    /// for the presets that favor motion, the ones that give up the
    /// picture's size first (Games, and Balanced above 60
    /// frames a second). Asked again when the preset changes.
    /// `PACE_SMOOTH_PRESENT=0` or `1` says so instead of the preset, to
    /// compare the two (the phones' debug builds set it from a launch
    /// argument).
    pub fn smooth_presents(&self) -> bool {
        match std::env::var("PACE_SMOOTH_PRESENT").as_deref() {
            Ok("0") => false,
            Ok("1") => true,
            _ => self.shared.present_first(),
        }
    }

    /// Chooses the picture preset for this computer: remembered for it,
    /// and in effect at once, without connecting again: the host is told
    /// what it asks (`Control::Preset`) and changes its stream at the next
    /// keyframe where it must. A host of 0.1.0, which takes no `Preset`,
    /// is connected to again with what it asks, as 0.1.0 did.
    pub fn set_picture_preset(&self, preset: PicturePreset) {
        if self.shared.preset_now() == preset {
            return;
        }
        *self.shared.preset.locked() = Some(preset);
        if let Some((screens, host)) = &self.shared.monitors.locked().screens {
            screens.change(*host, |asked| {
                asked.preset = preset;
                asked.preset_chosen = true;
            });
        }
        self.shared.tell_preset(true);
    }

    /// Ends the session. The listener hears `Ended` once the host has been
    /// told.
    pub fn close(&self) {
        self.input.locked().take();
    }
}

/// What the desktop app and viewer ask, in Rust: no phone app calls these,
/// so they are not part of the bindings.
impl Session {
    /// Fit to Window or Actual Size, as chosen for this computer; `None`
    /// before one was, or before the computer answered
    /// (`monitors::fills` decides then).
    pub fn picture_size(&self) -> Option<crate::monitors::PictureSize> {
        let state = self.shared.monitors.locked();
        let (screens, host) = state.screens.as_ref()?;
        screens.get(*host).size
    }

    /// Chooses Fit to Window or Actual Size for this computer: remembered
    /// for it, for the app and the viewer alike.
    pub fn set_picture_size(&self, size: crate::monitors::PictureSize) {
        if let Some((screens, host)) = &self.shared.monitors.locked().screens {
            screens.change(*host, |asked| asked.size = Some(size));
        }
    }

    /// The window or tab the picture is drawn in, in physical pixels: the
    /// most of it this device shows now, where that is less than its
    /// display. Call it whenever it may have changed (each frame is fine):
    /// the host hears a new size once it has held still a moment
    /// (`net::shared::VIEW_SETTLES`, half a second), and from then on sends no larger a picture,
    /// so none is made large only to be drawn smaller. A connection's
    /// `Hello` says the latest. Does nothing when either side is 0.
    pub fn set_view(&self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        let mut d = self.shared.display.locked();
        if d.view != Some([width, height]) {
            d.view = Some([width, height]);
            d.view_since = Some(Instant::now());
        }
    }

    /// The most frames a second this device's screen shows changed (the
    /// window moved to another display): a preset that asks for all of it
    /// asks the computer again (`Control::Preset`), with no reconnect.
    pub fn set_screen_fps(&self, fps: u32) {
        let preset = self.shared.preset_now();
        let changed = {
            let mut ask = self.shared.device_ask.locked();
            let before = preset.ask(ask.0, ask.1, ask.2);
            ask.2 = fps;
            before != preset.ask(ask.0, ask.1, ask.2)
        };
        // A host of 0.1.0 hears it at the next connection: moving a window
        // does not reconnect it.
        if changed {
            self.shared.tell_preset(false);
        }
    }

    /// An agent's session: the part of the picture the agent looks at now
    /// (`Control::Looking`), as `[x0, y0, x1, y1]` fractions of it; `None`
    /// for the whole picture. Dropped while the connection is down: the
    /// next screenshot says it again.
    pub fn looking(&self, part: Option<[f64; 4]>) {
        let part = part.map(|p| p.map(|f| (f.clamp(0.0, 1.0) * 65535.0).round() as u16));
        if let Some(tx) = self.shared.to_host.locked().clone() {
            let _ = tx.try_send(pace_protocol::control::Control::Looking { part });
        }
    }

    /// Active network path in plain words ("LAN Direct", "Tailscale Direct",
    /// "Tailscale Relay", "Loopback", "Direct"); empty before connecting.
    pub fn path_label(&self) -> String {
        self.shared.path_label.locked().clone()
    }

    /// What a paste that went says: what it pressed, and a hint where
    /// another key may be wanted; a second soon after the first most
    /// likely means nothing appeared.
    fn pasted_words(&self, host: &str, terminal: bool, keys: PasteKeys, typable: bool) -> Pasted {
        let pressed = self.paste_keys(terminal, keys);
        let again = self
            .pasted_at
            .locked()
            .replace(Instant::now())
            .is_some_and(|at| at.elapsed() < Duration::from_secs(5));
        let linux = self.shared.host_os.locked().as_str() == "linux";
        let (title, detail) = if again {
            (
                "Nothing pasted?".to_owned(),
                if typable {
                    format!(
                        "Some programs don't take {pressed} (xterm, for one). Type it in instead, \
                         or choose what Paste presses in the Session Bar."
                    )
                } else {
                    format!(
                        "Some programs don't take {pressed} (xterm, for one). Choose what Paste \
                         presses in the Session Bar; typing is offered for one line only, since \
                         each typed line would run."
                    )
                },
            )
        } else {
            (
                format!("Sent to {host}'s clipboard, then {pressed}."),
                match (linux, terminal, keys) {
                    (true, true, PasteKeys::Automatic) => {
                        "The paste key of most Linux terminals; xterm has none.".to_owned()
                    }
                    (true, false, PasteKeys::Automatic) => {
                        "For a terminal, turn on the Terminal Keyboard: it pastes with Ctrl+Shift+V."
                            .to_owned()
                    }
                    _ => String::new(),
                },
            )
        };
        Pasted {
            title,
            detail,
            type_label: if typable {
                "Paste as Typing".into()
            } else {
                String::new()
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::trackpad::step;

    /// Where a pointer at fractions `at` of the picture goes for `by`
    /// points of movement over a picture drawn `shown` points in size.
    fn trackpad_step(at: (f64, f64), by: (f64, f64), shown: (f64, f64)) -> (f64, f64) {
        step(None, None, at, (by.0 / shown.0, by.1 / shown.1))
    }
    use crate::touch::{
        GestureMode, GestureSettings, RawTouch, TouchAction, TouchGestures, TouchPhase,
    };

    /// How far one finger stroke moves the pointer, in points, through the
    /// gestures every device shares.
    fn stroke(by: (f64, f64)) -> (f64, f64) {
        let pad = TouchGestures::new(GestureSettings {
            mode: GestureMode::Trackpad,
            units_per_point: 2.0,
            pointer_speed: 1.0,
            natural_scrolling: true,
            tap_and_drag: true,
            three_finger_drag: true,
            zoomable: true,
            picks_monitors: true,
            edge_swipes: false,
        });
        let touch = |x, y, phase| vec![RawTouch { id: 1, x, y, phase }];
        let mut moved = (0.0, 0.0);
        let mut add = |actions: Vec<TouchAction>| {
            for a in actions {
                if let TouchAction::PointerBy { dx, dy, .. } = a {
                    moved = (moved.0 + dx / 2.0, moved.1 + dy / 2.0);
                }
            }
        };
        add(pad
            .touches(touch(400.0, 400.0, TouchPhase::Down), 0.0)
            .actions);
        // Fast enough to be accelerated, touches 8 ms apart.
        for i in 1..=30 {
            let f = f64::from(i) / 30.0;
            let at = touch(400.0 + by.0 * f, 400.0 + by.1 * f, TouchPhase::Moved);
            add(pad.touches(at, 8.0 * f64::from(i)).actions);
        }
        moved
    }

    /// A finger moved the same distance across and down moves the
    /// computer's pointer the same number of its pixels, whatever the shape
    /// and size of what the picture shows (a desk of monitors, one turned
    /// upright, a picture sent smaller) and however large it is drawn.
    #[test]
    fn a_stroke_goes_as_far_across_as_down() {
        let across = stroke((600.0, 0.0));
        let down = stroke((0.0, 600.0));
        assert_eq!((across.1, down.0), (0.0, 0.0));
        assert!((across.0 - down.1).abs() < 1e-9, "{across:?} {down:?}");
        assert!(
            across.0 > 300.0,
            "a quick stroke is accelerated: {across:?}"
        );
        for picture in [
            (3000.0, 1920.0),
            (1080.0, 1920.0),
            (5760.0, 1080.0),
            (944.0, 528.0),
        ] {
            for points_per_pixel in [0.13, 0.5, 2.0] {
                let shown = (picture.0 * points_per_pixel, picture.1 * points_per_pixel);
                // A small part of the stroke, so neither reaches an edge.
                let x = trackpad_step((0.0, 0.0), (across.0 / 100.0, 0.0), shown).0 * picture.0;
                let y = trackpad_step((0.0, 0.0), (0.0, down.1 / 100.0), shown).1 * picture.1;
                assert!(
                    (x - y).abs() < 1e-6,
                    "{picture:?} at {points_per_pixel}: {x} and {y}"
                );
            }
        }
    }
}
