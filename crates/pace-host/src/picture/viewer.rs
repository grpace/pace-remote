//! One device viewing the picture: what it asked for, what it was offered,
//! and how its link stands.

use super::*;

/// What a device said it decodes and wants (`Hello`), which the picture
/// every viewer shares has to suit.
#[derive(Debug, Clone)]
pub struct Offer {
    pub codecs: Vec<Codec>,
    pub codecs_444: Vec<Codec>,
    pub codecs_hw: Vec<Codec>,
    /// Its Video Codec setting, one of `codecs` (`Hello::codec_asked`).
    pub asked: Option<Codec>,
    pub scaled_hevc: bool,
    /// Its decoder takes an H.264 recovery frame (`Hello::h264_recovery`).
    pub h264_recovery: bool,
    /// Its H.264 decoder shows only Constrained Baseline at once
    /// (`Hello::h264_baseline`).
    pub h264_baseline: bool,
    /// The highest frame rate it wants.
    pub max_fps: u32,
    /// The highest bitrate it asked for; 0 for the host's own.
    pub bitrate_kbps: u32,
    /// What it would have given up first when its link cannot carry the
    /// picture.
    pub gives_up: pace_protocol::control::GivesUp,
    /// Whether it would rather have each frame sooner than all of its
    /// detail (`Hello::delay_first`).
    pub delay_first: bool,
}

impl Offer {
    pub(crate) fn decodes(&self, format: Format) -> bool {
        match format.chroma {
            pace_protocol::control::Chroma::Yuv420 => self.codecs.contains(&format.codec),
            pace_protocol::control::Chroma::Yuv444 => self.codecs_444.contains(&format.codec),
        }
    }

    /// Whether it is content with a picture in `format`: it decodes it,
    /// and it is the codec it asked for, or one this host does not make
    /// (`makes`), which a picture of its own could not be either.
    pub(crate) fn takes(&self, format: Format, makes: impl Fn(Codec) -> bool) -> bool {
        self.decodes(format)
            && self
                .asked
                .is_none_or(|codec| codec == format.codec || !makes(codec))
    }
}

/// A device asking to view: its connection, what its `Hello` said, and
/// what the session already settled for it.
pub struct Asking {
    pub peer: Fingerprint,
    /// The roster's name for it, as other viewers are told; may be empty.
    pub name: String,
    pub conn: Conn,
    /// Its connection's window, which says when its link is quiet.
    pub link: RateHandle,
    pub offer: Offer,
    /// Its screen (`Hello::display`, `Hello::scale`).
    pub display: Option<[u32; 2]>,
    pub scale: u32,
    /// The window or tab it draws the picture in, where smaller
    /// (`Hello::view`).
    pub view: Option<[u32; 2]>,
    /// What it remembers wanting shown here, and the privacy screen: taken
    /// only by the device that opens the picture, or comes back to the one
    /// kept for it (`Picture::rejoin`). One that joins takes the picture as
    /// it is, and changes it by saying so (`ChooseMonitor`, `Privacy`).
    pub show: Option<Shown>,
    pub privacy: bool,
    /// How a made screen joins the desktop, and whether that is only what
    /// was remembered (main then gives way to a computer in use).
    pub join: Option<pace_protocol::monitor::Join>,
    pub join_soft: bool,
    /// The device is held upright, so a screen made for it is too.
    pub upright: bool,
    pub metered: bool,
    /// Sound's share of what it is sent, kilobits per second.
    pub audio_kbps: u32,
    /// Its start probe, when its path was probed while the picture opens:
    /// the picture waits a moment for the reading (`steer::StartProbe`).
    pub probed: Option<steer::Probed>,
    /// The device is a guest: its invite and its seat.
    pub guest: Option<GuestOf>,
    /// It opens the computer as a second screen: a picture of its own, of a
    /// screen made for it beside the monitors (`Hub::join`).
    pub second: bool,
}

/// A viewer that is a guest: the invite that let it in, and what it may
/// do, as the owner sets it (`pace_network::guest`).
#[derive(Clone)]
pub struct GuestOf {
    pub invite: u32,
    pub seat: Arc<pace_network::guest::SeatFlags>,
}

/// One device viewing the picture: what the capture thread, the picture
/// and its own session share about it.
pub struct Viewer {
    /// The picture's number for it, from 1.
    pub id: u32,
    /// The roster's name for it; for a guest, the name it gave itself.
    pub name: String,
    /// The device, by its key. Another connection of the same device is
    /// that device coming back, not one more device.
    pub(super) device: Fingerprint,
    /// `Some` for a guest.
    pub guest: Option<GuestOf>,
    /// A guest that may not see what the picture shows now
    /// (`pace_network::guest::sees`): it is sent no frame, pointer or
    /// cursor, and none of its input reaches the computer. Set before its
    /// first frame and whenever the picture or its screens change; true
    /// until then. Always false for one of the owner's devices.
    pub unseen: Arc<AtomicBool>,
    /// Why it is `unseen`, as `unseen_why` reads it back, for the owner's
    /// devices: 0 while it sees the picture.
    pub(super) unseen_why: AtomicU8,
    /// Its screens' count (`SeatFlags::screens_epoch`) as last judged.
    pub(super) screens_judged: AtomicU32,
    pub conn: Conn,
    /// Its connection's window: while the link is quiet (an outage, or the
    /// start of one), nothing it is sent gets through, and a frame made
    /// for it then is one it will skip.
    pub(super) link: RateHandle,
    /// Its own steering's decisions.
    pub knobs: Knobs,
    pub(super) offer: Offer,
    /// What it asks of the picture now: its `Hello`'s frame rate, bitrate
    /// and what gives way first, or the `Preset` it sent since. `offer`
    /// keeps what `Hello` said.
    pub(super) asked_fps: AtomicU32,
    pub(super) asked_kbps: AtomicU32,
    /// The ceiling its steering was last given (`Picture::follow_ceilings`).
    pub(super) cap_kbps: AtomicU32,
    /// True when `gives_up` is `GivesUp::Size` (Games,
    /// Balanced >60 fps): stays in 4:2:0 at every rate and refresh.
    pub(super) asked_gives_up_size: AtomicBool,
    /// Whether it puts the delay first now (Games).
    pub(super) asked_delay_first: AtomicBool,
    /// Its screen as it last said (`frames::pack_display`), or
    /// [`NO_LIMIT`].
    pub(super) display: AtomicU64,
    /// The window or tab it draws the picture in, as it last said
    /// (`frames::pack_view`), or [`NO_LIMIT`].
    pub(super) view: AtomicU64,
    /// Frames cut and waiting for its send task.
    pub(super) queue: Mutex<VecDeque<Arc<Cut>>>,
    pub(super) ready: tokio::sync::Notify,
    /// The rung whose frames it is handed, and the one it is to ride
    /// (`rungs`): it moves when a keyframe of that one is made.
    pub(super) rung: AtomicU8,
    pub(super) aim: AtomicU8,
    /// The capture time of the last frame it was handed: a frame it moves
    /// at was captured after it, which is how its viewer tells a move
    /// from a late datagram (`pace_protocol::video`, "Streams").
    pub(super) last_us: AtomicU64,
    /// The last frame it was handed is H.264, whose recovery frames only
    /// some decoders take (`Viewer::takes_recovery`).
    pub(super) sent_h264: AtomicBool,
    /// What placing it remembers between looks.
    pub(super) standing: Mutex<Standing>,
    /// It takes nothing until the next keyframe it can decode: it just
    /// joined, fell too far behind, or its link came back.
    pub(super) resync: AtomicBool,
    /// Frames captured before this are stale for it (its link was out).
    pub(super) since_us: AtomicU64,
    /// The first frame it was sent since it last started again: a request
    /// to resend an earlier one is for a frame it was never sent.
    pub(super) from_frame: AtomicU32,
    /// Its link is out, or it said its picture is off its screen: it
    /// neither holds the capture nor counts in what the encoder is set to.
    pub(super) down: AtomicBool,
    /// It said its picture is off its screen (`Control::StreamHidden`).
    pub(super) hidden: AtomicBool,
    pub keys: KeyInFlight,
    /// The last change of the stream (`Control::Upcoming`) it has a decoder
    /// ready for, by its number.
    pub warm: AtomicU32,
    /// Recovery frames it asked for (`pace_protocol::video`, "Recovery").
    pub recovering: Recovering,
    /// The newest frame its viewer said it handed its decoder:
    /// `stream << 32 | frame`, with bit 48 set once there is one.
    pub(super) decoded: AtomicU64,
    /// The largest datagram its connection takes, as last read.
    pub(super) max_datagram: AtomicU32,
    /// When it last moved the pointer, Unix micros: it is not told where
    /// the pointer is while it is the one moving it.
    pub(super) moved_us: AtomicU64,
    /// It has the mouse locked, so it draws the pointer where this host
    /// says, even while it is the one moving it.
    pub follows_pointer: AtomicBool,
    /// It shows the computer's own pointer, drawn into the picture
    /// (`Control::DrawPointer`), not one of its own.
    pub(super) draws_pointer: AtomicBool,
    /// The next pointer datagram's number.
    pub(super) pointer_seq: AtomicU32,
    /// When it joined.
    pub(super) joined: Instant,
}

/// What placing a viewer on a rung remembers between looks.
#[derive(Default)]
pub(super) struct Standing {
    /// Since when its link has called for the other rung.
    pub(super) leaning: Option<Instant>,
    /// When it was last told to move.
    pub(super) moved: Option<Instant>,
    /// When a keyframe of the rung it is to ride was last asked for.
    pub(super) asked: Option<Instant>,
    /// A guest that asked for a keyframe rides the low rung until then.
    pub(super) down_until: Option<Instant>,
    /// Since when it has taken nothing, waiting for a keyframe of the
    /// rung it rides.
    pub(super) owed: Option<Instant>,
}

/// What handing a viewer a frame came to.
#[derive(PartialEq, Eq)]
pub(super) enum Offered {
    /// Queued for it, or not its frame.
    Nothing,
    /// It fell too far behind just now, lost its queue, and needs a
    /// keyframe.
    FellBehind,
    /// It moved to this frame's rung.
    Moved,
}

impl Viewer {
    /// Whether it shows the computer's own pointer, drawn into the
    /// picture.
    pub fn draws_pointer(&self) -> bool {
        self.draws_pointer.load(Ordering::Relaxed)
    }

    /// A guest sent nothing of the picture now: the computer shows its
    /// sign-in screen, lock screen or a permission prompt (`blind`), or a
    /// screen this guest may not see.
    pub fn shut_out(&self, blind: bool) -> bool {
        self.guest.is_some() && (blind || self.unseen.load(Ordering::Acquire))
    }

    /// Why a guest is sent nothing of the picture now, as the picture
    /// last judged it: `None` while it sees it, and for anyone else.
    pub fn unseen_why(&self) -> Option<pace_protocol::control::GuestUnseen> {
        use pace_protocol::control::GuestUnseen;
        match self.unseen_why.load(Ordering::Acquire) {
            1 => Some(GuestUnseen::Gone),
            2 => Some(GuestUnseen::Elsewhere),
            3 => Some(GuestUnseen::OneScreen),
            _ => None,
        }
    }

    /// The rung whose frames it is handed now.
    pub fn rung(&self) -> u8 {
        self.rung.load(Ordering::Relaxed)
    }

    /// The rung it is to ride: the one it rides, or the one it moves to
    /// at that rung's next keyframe.
    pub(super) fn aim(&self) -> u8 {
        self.aim.load(Ordering::Relaxed)
    }

    pub(super) fn lock_standing(&self) -> MutexGuard<'_, Standing> {
        self.standing.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn screen(&self) -> Option<ViewerScreen> {
        match self.display.load(Ordering::Relaxed) {
            NO_LIMIT => None,
            packed => Some(frames::unpack_display(packed)),
        }
    }

    /// The most of the picture it shows: its screen, within the window or
    /// tab it draws the picture in, unless the picture is of a screen made
    /// for it (`made`), which is its screen's size. `None` for no limit.
    pub(super) fn shows(&self, made: bool) -> Option<[u32; 2]> {
        let screen = self.screen()?;
        Some(frames::within(
            [screen.width, screen.height],
            frames::unpack_view(self.view.load(Ordering::Relaxed)),
            made,
        ))
    }

    /// The next frame for this viewer's send task.
    pub async fn next(&self, picture: &Picture) -> Arc<Cut> {
        loop {
            let cut = self.lock_queue().pop_front();
            if let Some(cut) = cut {
                picture.room.made();
                return cut;
            }
            self.ready.notified().await;
        }
    }

    pub(super) fn lock_queue(&self) -> MutexGuard<'_, VecDeque<Arc<Cut>>> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Hands the viewer a frame, from the capture thread: one of the rung
    /// it rides, or the keyframe it moves to another rung at. `blind`: the
    /// computer shows its sign-in screen, its lock screen or a permission
    /// prompt, of which a guest is sent no picture. `leaving`: the other
    /// rung is making a keyframe of this same moment, so a viewer that is
    /// to move there takes nothing more of this one.
    pub(super) fn offer(&self, cut: &Arc<Cut>, blind: bool, leaving: bool) -> Offered {
        if self.shut_out(blind) {
            // What waits for it is of the same screen; it starts again at
            // a keyframe once the desktop, or its own screen, is back.
            if !self.resync.swap(true, Ordering::Relaxed) {
                self.forget(&mut self.lock_queue());
            }
            return Offered::Nothing;
        }
        // A viewer whose link is out is handed nothing: it starts again,
        // at a keyframe made then, when the link is back
        // (`Viewer::start_again`). Queued for it meanwhile, frames would
        // only fill its queue and cost the others a keyframe each time
        // it overflowed.
        if self.down.load(Ordering::Relaxed)
            || cut.meta.capture_us < self.since_us.load(Ordering::Relaxed)
        {
            return Offered::Nothing;
        }
        let (rides, aims) = (self.rung(), self.aim());
        if cut.rung() != rides {
            // Not its rung's, unless it is the keyframe it moves at: of
            // the rung it is to ride, in a format it decodes, and captured
            // after everything it was handed.
            if cut.rung() != aims
                || !cut.meta.keyframe
                || !self.offer.decodes(cut.meta.format)
                || cut.meta.capture_us <= self.last_us.load(Ordering::Relaxed)
            {
                return Offered::Nothing;
            }
            let mut queue = self.lock_queue();
            // What waits of the rung it leaves is behind this keyframe.
            self.forget(&mut queue);
            self.rung.store(cut.rung(), Ordering::Relaxed);
            self.from_frame.store(cut.meta.frame, Ordering::Relaxed);
            self.resync.store(false, Ordering::Relaxed);
            self.last_us.store(cut.meta.capture_us, Ordering::Relaxed);
            self.sent_h264
                .store(cut.meta.format.codec == Codec::H264, Ordering::Relaxed);
            self.keys.queued();
            self.recovering.keyframe();
            queue.push_back(cut.clone());
            drop(queue);
            self.ready.notify_one();
            return Offered::Moved;
        }
        if rides != aims && leaving {
            // The keyframe it moves at is being made of this very moment:
            // a frame of this rung beside it would be of the same capture
            // time, and its viewer could not tell which came last. Its
            // chain here ends; only a keyframe starts it again.
            self.resync.store(true, Ordering::Relaxed);
            return Offered::Nothing;
        }
        let mut queue = self.lock_queue();
        let mut fell_behind = Offered::Nothing;
        if !self.resync.load(Ordering::Relaxed) && queue.len() >= QUEUE_MOST {
            self.forget(&mut queue);
            self.resync.store(true, Ordering::Relaxed);
            fell_behind = Offered::FellBehind;
        }
        if self.resync.load(Ordering::Relaxed) {
            if !cut.meta.keyframe || !self.offer.decodes(cut.meta.format) {
                return fell_behind;
            }
            self.from_frame.store(cut.meta.frame, Ordering::Relaxed);
            self.resync.store(false, Ordering::Relaxed);
        }
        // A frame that the answer about to be made skips would only reach
        // the viewer ahead of that answer, to be dropped there.
        if self.recovering.stale(&cut.meta) {
            return fell_behind;
        }
        if cut.meta.keyframe {
            self.keys.queued();
            self.recovering.keyframe();
        } else if let Some(skip) = cut.meta.recovers_from {
            self.recovering.queued(skip, cut.meta.frame);
        }
        self.last_us.store(cut.meta.capture_us, Ordering::Relaxed);
        self.sent_h264
            .store(cut.meta.format.codec == Codec::H264, Ordering::Relaxed);
        queue.push_back(cut.clone());
        drop(queue);
        self.ready.notify_one();
        fell_behind
    }

    /// Empties the queue: none of it is sent.
    pub(super) fn forget(&self, queue: &mut VecDeque<Arc<Cut>>) {
        queue.clear();
        self.keys.queued.store(0, Ordering::Relaxed);
        self.recovering.answer.fetch_and(!QUEUED, Ordering::Relaxed);
        self.recovering.superseded();
    }

    /// The link went silent: until it is back this viewer neither holds
    /// the capture nor counts in what the encoder is set to.
    pub fn link_down(&self, picture: &Picture) {
        self.down.store(true, Ordering::Relaxed);
        picture.merge();
        picture.room.made();
    }

    /// Starts this viewer again from the screen as it is now: what waits
    /// for it and what was captured before now are stale, and the next
    /// keyframe is the first thing it is sent. After an outage, and when a
    /// frame could not be sent to it whole.
    pub fn start_again(&self, picture: &Picture) {
        self.since_us.store(now_micros(), Ordering::Relaxed);
        {
            let mut queue = self.lock_queue();
            self.forget(&mut queue);
            self.resync.store(true, Ordering::Relaxed);
        }
        self.down
            .store(self.hidden.load(Ordering::Relaxed), Ordering::Relaxed);
        picture.needs_key(self);
        picture.merge();
        picture.room.made();
    }

    /// The viewer's picture went off its screen, or came back. Hidden it
    /// is handed nothing, as with its link out; shown again it starts from
    /// a keyframe of the screen as it is then, once the display is awake.
    pub fn set_hidden(self: &Arc<Self>, picture: &Arc<Picture>, hidden: bool) {
        if self.hidden.swap(hidden, Ordering::Relaxed) == hidden {
            return;
        }
        self.knobs.hidden.store(hidden, Ordering::Relaxed);
        tracing::info!(
            "{}: its picture is {}",
            shown_name(&self.name),
            if hidden { "hidden" } else { "shown again" }
        );
        if hidden {
            self.link_down(picture);
            picture.let_sleep();
        } else {
            picture.wake_for(self);
        }
    }

    /// The highest frame rate it asks for now.
    pub(super) fn max_fps(&self) -> u32 {
        self.asked_fps.load(Ordering::Relaxed)
    }

    /// The bitrate it asks for now; 0 for the host's own.
    pub(super) fn bitrate_asked(&self) -> u32 {
        self.asked_kbps.load(Ordering::Relaxed)
    }

    /// What it would have the host give up first now.
    pub(super) fn gives_up(&self) -> pace_protocol::control::GivesUp {
        if self.asked_gives_up_size.load(Ordering::Relaxed) {
            pace_protocol::control::GivesUp::Size
        } else {
            pace_protocol::control::GivesUp::FrameRate
        }
    }

    /// Takes what a new picture preset asks (`Control::Preset`).
    pub(super) fn set_asked(
        &self,
        max_fps: u32,
        bitrate_kbps: u32,
        gives_up: pace_protocol::control::GivesUp,
        delay_first: bool,
    ) {
        self.asked_delay_first.store(delay_first, Ordering::Relaxed);
        self.asked_fps.store(max_fps, Ordering::Relaxed);
        self.asked_kbps.store(bitrate_kbps, Ordering::Relaxed);
        self.asked_gives_up_size.store(
            gives_up == pace_protocol::control::GivesUp::Size,
            Ordering::Relaxed,
        );
    }

    /// Whether a request to resend `frame` of `stream` is for one this
    /// viewer was sent since it last started again, on the rung it rides.
    pub fn was_sent(&self, stream: u16, frame: u32) -> bool {
        let from = self.from_frame.load(Ordering::Relaxed);
        stream == self.rung() as u16
            && !self.resync.load(Ordering::Relaxed)
            && (frame == from || from.wrapping_sub(frame) > u32::MAX / 2)
    }

    /// The viewer's receiver report named the newest frame it handed its
    /// decoder.
    pub fn note_decoded(&self, stream: u16, frame: u32) {
        self.decoded.store(
            1 << 48 | (stream as u64) << 32 | frame as u64,
            Ordering::Relaxed,
        );
    }

    /// The newest frame of `stream` the viewer handed its decoder, if it
    /// said so.
    pub(super) fn decoded_of(&self, stream: u16) -> Option<u32> {
        let d = self.decoded.load(Ordering::Relaxed);
        (d >> 48 == 1 && (d >> 32) as u16 == stream).then_some(d as u32)
    }

    /// The viewer gave up on a frame, or lost several whole and is having
    /// them sent again, and asks for a frame that refers only to the ones
    /// before it (`pace_protocol::video`, "Recovery"). Repeats of a request
    /// already taken, or answered by a frame on its way, are let go; a
    /// request from before what it was sent since it last started again
    /// can only be answered with a keyframe.
    pub fn asked_to_recover(&self, picture: &Picture, req: RecoveryRequest) {
        if req.stream != self.rung() as u16
            || self.resync.load(Ordering::Relaxed)
            || self.keys.on_the_way()
            || self.recovering.covers(req.from, req.resending)
        {
            return;
        }
        if !self.was_sent(req.stream, req.from) || !self.takes_recovery() {
            if req.resending {
                return;
            }
            tracing::debug!(
                "{}: lost from frame {}, {}",
                shown_name(&self.name),
                req.from,
                if self.takes_recovery() {
                    "before what it was sent since its keyframe"
                } else {
                    "and its decoder takes no H.264 recovery frame"
                }
            );
            picture.needs_key(self);
            return;
        }
        tracing::debug!(
            "{}: has nothing from frame {} of stream {} on{}",
            shown_name(&self.name),
            req.from,
            req.stream,
            if req.resending {
                " (asked early, beside resends)"
            } else {
                ""
            }
        );
        self.recovering.asked(req.from, req.resending);
        // Before the capture thread is woken to answer: the frame it holds
        // and every frame waiting here were made before the request, and
        // sent first they would only hold the answer back by as long as
        // they take to cross (after an outage, a queue's worth on a path
        // that is catching up).
        if picture.answers_recovery(self.rung()) {
            self.supersede(picture, req.from);
        }
        picture.ask_recovery(self.rung(), req.from, !req.resending);
    }

    /// The link was quiet long enough to be an outage, and has come back:
    /// what this viewer was sent from frame `from` on may be lost, and
    /// what waited here through it is stale. Where the encoder answers
    /// with recovery frames, it is asked for one at once, as if the viewer
    /// had asked beside its resends, which it may also do, a round trip
    /// later, when it sees what it lacks. Where it does not, what waits
    /// is sent as before.
    pub fn stale_after_quiet(&self, picture: &Picture, from: u32) {
        let rung = self.rung();
        if !picture.answers_recovery(rung)
            || !self.takes_recovery()
            || self.resync.load(Ordering::Relaxed)
            || self.keys.on_the_way()
            || !self.was_sent(rung as u16, from)
            || self.recovering.covers(from, true)
        {
            return;
        }
        tracing::debug!(
            "{}: its link came back from a quiet spell: frame {from} on may be lost",
            shown_name(&self.name)
        );
        self.recovering.asked(from, true);
        self.supersede(picture, from);
        picture.ask_recovery(rung, from, false);
    }

    /// Whether this viewer's decoder takes a recovery frame of what it is
    /// sent now: in HEVC and AV1 every decoder does; in H.264 only one
    /// that said so (`Hello::h264_recovery`), since the frame's
    /// `frame_num` skips the frames it lacks. One that does not is
    /// answered with a keyframe.
    fn takes_recovery(&self) -> bool {
        self.offer.h264_recovery || !self.sent_h264.load(Ordering::Relaxed)
    }

    /// An answer skipping from `from` on is expected of the encoder: what
    /// waits for this viewer that it skips is dropped, and nothing more it
    /// skips is queued, sent or sent again until the answer is queued.
    pub(super) fn supersede(&self, picture: &Picture, from: u32) {
        self.recovering.supersede(from);
        let dropped = {
            let mut queue = self.lock_queue();
            let before = queue.len();
            // Only up to the first answer already waiting: what follows it
            // refers to it.
            let answer = queue
                .iter()
                .position(|cut| !self.recovering.stale(&cut.meta))
                .unwrap_or(queue.len());
            for cut in queue.drain(..answer) {
                // An answer to an earlier request, which this one goes
                // past: it is not sent.
                if cut.meta.recovers_from.is_some() {
                    self.recovering.left(cut.meta.frame, None);
                }
            }
            before - queue.len()
        };
        if dropped > 0 {
            tracing::debug!(
                "{}: {dropped} frames waiting were stale (it lacks frame {from} on)",
                shown_name(&self.name)
            );
            picture.room.made();
        }
    }

    /// The encoder could not answer a request flagged resending: what the
    /// viewer asks to have sent again is sent after all.
    pub(super) fn not_superseded(&self) {
        self.recovering.superseded();
        self.recovering.unanswered();
    }

    /// This viewer moved the pointer just now.
    pub fn moved(&self) {
        self.moved_us.store(now_micros(), Ordering::Relaxed);
    }

    /// Whether this viewer's link is quiet: what it was sent lately has
    /// gone unacknowledged for longer than a live path leaves it. A frame
    /// captured for it now waits behind QUIC's window and, when the link
    /// is out, is one it skips: the capture waits instead
    /// (`Picture::has_room`), and the frame it makes when the link is
    /// heard again is of the screen as it is then.
    pub fn link_quiet(&self) -> bool {
        self.link.quiet()
    }

    /// Notes the largest datagram this viewer's connection takes, which
    /// the next frames are cut to fit.
    pub fn note_datagram_size(&self) {
        let max = self.conn.max_datagram_size().unwrap_or(1100);
        self.max_datagram.store(max as u32, Ordering::Relaxed);
    }

    /// Whether this viewer counts in what the encoder is set to: its link
    /// works.
    pub(super) fn votes(&self) -> bool {
        !self.down.load(Ordering::Relaxed) && !self.knobs.outage.load(Ordering::Relaxed)
    }

    /// What placing it on a rung goes by, with the main rung in `format`.
    /// `makes`: whether this host makes a codec.
    pub(super) fn reading(
        &self,
        format: Format,
        makes: &dyn Fn(Codec) -> bool,
        now: Instant,
    ) -> Reading {
        Reading {
            guest: self.guest.is_some(),
            takes_main: self.offer.takes(format, makes),
            limited: self.knobs.limited.load(Ordering::Relaxed),
            votes: self.votes(),
            kbps: self.knobs.encoder_kbps.load(Ordering::Relaxed),
            fps: self.knobs.fps.load(Ordering::Relaxed),
            scale: self.knobs.scale.load(Ordering::Relaxed),
            decoder: self.knobs.decoder_limited.load(Ordering::Relaxed),
            aim: self.aim(),
            sent_down: self
                .lock_standing()
                .down_until
                .is_some_and(|until| now < until),
        }
    }
}
