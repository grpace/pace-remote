//! The picture's two rungs, and who rides which.
//!
//! One encode serves every device while they are alike. When they are
//! not, the host makes the picture twice: the **main rung** for the
//! owner's devices that keep up with the best of them, and the **low
//! rung**, a second encode at the rate, frame rate and size the slowest
//! link calls for, in a format every device on it decodes. Each rung is
//! what its slowest rider would get alone, so a phone on a weak link, or a
//! device that decodes less, no longer sets the picture on the desk.
//!
//! | Rides the main rung | Rides the low rung |
//! |---|---|
//! | An owner's device whose link holds at least half the best one's rate | An owner's device whose link showed a limit under half the best one's rate, until it holds seven tenths of it again, at the main rung's frame rate and size |
//! | A device whose decoder keeps up, or the only one leading | A device whose decoder does not, while another leads the main rung, until it shows the main rung's frame rate and size again |
//! | A guest that keeps up with what the owner's devices are sent | A guest that does not, that asked for a keyframe lately, or whose decoder does not keep up |
//! | Whoever decodes the main rung's format, in the codec it asked for when it asked for one | Whoever does not |
//!
//! **A guest never lowers the owner's picture.** While one of the owner's
//! devices views, a guest has no say in a rung that device rides: not in
//! its bitrate, frame rate, size or format, and a keyframe a guest needs
//! is made on the low rung, where it then rides for a while.
//!
//! Never more than two encodes, and the second only while a device needs
//! it: it opens when the first device is to ride it and closes a little
//! after the last one left. Where a second encoder will not start (a GPU
//! out of encode sessions), every device shares the one picture as before
//! (`Low::refuse`), and the host tries again later.
//!
//! This module decides ([`lean`]) and holds what the capture thread and
//! the sessions share about the low rung ([`Low`]). The encoder itself is
//! the capture thread's (`super::frames`).

use crate::{encode::Format, steer::Wants};
use pace_protocol::now_micros;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering},
    },
    time::Duration,
};

/// The rung made for the owner's devices that keep up: stream 0 on the
/// wire.
pub const MAIN: u8 = 0;
/// The second, smaller encode: stream 1 on the wire.
pub const LOW: u8 = 1;

/// How long a link must call for the low rung before its device is moved
/// there, and for the main rung before it is moved back: quick down, slow
/// up, as the steering's own ladder is.
pub const DOWN_AFTER: Duration = Duration::from_secs(1);
pub const UP_AFTER: Duration = Duration::from_secs(3);
/// A guest gets a little longer before it is moved down: it has no say in
/// the main rung, so its first second, while its rate climbs from a
/// careful start, always reads as not keeping up.
pub const GUEST_DOWN_AFTER: Duration = Duration::from_millis(1500);
/// The least time between two moves of one device. Each move costs the
/// rung it lands on a keyframe.
pub const MOVE_EVERY: Duration = Duration::from_secs(5);
/// A keyframe a device is to move at is asked for again this long after
/// the last, while the device has not moved.
pub const ASK_AGAIN: Duration = Duration::from_millis(500);
/// A viewer that has waited this long for a keyframe of the rung it rides
/// has another asked for: one comes within a few frames when all is
/// well.
pub const OWED_AFTER: Duration = Duration::from_secs(1);
/// A guest that asked for a keyframe while it rode the main rung rides
/// the low one this long: its keyframes are made there.
pub const GUEST_DOWN_FOR: Duration = Duration::from_secs(30);
/// On a low rung one of the owner's devices rides too, keyframes made for
/// guests are this far apart at least.
const GUEST_KEY_EVERY_US: u64 = 2_000_000;
/// The low rung stays open this long after its last rider left, so a link
/// that wavers does not open and close an encoder each time.
pub const LINGER: Duration = Duration::from_secs(10);
/// A low rung that would not open, or stopped, is tried again after
/// this, and after twice as long each time it fails again, up to sixteen
/// times as long: a GPU with no encode session to spare is not asked for
/// one every minute for as long as a slow device views.
const RETRY_US: u64 = 60_000_000;
/// The low rung's size, in percent of the full picture's sides, at most,
/// where the second encode is on the CPU: a quarter of the pixels, so it
/// costs the main rung little.
pub const SOFTWARE_MOST: u32 = 50;

/// What the picture knows of one viewer, for placing it.
#[derive(Debug, Clone, Copy)]
pub struct Reading {
    pub guest: bool,
    /// It decodes the format the main rung is made in, and that is the
    /// codec it asked for, when it asked for one this host makes.
    pub takes_main: bool,
    /// Its path has shown a limit: its rate is the network's, not the
    /// screen's.
    pub limited: bool,
    /// Its link works: it has a say where it rides.
    pub votes: bool,
    /// The encoder bitrate its link calls for, and the frame rate and size
    /// (in percent) its steering spends that on.
    pub kbps: u32,
    pub fps: u32,
    pub scale: u32,
    /// Its decoder did not keep up, and its steering keeps within what it
    /// showed (`crate::rate::decoder`) until it has kept up with the whole
    /// picture again.
    pub decoder: bool,
    /// The rung it is to ride now.
    pub aim: u8,
    /// A guest sent down for a keyframe it asked for.
    pub sent_down: bool,
}

/// Which rung each viewer's link and decoder call for, before any
/// waiting: `readings` in, one rung each out. With `usable` false (a
/// second encoder cannot be had) everyone rides the main rung.
pub fn lean(readings: &[Reading], usable: bool) -> Vec<u8> {
    if !usable {
        return vec![MAIN; readings.len()];
    }
    // The owner's devices lead; guests do only while none of them views.
    let owners = readings.iter().any(|r| !r.guest);
    let leads = |r: &Reading| !owners || !r.guest;
    // The best rate among those the main rung can be made for. A link
    // that is out keeps its word: its rate was held, not lost.
    let best = readings
        .iter()
        .filter(|r| leads(r) && r.takes_main)
        .map(|r| r.kbps)
        .max()
        .unwrap_or(0) as u64;
    // What the main rung's riders get now. A device comes back to it
    // only when its own steering calls for as much: its rate recovers
    // before its frame rate and size have climbed back, and it would
    // lower theirs meanwhile.
    let on_main = || {
        readings
            .iter()
            .filter(|r| leads(r) && r.takes_main && r.aim == MAIN)
    };
    let (main_fps, main_scale) = (
        on_main().map(|r| r.fps).min().unwrap_or(0),
        on_main().map(|r| r.scale).min().unwrap_or(0),
    );
    // Whether another device leads the main rung with a decoder that
    // keeps up: one whose decoder does not then rides low, rather than
    // hold it down for them.
    let others_keep_up = |me: &Reading| {
        readings
            .iter()
            .any(|r| !std::ptr::eq(r, me) && leads(r) && r.takes_main && !r.decoder)
    };
    let lead = |r: &Reading| -> u8 {
        let kbps = r.kbps as u64;
        match r.aim {
            _ if !r.takes_main => LOW,
            _ if r.decoder && others_keep_up(r) => LOW,
            LOW if kbps * 10 >= best * 7 && r.fps >= main_fps && r.scale >= main_scale => MAIN,
            LOW => LOW,
            _ if r.limited && kbps * 2 < best => LOW,
            _ => MAIN,
        }
    };
    let mut leans: Vec<u8> = readings
        .iter()
        .map(|r| if leads(r) { lead(r) } else { MAIN })
        .collect();
    if !owners {
        return leans;
    }
    // What the owner's devices on the main rung are sent, which a guest
    // there has to carry whole.
    let on_main = |votes: bool| {
        readings
            .iter()
            .zip(&leans)
            .filter(move |(r, lean)| !r.guest && **lean == MAIN && (r.votes || !votes))
            .map(|(r, _)| r.kbps)
            .min()
    };
    let main = on_main(true).or_else(|| on_main(false)).unwrap_or(0) as u64;
    for (r, lean) in readings.iter().zip(&mut leans) {
        if !r.guest {
            continue;
        }
        let kbps = r.kbps as u64;
        *lean = match r.aim {
            _ if !r.takes_main || r.sent_down || r.decoder => LOW,
            LOW if kbps * 10 >= main * 9 => MAIN,
            LOW => LOW,
            _ if kbps * 4 < main * 3 => LOW,
            _ => MAIN,
        };
    }
    leans
}

/// What the capture thread and the sessions share about the low rung.
#[derive(Default)]
pub struct Low {
    /// The lowest its riders' links call for, and the watch on the picture
    /// it owes them.
    pub wants: Wants,
    /// A device is to ride it: the capture thread opens it, and closes it
    /// a while after none is.
    pub wanted: AtomicBool,
    /// A rider needs a keyframe.
    pub want_key: AtomicBool,
    /// A rider has nothing from a frame on (`Picture::ask_recovery`).
    pub want_recover: AtomicU64,
    /// The formats every rider decodes and this host makes, best first,
    /// and a count that moves when they change.
    formats: Mutex<Vec<Format>>,
    pub formats_epoch: AtomicU32,
    /// The format it is made in while it is open (`policy::pack`), 0
    /// while it is not.
    pub made: AtomicU8,
    /// Until when it cannot be had, Unix micros; 0 while it can. And how
    /// many times running it has been refused.
    refused_until_us: AtomicU64,
    refusals: AtomicU32,
    /// One of the owner's devices is to ride it.
    pub owners: AtomicBool,
    /// When a keyframe was last made on it for a guest while one of the
    /// owner's devices rode it, Unix micros.
    guest_key_us: AtomicU64,
}

impl Low {
    /// Whether a second encode may be tried now.
    pub fn usable(&self) -> bool {
        match self.refused_until_us.load(Ordering::Relaxed) {
            0 => true,
            until => now_micros() >= until,
        }
    }

    /// The second encoder would not start, or stopped: every device rides
    /// the main rung until it is tried again. Returns after how long that
    /// is.
    pub fn refuse(&self) -> Duration {
        let again = RETRY_US << self.refusals.fetch_add(1, Ordering::Relaxed).min(4);
        self.refused_until_us
            .store(now_micros() + again, Ordering::Relaxed);
        self.wanted.store(false, Ordering::Relaxed);
        Duration::from_micros(again)
    }

    /// The second encoder opened: the next refusal is a first one.
    pub fn opened(&self) {
        self.refusals.store(0, Ordering::Relaxed);
    }

    /// The formats its riders share, best first.
    pub fn formats(&self) -> Vec<Format> {
        self.formats
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Sets the formats its riders share, when they changed.
    pub fn set_formats(&self, formats: Vec<Format>) {
        let mut now = self.formats.lock().unwrap_or_else(|e| e.into_inner());
        if *now != formats {
            *now = formats;
            self.formats_epoch.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Whether a keyframe may be made for a guest now, on a low rung one
    /// of the owner's devices rides: one every two seconds at most.
    pub fn guest_key(&self) -> bool {
        let now = now_micros();
        let last = self.guest_key_us.load(Ordering::Relaxed);
        if now.saturating_sub(last) < GUEST_KEY_EVERY_US {
            return false;
        }
        self.guest_key_us.store(now, Ordering::Relaxed);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(kbps: u32) -> Reading {
        Reading {
            guest: false,
            takes_main: true,
            limited: false,
            votes: true,
            kbps,
            fps: 60,
            scale: 100,
            decoder: false,
            aim: MAIN,
            sent_down: false,
        }
    }

    fn guest(kbps: u32) -> Reading {
        Reading {
            guest: true,
            ..device(kbps)
        }
    }

    /// The rule the low rung exists for: a guest's link, decoder and
    /// keyframes never decide what the owner's devices ride, and a guest
    /// rides beside them only while it carries what they are sent.
    #[test]
    fn a_guest_never_moves_the_owners_devices() {
        let limited = |r: Reading| Reading { limited: true, ..r };
        // A guest on a slow link goes down alone.
        assert_eq!(
            lean(&[device(18_000), limited(guest(2_500))], true),
            [MAIN, LOW]
        );
        // One that keeps up rides beside the owner, and a faster one
        // changes nothing for the owner.
        assert_eq!(lean(&[device(18_000), guest(18_000)], true), [MAIN, MAIN]);
        assert_eq!(lean(&[device(6_000), guest(18_000)], true), [MAIN, MAIN]);
        // A guest that decodes less, or asked for a keyframe, rides low;
        // the owner's device stays.
        let narrow = Reading {
            takes_main: false,
            ..guest(18_000)
        };
        let asked = Reading {
            sent_down: true,
            ..guest(18_000)
        };
        assert_eq!(lean(&[device(18_000), narrow], true), [MAIN, LOW]);
        assert_eq!(lean(&[device(18_000), asked], true), [MAIN, LOW]);
        // The owner's own slow device is measured against the owner's
        // best, never against a guest's faster link.
        assert_eq!(
            lean(&[limited(device(6_000)), guest(18_000)], true),
            [MAIN, MAIN]
        );
        // Guests alone lead as the owner's devices would.
        assert_eq!(
            lean(&[guest(18_000), limited(guest(2_500))], true),
            [MAIN, LOW]
        );
        // A guest whose decoder does not keep up rides low, whatever its
        // link; so does the owner's own such device beside another, but
        // not alone, where it is the main rung's only rider.
        let slow = |r: Reading| Reading {
            decoder: true,
            fps: 15,
            ..r
        };
        assert_eq!(
            lean(&[device(18_000), slow(guest(18_000))], true),
            [MAIN, LOW]
        );
        assert_eq!(
            lean(&[device(18_000), slow(device(18_000))], true),
            [MAIN, LOW]
        );
        // Riding low, a decoder still limited stays there even while
        // what it is sent there it keeps up with.
        let limited_low = Reading {
            decoder: true,
            aim: LOW,
            ..device(18_000)
        };
        assert_eq!(lean(&[device(18_000), limited_low], true), [MAIN, LOW]);
        assert_eq!(lean(&[slow(device(18_000))], true), [MAIN]);
    }

    /// The owner's devices: under half the best one's rate, on a link that
    /// showed its limit, rides low; back at seven tenths; and a rate that
    /// is low for another reason (a start, an idle screen) moves nobody.
    #[test]
    fn a_device_rides_low_while_its_link_holds_under_half_the_best() {
        let slow = Reading {
            limited: true,
            ..device(2_500)
        };
        assert_eq!(lean(&[device(18_000), slow], true), [MAIN, LOW]);
        assert_eq!(lean(&[device(18_000), device(2_500)], true), [MAIN, MAIN]);
        let half = Reading {
            limited: true,
            ..device(9_500)
        };
        assert_eq!(lean(&[device(18_000), half], true), [MAIN, MAIN]);
        // Riding low, it comes back at seven tenths and no sooner.
        let low = |kbps| Reading {
            aim: LOW,
            ..device(kbps)
        };
        assert_eq!(lean(&[device(18_000), low(10_000)], true), [MAIN, LOW]);
        assert_eq!(lean(&[device(18_000), low(13_000)], true), [MAIN, MAIN]);
        // And not while its own steering still spends that rate on fewer
        // frames or a smaller picture than the main rung's riders get.
        let slower = Reading {
            fps: 30,
            ..low(18_000)
        };
        let smaller = Reading {
            scale: 75,
            ..low(18_000)
        };
        assert_eq!(lean(&[device(18_000), slower], true), [MAIN, LOW]);
        assert_eq!(lean(&[device(18_000), smaller], true), [MAIN, LOW]);
        // One that does not decode the main rung's format rides low
        // whatever its link.
        let narrow = Reading {
            takes_main: false,
            ..device(18_000)
        };
        assert_eq!(lean(&[device(18_000), narrow], true), [MAIN, LOW]);
        // With no second encoder to be had, everyone shares one picture.
        assert_eq!(lean(&[device(18_000), slow, narrow], false), [MAIN; 3]);
    }
}
