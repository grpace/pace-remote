//! The hub every session joins a picture through: it opens the picture
//! for the first viewer, closes it after the last, and fits one picture
//! to every viewer's screen. A device opened as a second screen gets a
//! picture of its own (its own capture, encoder and input), so a screen
//! made beside the computer's monitors for it never takes the place of
//! what the other devices view.

use super::*;

/// What a session needs once its device is viewing.
pub struct Joined {
    pub picture: Arc<Picture>,
    pub viewer: Arc<Viewer>,
    /// The viewer's steering, to run for as long as its session lasts.
    pub steering: (steer::Plan, crate::rate::Controller, crate::rate::Ladder),
    /// For `Welcome`.
    pub made: Made,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub monitors: Monitors,
    /// This device opened the picture, rather than joining one that was
    /// open.
    pub opened: bool,
}

/// The reason a device is not let in to a picture that is open, in words
/// for it.
#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

/// The host's pictures: the computer's own, open while any device but a
/// second screen views it, and each second screen's, which only its own
/// device views.
#[derive(Default)]
pub struct Hub {
    pub(super) state: tokio::sync::Mutex<HubState>,
}

#[derive(Default)]
pub(super) struct HubState {
    /// The picture of the computer's screens, which every device views but
    /// one opened as a second screen.
    pub(super) open: Option<Arc<Picture>>,
    /// Nobody views the open picture: it is kept for this device until
    /// then ([`WARM_FOR`]).
    warm: Option<(Fingerprint, Instant)>,
    /// Each device's second screen: a picture of a screen made for it
    /// alone, beside the computer's monitors.
    seconds: Vec<Second>,
    /// Pictures before, while they let go of their screens and encoders.
    closing: Vec<Arc<Picture>>,
    /// The host is stopping: a picture closes with its last viewer.
    stopping: bool,
}

/// One device's second screen: a picture made for it
/// (`Picture::second`).
struct Second {
    picture: Arc<Picture>,
    /// Nobody views it: kept for its device until then.
    warm: Option<Instant>,
}

/// How a device left the picture, as its connection's end says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaving {
    /// It said it was leaving.
    Closed,
    /// It said it was connecting again at once (a change of picture
    /// preset): what it had waits for it.
    Back,
    /// Its connection dropped.
    Lost,
}

impl HubState {
    /// Waits, three seconds at most, for the pictures before to let go of
    /// what the next one opens.
    async fn let_go(&mut self) {
        let by = tokio::time::Instant::now() + LETS_GO;
        for old in std::mem::take(&mut self.closing) {
            let _ = tokio::time::timeout_at(by, old.wait_closed()).await;
        }
    }

    /// Closes `picture`, which nobody views now, out of the way of the
    /// next.
    fn retire(&mut self, picture: &Arc<Picture>) {
        tokio::spawn(picture.clone().close());
        self.closing.push(picture.clone());
    }
}

impl Hub {
    /// Lets a device view: it opens the picture when nobody has it open,
    /// and joins it otherwise. A device opened as a second screen opens a
    /// picture of its own instead, whoever else is here. An error is the
    /// reason, for the device.
    pub async fn join(&self, asking: Asking, settings: &StreamSettings) -> anyhow::Result<Joined> {
        let mut state = self.state.lock().await;
        // Nothing opens once the host has let go of everything (`stop`).
        if state.stopping {
            anyhow::bail!("the computer is stopping");
        }
        if asking.second && asking.guest.is_none() {
            return Self::join_second(&mut state, asking, settings).await;
        }
        if let Some(picture) = state.open.clone() {
            let warm = state.warm.take();
            if picture.ended.borrow().is_none() {
                match warm {
                    None => return picture.admit(asking).map_err(anyhow::Error::new),
                    // The device that left it, back within moments: the
                    // picture is as it left it, the encoder open.
                    Some((device, until)) if device == asking.peer && asking.guest.is_none() => {
                        tracing::info!("the viewer came back: the screen and the encoder are open");
                        let joined = picture.rejoin(asking);
                        // Turned away, it is still kept until then, and
                        // closed then (`Hub::cool`).
                        if joined.is_err() {
                            state.warm = Some((device, until));
                        }
                        return joined.map_err(anyhow::Error::new);
                    }
                    // Another device opens a picture of its own, as it
                    // would have had the picture closed already.
                    Some(_) => {}
                }
            }
            // It failed, and its sessions are on their way out, or it was
            // kept for another device: this device opens the next one.
            state.open = None;
            state.retire(&picture);
        }
        // The picture before needs a moment to release the screen and the
        // encoder: up to three seconds, and then on regardless.
        state.let_go().await;
        let joined = Picture::open(asking, settings.clone()).await?;
        state.open = Some(joined.picture.clone());
        Ok(joined)
    }

    /// A device opened as a second screen: its own picture, kept for it a
    /// moment after it left, or a new one.
    async fn join_second(
        state: &mut HubState,
        asking: Asking,
        settings: &StreamSettings,
    ) -> anyhow::Result<Joined> {
        let device = asking.peer;
        if let Some(at) = state
            .seconds
            .iter()
            .position(|s| s.picture.second == Some(device))
        {
            let second = &mut state.seconds[at];
            if second.picture.ended.borrow().is_none() {
                let picture = second.picture.clone();
                let joined = match second.warm.take() {
                    Some(until) => {
                        tracing::info!(
                            "the second screen came back: its screen and encoder are open"
                        );
                        let joined = picture.rejoin(asking);
                        if joined.is_err() {
                            second.warm = Some(until);
                        }
                        joined
                    }
                    // Its last connection is on its way out: the new one
                    // has the same screen, fitted to the device as it is
                    // now (a foldable opened while it reconnected).
                    None => picture.rejoin(asking),
                };
                return joined.map_err(anyhow::Error::new);
            }
            let ended = state.seconds.remove(at);
            state.retire(&ended.picture);
        }
        state.let_go().await;
        let joined = Picture::open(asking, settings.clone()).await?;
        state.seconds.push(Second {
            picture: joined.picture.clone(),
            warm: None,
        });
        Ok(joined)
    }

    /// A device's session ended. The picture closes with the last one, or
    /// a moment later when that device may come back for it.
    pub async fn leave(
        self: &Arc<Self>,
        picture: &Arc<Picture>,
        viewer: &Arc<Viewer>,
        device: Fingerprint,
        how: Leaving,
    ) {
        let closing = {
            let mut state = self.state.lock().await;
            let empty = picture.remove(viewer);
            if !empty {
                picture.left(device, how);
            }
            let open = state
                .open
                .as_ref()
                .is_some_and(|open| Arc::ptr_eq(open, picture));
            let second = state
                .seconds
                .iter()
                .position(|s| Arc::ptr_eq(&s.picture, picture));
            let held = open || second.is_some();
            if empty && held && !state.stopping && picture.keeps_for(viewer, how) {
                let until = Instant::now() + WARM_FOR;
                match second {
                    Some(at) => state.seconds[at].warm = Some(until),
                    None => state.warm = Some((device, until)),
                }
                picture.went_warm(how);
                let (hub, picture) = (self.clone(), picture.clone());
                tokio::spawn(async move { hub.cool(picture, until).await });
                false
            } else if empty && held {
                match second {
                    Some(at) => drop(state.seconds.remove(at)),
                    None => state.open = None,
                }
                state.retire(picture);
                true
            } else {
                false
            }
        };
        if closing {
            let _ = tokio::time::timeout(LETS_GO, picture.wait_closed()).await;
        }
    }

    /// Closes a picture kept for a device that did not come back.
    async fn cool(&self, picture: Arc<Picture>, until: Instant) {
        tokio::time::sleep_until(until.into()).await;
        {
            let mut state = self.state.lock().await;
            let open = state
                .open
                .as_ref()
                .is_some_and(|open| Arc::ptr_eq(open, &picture));
            let second = state
                .seconds
                .iter()
                .position(|s| Arc::ptr_eq(&s.picture, &picture));
            // Taken since, or kept again for a later leaving.
            match second {
                Some(at) if state.seconds[at].warm == Some(until) => {
                    state.seconds.remove(at);
                }
                None if open && state.warm.is_some_and(|(_, at)| at == until) => {
                    state.warm = None;
                    state.open = None;
                }
                _ => return,
            }
            state.closing.push(picture.clone());
        }
        tracing::debug!("nobody came back: the screen and the encoder are let go");
        picture.close().await;
    }

    /// The host is stopping, and its viewers were told: every picture
    /// closes, viewed or kept, and this waits for their threads to let go
    /// of the screens and the encoders, [`STOP_WAIT`] at most. Returns
    /// whether they all did. The process must not end with one still in
    /// an encoder (`crate::end`). A session that leaves later finds
    /// nothing to keep or close.
    pub async fn stop(&self) -> bool {
        let by = tokio::time::Instant::now() + STOP_WAIT;
        // A device joining holds the hub while its picture opens.
        let Ok(mut state) = tokio::time::timeout_at(by, self.state.lock()).await else {
            return false;
        };
        state.stopping = true;
        state.warm = None;
        let mut pictures: Vec<Arc<Picture>> = state.open.take().into_iter().collect();
        pictures.extend(
            std::mem::take(&mut state.seconds)
                .into_iter()
                .map(|s| s.picture),
        );
        pictures.append(&mut state.closing);
        drop(state);
        let closing: Vec<_> = pictures
            .into_iter()
            .map(|picture| tokio::spawn(picture.close()))
            .collect();
        let mut all = true;
        for closed in closing {
            all &= tokio::time::timeout_at(by, closed).await.is_ok();
        }
        all
    }
}

/// The largest fitted picture any of `viewers` shows: what that viewer's
/// screen and frame rate (within the host's `max_fps`) hold the picture
/// to (`size_limit`), which the picture is made to fit. `None` when one of
/// them takes any size. A screen made for a viewer (`made`) stands as the
/// device is held, which a device held upright names lying down: each
/// screen is turned to stand as the picture does (`frames::facing`).
pub(super) fn fit_of(
    viewers: &[Arc<Viewer>],
    source: (u32, u32),
    settings: &StreamSettings,
    made: bool,
) -> Option<(u32, u32)> {
    let (max_fps, most) = (settings.max_fps, settings.most_pixels);
    let mut best: Option<((u32, u32), u64)> = None;
    // The owner's devices decide the size; a guest's screen counts only
    // while none of them is viewing.
    let owners = viewers.iter().any(|v| v.guest.is_none());
    for v in viewers.iter().filter(|v| !owners || v.guest.is_none()) {
        let [w, h] = v.shows(made)?;
        let turned = made && (source.1 > source.0) != (h > w);
        let screen = if turned { (h, w) } else { (w, h) };
        let fps = v.max_fps().clamp(1, max_fps);
        let limit = frames::size_limit(source, Some(screen), fps, most)?;
        // The most of the source's shape the limit holds, whatever size a
        // capture that scales itself is now.
        let fitted = crate::platform::fit_within(frames::largest(source), limit);
        let area = fitted.0 as u64 * fitted.1 as u64;
        if best.is_none_or(|(_, most)| area > most) {
            best = Some((limit, area));
        }
    }
    best.map(|(limit, _)| limit)
}

/// Puts the knobs of a rung's riders together for the capture thread:
/// the lowest bitrate, frame rate and size any of them whose link works
/// calls for (a viewer whose link is out has no say, unless none is left
/// that has), and which of them holds the rung down when another could
/// take more. Nothing changes while the rung has no rider.
pub(super) fn put_together<'a>(
    wants: &Wants,
    riders: impl Iterator<Item = &'a Arc<Viewer>> + Clone,
) {
    let any_votes = riders.clone().any(|v| v.votes());
    let voters = || riders.clone().filter(move |v| !any_votes || v.votes());
    let least = |knob: &dyn Fn(&Knobs) -> u32| voters().map(|v| knob(&v.knobs)).min();
    let Some(kbps) = least(&|k| k.encoder_kbps.load(Ordering::Relaxed)) else {
        return;
    };
    let fps = least(&|k| k.fps.load(Ordering::Relaxed)).unwrap_or(1);
    let scale = least(&|k| k.scale.load(Ordering::Relaxed)).unwrap_or(100);
    wants.encoder_kbps.store(kbps, Ordering::Relaxed);
    wants.fps.store(fps, Ordering::Relaxed);
    wants.scale.store(scale, Ordering::Relaxed);
    // Who holds it down: the voter with the least to spend, when another
    // rider could take more.
    let holder = voters()
        .min_by_key(|v| v.knobs.target_kbps.load(Ordering::Relaxed))
        .filter(|_| riders.clone().nth(1).is_some())
        .map_or(0, |v| v.id);
    wants.holder.store(holder, Ordering::Relaxed);
}

/// The size limit as the capture thread is told it.
pub(super) fn pack_fit(fit: Option<(u32, u32)>) -> u64 {
    match fit {
        Some((w, h)) => frames::pack_display(w, h, 100),
        None => frames::ANY_SIZE,
    }
}
