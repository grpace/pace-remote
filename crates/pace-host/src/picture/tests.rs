use super::*;
use pace_protocol::control::Format;

fn cut(frame: u32, keyframe: bool, parity: usize) -> Arc<Cut> {
    let count = 10;
    Arc::new(Cut {
        meta: FrameMeta {
            stream: 0,
            frame,
            keyframe,
            reduced: false,
            format: Format::H264_420,
            capture_us: 1_000 + frame as u64,
            host_us: 0,
            recovers_from: None,
        },
        count,
        packets: (0..count + parity)
            .map(|i| Bytes::from(vec![i as u8; 4]))
            .collect(),
        len: 40,
        capture_ms: 0.0,
        encode_ms: 0.0,
        ready_us: 0,
    })
}

/// Loss recovery is each viewer's own: its share of a frame's parity
/// is the last of the parity fragments, as many as its link calls
/// for, with every data fragment before them.
#[test]
fn a_viewer_is_sent_its_own_share_of_the_parity() {
    // Cut for the viewer that needs the most: 40 percent, four.
    let frame = cut(1, false, 4);
    let sent = |percent| -> Vec<u8> { frame.share(percent).map(|p| p[0]).collect() };
    assert_eq!(sent(40), (0..14).collect::<Vec<u8>>());
    // 15 percent of ten is two: the last two, after all the data.
    assert_eq!(sent(15), [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 12, 13]);
    // No parity at all for a viewer whose share is none.
    assert_eq!(sent(0), (0..10).collect::<Vec<u8>>());
    // Never more than the frame was cut with.
    assert_eq!(sent(100).len(), 14);
}

/// The store answers every viewer's requests from the same datagrams,
/// and forgets the oldest frames past its bound.
#[test]
fn the_store_serves_resends_until_a_frame_is_too_old() {
    let mut store = Store::new();
    for frame in 0..(HISTORY_FRAMES as u32 + 5) {
        store.record(cut(frame, frame == 0, 2));
    }
    let mut out = Vec::new();
    let ask = |frame, indices: &[u16]| ResendRequest {
        stream: 0,
        frame,
        indices: indices.to_vec(),
    };
    store.lookup(&ask(4, &[]), &mut out);
    assert!(out.is_empty(), "frame 4 is past the bound");
    store.lookup(&ask(5, &[]), &mut out);
    assert_eq!(out.len(), 10, "no indices asks for every data fragment");
    store.lookup(&ask(60, &[3, 11, 99]), &mut out);
    assert_eq!(out.iter().map(|p| p[0]).collect::<Vec<_>>(), [3, 11]);
}

/// Two answers queued one after the other, to a viewer's request and
/// to the host's own after a quiet spell: the viewer waits on the
/// newest, and once that leaves, sent or not, no answer is waiting,
/// in whatever order they leave and whether or not the older is sent.
#[test]
fn the_recovery_answer_waited_on_is_the_newest() {
    let two = || {
        let r = Recovering::default();
        r.asked(100, false);
        r.queued(100, 105);
        assert!(r.answering());
        r.asked(98, true);
        r.queued(98, 107);
        r
    };
    for order in [[105, 107], [107, 105]] {
        let r = two();
        for at in order {
            r.left(at, None);
        }
        assert!(!r.answering(), "{order:?}");
    }
    // The older dropped unsent, as stale: only the newer leaves.
    let r = two();
    assert!(r.answering());
    r.left(107, None);
    assert!(!r.answering());
    // So a new loss is taken, not let go as answered.
    assert!(!r.covers(110, false));
}

fn recovery_frame(frame: u32, from: u32) -> FrameMeta {
    FrameMeta {
        recovers_from: Some(from),
        ..cut(frame, false, 0).meta
    }
}

/// A request taken long ago and never answered holds no later one to
/// its frame: past its time a new request stands on its own, and so
/// does what the encoder is then expected to skip, so its answer is
/// neither stale nor left uncounted. One still in its time is kept.
#[test]
fn a_stale_recovery_request_does_not_hold_a_new_one() {
    let r = Recovering::default();
    r.asked(100, true);
    r.supersede(100);
    let past = now_micros() - RECOVER_ASK_US - 1;
    r.asked_us.store(past, Ordering::Relaxed);
    r.superseding_us.store(past, Ordering::Relaxed);
    r.asked(300, false);
    r.supersede(300);
    assert_eq!(r.asked.load(Ordering::Relaxed) as u32, 300);
    assert_eq!(r.superseded_from(), Some(300));
    assert!(!r.stale(&recovery_frame(305, 300)));
    assert!(r.stale(&cut(305, false, 0).meta));
    r.queued(300, 305);
    assert!(r.answering());
    assert_eq!(r.superseded_from(), None);

    // In its time, the earlier frame stays.
    let r = Recovering::default();
    r.asked(100, false);
    r.asked(120, false);
    assert_eq!(r.asked.load(Ordering::Relaxed) as u32, 100);

    // A request flagged resending that the encoder could not answer
    // waits on nothing: the next stands on its own.
    let r = Recovering::default();
    r.asked(100, true);
    r.unanswered();
    r.asked(120, false);
    assert_eq!(r.asked.load(Ordering::Relaxed) as u32, 120);
    // One that a keyframe answers where a recovery frame cannot stays.
    r.unanswered();
    assert_eq!(r.asked.load(Ordering::Relaxed) as u32, 120);
}

/// Runs `leave` on this thread while another looks at `on_the_way`
/// as fast as it can, from just before until just after: it must
/// never read false. Many times over, since the moment in question
/// is a few instructions long.
fn never_gone(
    trials: u32,
    setup: impl Fn() -> (Box<dyn Fn() + Send>, Box<dyn Fn() -> bool + Send>),
) {
    use std::sync::{Arc, Barrier, atomic::AtomicBool};
    for _ in 0..trials {
        let (leave, on_the_way) = setup();
        let started = Arc::new(Barrier::new(2));
        let done = Arc::new(AtomicBool::new(false));
        let watcher = {
            let (started, done) = (started.clone(), done.clone());
            std::thread::spawn(move || {
                started.wait();
                let mut gone = 0u32;
                while !done.load(Ordering::Acquire) {
                    gone += !on_the_way() as u32;
                }
                gone += !on_the_way() as u32;
                gone
            })
        };
        started.wait();
        std::hint::spin_loop();
        leave();
        done.store(true, Ordering::Release);
        assert_eq!(watcher.join().unwrap(), 0, "read as gone while leaving");
    }
}

/// A keyframe queued and then sent is on its way throughout, to
/// another thread too: a viewer's request for one in that moment is
/// not taken as a new loss, which would cost a second keyframe.
#[test]
fn a_keyframe_leaving_is_on_its_way_throughout() {
    never_gone(300, || {
        let keys = std::sync::Arc::new(KeyInFlight::default());
        keys.queued();
        let (a, b) = (keys.clone(), keys);
        (
            Box::new(move || a.left(Some(Duration::from_secs(10)))),
            Box::new(move || b.on_the_way()),
        )
    });
}

/// Likewise for a recovery frame that answers a viewer's request.
#[test]
fn a_recovery_answer_leaving_is_answering_throughout() {
    never_gone(300, || {
        let r = std::sync::Arc::new(Recovering::default());
        r.asked(100, false);
        r.queued(100, 105);
        let (a, b) = (r.clone(), r);
        (
            Box::new(move || a.left(105, Some(Duration::from_secs(10)))),
            Box::new(move || b.answering() && b.covers(110, false)),
        )
    });
}

/// Which device sees which screen: a second screen's picture is its own
/// device's alone, as a second screen, and a device opening the computer
/// as a second screen never joins the computer's own picture.
#[test]
fn a_second_screen_is_only_its_own_devices() {
    let (fold, duo) = (
        Fingerprint::from_bytes([1; 32]),
        Fingerprint::from_bytes([2; 32]),
    );
    // The duo's second screen.
    assert!(admits(Some(duo), duo, true));
    assert!(!admits(Some(duo), fold, true));
    assert!(!admits(Some(duo), fold, false));
    assert!(!admits(Some(duo), duo, false));
    // The computer's own picture.
    assert!(admits(None, fold, false));
    assert!(!admits(None, fold, true));
}
