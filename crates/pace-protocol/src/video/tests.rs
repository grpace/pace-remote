use super::*;

/// A host names its picture's size: past these a viewer refuses it
/// before its GPU allocates anything.
#[test]
fn a_picture_past_the_limit_is_refused() {
    assert!(picture_allowed(1920, 1080));
    assert!(picture_allowed(15_360, 4_320));
    assert!(picture_allowed(MAX_PICTURE_SIDE, 4_096));
    assert!(!picture_allowed(MAX_PICTURE_SIDE + 1, 1));
    assert!(!picture_allowed(1, MAX_PICTURE_SIDE + 1));
    assert!(!picture_allowed(MAX_PICTURE_SIDE, MAX_PICTURE_SIDE));
    assert!(!picture_allowed(0, 1080));
    assert!(!picture_allowed(u32::MAX, u32::MAX));
}

/// A datagram size that cuts the test payloads into a handful of pieces.
const DGRAM: usize = HEADER_LEN + 100;

fn meta(frame: u32, keyframe: bool) -> FrameMeta {
    FrameMeta {
        stream: 0,
        frame,
        keyframe,
        reduced: false,
        format: Format::H264_420,
        capture_us: 1_000_000 + frame as u64,
        host_us: 2500,
        recovers_from: None,
    }
}

fn payload(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

fn packets(frame: u32, keyframe: bool, len: usize, fec: u8) -> Vec<Bytes> {
    let mut out = Vec::new();
    Packetizer::new(fec).packetize(
        meta(frame, keyframe),
        &payload(len, frame as u8),
        DGRAM,
        &mut out,
    );
    out
}

fn timing() -> Timing {
    Timing {
        rtt: Duration::from_millis(40),
        frame_interval: Duration::from_millis(16),
    }
}

/// A reassembler for a decoder that takes every recovery frame, as
/// these tests' H.264 frames are.
fn reassembler() -> Reassembler {
    let mut r = Reassembler::new(timing());
    r.set_h264_recovery(true);
    r
}

fn drain(r: &mut Reassembler, now: Instant) -> Vec<Assembled> {
    std::iter::from_fn(|| r.poll(now)).collect()
}

fn feed(r: &mut Reassembler, pkts: &[Bytes], now: Instant) -> Vec<Assembled> {
    pkts.iter()
        .flat_map(|p| {
            r.push(p, now);
            drain(r, now)
        })
        .collect()
}

fn frames(out: &[Assembled]) -> Vec<u32> {
    out.iter()
        .filter_map(|a| match a {
            Assembled::Frame(f) => Some(f.meta.frame),
            _ => None,
        })
        .collect()
}

fn requests(out: &[Assembled]) -> Vec<&ResendRequest> {
    out.iter()
        .filter_map(|a| match a {
            Assembled::Resend(r) => Some(r),
            _ => None,
        })
        .collect()
}

fn whole(frame: u32, keyframe: bool, len: usize) -> Assembled {
    Assembled::Frame(Frame {
        meta: meta(frame, keyframe),
        data: payload(len, frame as u8),
    })
}

#[test]
fn reassembles_frames_of_awkward_sizes() {
    for fec in [0, DEFAULT_FEC_PERCENT] {
        for len in [0usize, 1, 99, 100, 101, 5000, 100 * 37] {
            let mut r = reassembler();
            let out = feed(&mut r, &packets(0, true, len, fec), Instant::now());
            assert_eq!(out, vec![whole(0, true, len)], "len {len}, fec {fec}");
        }
    }
}

#[test]
fn every_fragment_fits_the_datagram_and_parity_follows_the_data() {
    let pkts = packets(0, true, 1000, 20);
    let (count, parity) = (10, 2);
    assert_eq!(pkts.len(), count + parity);
    for (i, p) in pkts.iter().enumerate() {
        assert!(p.len() <= DGRAM);
        assert_eq!(u16::from_le_bytes([p[8], p[9]]) as usize, i);
        assert_eq!(u16::from_le_bytes([p[10], p[11]]) as usize, count);
        assert_eq!(u16::from_le_bytes([p[30], p[31]]) as usize, parity);
    }
}

#[test]
fn parity_is_a_share_of_the_data_and_at_least_one_fragment() {
    assert_eq!(parity_count(1, 15), 1);
    assert_eq!(parity_count(6, 15), 1);
    assert_eq!(parity_count(7, 15), 2);
    assert_eq!(parity_count(100, 15), 15);
    assert_eq!(parity_count(100, 0), 0);
    assert_eq!(parity_count(3, 100), 3);
}

#[test]
fn a_single_fragment_frame_survives_losing_either_copy() {
    let pkts = packets(0, true, 40, DEFAULT_FEC_PERCENT);
    assert_eq!(pkts.len(), 2);
    for lost in 0..2 {
        let mut r = reassembler();
        let out = feed(&mut r, &[pkts[1 - lost].clone()], Instant::now());
        assert_eq!(out, vec![whole(0, true, 40)]);
    }
}

#[test]
fn parity_rebuilds_every_loss_pattern_it_covers() {
    // Every subset of up to `parity` fragments lost, for small frames.
    for (len, fec) in [(1, 100), (150, 50), (250, 100), (420, 50), (500, 60)] {
        let pkts = packets(0, true, len, fec);
        let n = pkts.len();
        let count = len.div_ceil(100).max(1);
        let parity = n - count;
        assert!(parity >= 1);
        for lost in 0u32..(1 << n) {
            if lost.count_ones() as usize > parity {
                continue;
            }
            let kept: Vec<Bytes> = (0..n)
                .filter(|i| lost & (1 << i) == 0)
                .map(|i| pkts[i].clone())
                .collect();
            let mut r = reassembler();
            let out = feed(&mut r, &kept, Instant::now());
            assert_eq!(out, vec![whole(0, true, len)], "len {len}, lost {lost:b}");
            let rebuilt = (0..count).any(|i| lost & (1 << i) != 0);
            assert_eq!(r.stats().frames_rebuilt, rebuilt as u64);
        }
    }
}

#[test]
fn accepts_fragments_in_any_order_and_ignores_duplicates() {
    let mut pkts = packets(0, true, 950, DEFAULT_FEC_PERCENT);
    pkts.reverse();
    let doubled: Vec<Bytes> = pkts.iter().flat_map(|p| [p.clone(), p.clone()]).collect();
    let mut r = reassembler();
    let out = feed(&mut r, &doubled, Instant::now());
    assert_eq!(out, vec![whole(0, true, 950)]);
}

#[test]
fn a_frame_is_delivered_the_moment_its_data_arrives() {
    // No loss means no waiting: parity after the data is not awaited.
    let mut r = reassembler();
    let now = Instant::now();
    for n in 0..3 {
        let pkts = packets(n, n == 0, 500, 20);
        let (data, parity) = pkts.split_at(5);
        let out = feed(&mut r, data, now);
        assert_eq!(frames(&out), vec![n]);
        assert!(feed(&mut r, parity, now).is_empty());
    }
    assert_eq!(r.next_deadline(), None, "nothing left to wait for");
    assert_eq!(r.stats(), RecoveryStats::default());
}

#[test]
fn frames_reordered_across_each_other_are_delivered_in_order_without_requests() {
    let mut r = reassembler();
    let now = Instant::now();
    let a = packets(0, true, 300, 0);
    let b = packets(1, false, 300, 0);
    // Frame 1 completes before frame 0 does.
    let mut out = feed(&mut r, &a[..2], now);
    out.extend(feed(&mut r, &b, now));
    assert!(frames(&out).is_empty());
    // Frame 0's last piece arrives within the reorder window.
    let later = now + timing().reorder_window() / 2;
    out.extend(drain(&mut r, later));
    out.extend(feed(&mut r, &a[2..], later));
    assert_eq!(frames(&out), vec![0, 1]);
    assert!(requests(&out).is_empty());
}

#[test]
fn loss_beyond_parity_is_asked_for_after_the_reorder_window_and_then_delivered() {
    let t = timing();
    let mut r = reassembler();
    let now = Instant::now();
    feed(&mut r, &packets(0, true, 300, 0), now);

    // Frame 1: ten data fragments and two parity; three data lost.
    let one = packets(1, false, 1000, 20);
    let kept: Vec<Bytes> = one
        .iter()
        .enumerate()
        .filter(|(i, _)| ![2, 5, 6].contains(i))
        .map(|(_, p)| p.clone())
        .collect();
    assert!(feed(&mut r, &kept, now).is_empty());
    // Frame 2 is whole, and held behind frame 1.
    let two = packets(2, false, 300, 20);
    assert!(feed(&mut r, &two, now).is_empty());

    // Not a moment before the reorder window ends.
    let early = now + t.reorder_window() - Duration::from_micros(1);
    assert!(drain(&mut r, early).is_empty());
    let asked = now + t.reorder_window();
    let out = drain(&mut r, asked);
    // Parity covers two of three: one more fragment rebuilds the frame.
    assert_eq!(
        out,
        vec![Assembled::Resend(ResendRequest {
            stream: 0,
            frame: 1,
            indices: vec![2],
        })]
    );
    // Asked once, not again while the resend can still be on its way.
    let waiting = asked + t.resend_timeout() - Duration::from_micros(1);
    assert!(drain(&mut r, waiting).is_empty());

    let out = feed(&mut r, &[one[2].clone()], waiting);
    assert_eq!(frames(&out), vec![1, 2]);
    let s = r.stats();
    assert_eq!(
        (s.fragments_resent, s.frames_rebuilt, s.resend_requests),
        (1, 1, 1)
    );
    assert!(!r.waiting_for_keyframe());
}

#[test]
fn a_lost_tail_is_noticed_after_a_quiet_frame_interval() {
    // The last fragments of an idle desktop's only frame: nothing comes
    // after them to show they are missing.
    let t = timing();
    let mut r = reassembler();
    let now = Instant::now();
    let pkts = packets(0, true, 500, 0);
    assert!(feed(&mut r, &pkts[..3], now).is_empty());
    assert_eq!(r.next_deadline(), Some(now + t.frame_interval));
    let asked = now + t.frame_interval + t.reorder_window();
    assert!(drain(&mut r, asked - Duration::from_micros(1)).is_empty());
    let out = drain(&mut r, asked);
    assert_eq!(requests(&out)[0].indices, vec![3, 4]);
    let out = feed(&mut r, &pkts[3..], asked);
    assert_eq!(out, vec![whole(0, true, 500)]);
}

/// A keyframe of forty datagrams on a 600 kb/s path, paced out in
/// bursts of three: it takes far longer to arrive than the resend
/// rounds, and is delivered whole without being given up on.
#[test]
fn a_large_frame_on_a_slow_path_is_not_given_up_while_it_arrives() {
    let t = Timing {
        rtt: Duration::from_millis(90),
        frame_interval: Duration::from_millis(16),
    };
    let mut r = Reassembler::new(t);
    let start = Instant::now();
    let pkts = packets(0, true, 40 * 100, 0);
    assert_eq!(pkts.len(), 40);
    let mut out = Vec::new();
    let mut now = start;
    for (i, pkt) in pkts.iter().enumerate() {
        // Three datagrams back to back, then the pacer waits 48 ms.
        let at = start + Duration::from_millis(48 * (i / 3) as u64 + 2 * (i % 3) as u64);
        // Timers that fell due before this datagram.
        while let Some(due) = r.next_deadline().filter(|&d| d < at) {
            now = due.max(now);
            out.extend(drain(&mut r, now));
        }
        now = at;
        out.extend(feed(&mut r, std::slice::from_ref(pkt), now));
    }
    assert!(now - start > t.give_up_after() * 2, "slower than recovery");
    assert!(!out.contains(&Assembled::NeedKeyframe), "{out:?}");
    assert_eq!(frames(&out), vec![0]);
    assert_eq!(r.stats().frames_given_up, 0);
    // The first pause cannot be told from a lost tail, so it may be
    // asked about once; the pauses after it are expected.
    assert!(requests(&out).len() <= 1, "{out:?}");
}

#[test]
fn a_frame_lost_whole_is_asked_for_whole_and_resent_from_history() {
    let mut host = Packetizer::new(DEFAULT_FEC_PERCENT);
    let mut history = SendHistory::new(8, 1 << 20);
    let mut sent = Vec::new();
    for n in 0..3 {
        let mut pkts = history.take_buffer();
        host.packetize(meta(n, n == 0), &payload(250, n as u8), DGRAM, &mut pkts);
        sent.push(pkts.clone());
        history.record(0, n, 3, pkts);
    }
    let t = timing();
    let mut r = reassembler();
    let now = Instant::now();
    feed(&mut r, &sent[0], now);
    // Frame 1 never arrives; frame 2 does.
    assert!(feed(&mut r, &sent[2], now).is_empty());
    let out = drain(&mut r, now + t.reorder_window());
    let req = requests(&out)[0].clone();
    assert_eq!((req.frame, req.indices.len()), (1, 0));

    let wire = ResendRequest::parse(&req.encode()).unwrap();
    let resent: Vec<Bytes> = history.lookup(&wire).cloned().collect();
    assert_eq!(resent.len(), 3, "every data fragment, no parity");
    let out = feed(&mut r, &resent, now + t.reorder_window());
    assert_eq!(out, vec![whole(1, false, 250), whole(2, false, 250)]);
    assert_eq!(r.stats().fragments_resent, 3);
}

/// A recovery frame: `frame`, referring to nothing from `from` on.
fn recovery_packets(frame: u32, from: u32, len: usize) -> Vec<Bytes> {
    let mut out = Vec::new();
    Packetizer::new(0).packetize(
        FrameMeta {
            recovers_from: Some(from),
            ..meta(frame, false)
        },
        &payload(len, frame as u8),
        DGRAM,
        &mut out,
    );
    out
}

fn recover(from: u32) -> Assembled {
    Assembled::Recover(RecoveryRequest {
        stream: 0,
        from,
        resending: false,
    })
}

#[test]
fn a_resend_that_never_comes_is_asked_again_then_given_up_for_a_recovery_frame() {
    let t = timing();
    let mut r = reassembler();
    let now = Instant::now();
    feed(&mut r, &packets(0, true, 300, 0), now);
    let one = packets(1, false, 300, 0);
    feed(&mut r, &one[1..], now);
    feed(&mut r, &packets(2, false, 300, 0), now);

    let first = now + t.reorder_window();
    assert_eq!(requests(&drain(&mut r, first)).len(), 1);
    let second = first + t.resend_timeout();
    assert_eq!(requests(&drain(&mut r, second)).len(), 1);
    // No third round; the give-up comes at its bound, not before, and
    // says from which frame on the viewer has nothing.
    let bound = now + t.give_up_after();
    assert!(drain(&mut r, bound - Duration::from_micros(1)).is_empty());
    assert_eq!(drain(&mut r, bound), vec![recover(1)]);
    assert_eq!(
        r.waiting_for_recovery(),
        Some(RecoveryRequest {
            stream: 0,
            from: 1,
            resending: false
        })
    );
    assert_eq!(r.stats().frames_given_up, 1);
    assert_eq!(r.next_deadline(), Some(bound + t.recover_again()));

    // Delta frames are dropped and ask for nothing more; the request
    // goes again on its timer until it is answered.
    assert_eq!(feed(&mut r, &packets(3, false, 300, 0), bound), vec![]);
    let again = bound + t.recover_again();
    assert!(drain(&mut r, again - Duration::from_micros(1)).is_empty());
    assert_eq!(drain(&mut r, again), vec![recover(1)]);
    // A recovery frame that skips frames this viewer has is another
    // viewer's, and of no use; one that skips frame 1 on resumes, as
    // does the next frame after it.
    assert_eq!(feed(&mut r, &recovery_packets(4, 3, 300), again), vec![]);
    let out = feed(&mut r, &recovery_packets(5, 1, 300), again);
    assert_eq!(frames(&out), vec![5]);
    assert_eq!(r.waiting_for_recovery(), None);
    assert_eq!(r.stats().recovered, 1);
    let out = feed(&mut r, &packets(6, false, 300, 0), again);
    assert_eq!(frames(&out), vec![6]);
    // A late piece of what was skipped is ignored.
    assert_eq!(feed(&mut r, &one[..1], again), vec![]);
}

#[test]
fn a_keyframe_answers_a_recovery_request_and_a_long_wait_asks_for_one() {
    let t = timing();
    let mut r = reassembler();
    let now = Instant::now();
    feed(&mut r, &packets(0, true, 300, 0), now);
    feed(&mut r, &packets(1, false, 300, 0)[1..], now);
    feed(&mut r, &packets(2, false, 300, 0), now);
    let bound = now + t.give_up_after();
    drain(&mut r, now + t.reorder_window());
    drain(&mut r, now + t.reorder_window() + t.resend_timeout());
    assert_eq!(drain(&mut r, bound), vec![recover(1)]);
    // A host that never answers is asked for a keyframe as well.
    let mut at = bound;
    let mut asked_key = false;
    while at < bound + RECOVER_PATIENCE {
        at += t.recover_again();
        let out = drain(&mut r, at);
        assert!(out.contains(&recover(1)));
        asked_key |= out.contains(&Assembled::NeedKeyframe);
    }
    assert!(asked_key);
    let out = feed(&mut r, &packets(9, true, 300, 0), at);
    assert_eq!(frames(&out), vec![9]);
    assert_eq!(r.stats().recovered, 0);
    assert_eq!(r.next_deadline(), None);
}

/// Several frames lost whole (an outage): the first resend round also
/// asks for a recovery frame, once, flagged resending and ahead of the
/// resend requests, so a host that answers it sends nothing it skips;
/// a recovery frame that comes first ends the wait, and late resends
/// are ignored.
#[test]
fn an_outage_asks_for_a_recovery_frame_beside_the_resends() {
    let t = timing();
    let mut r = reassembler();
    let now = Instant::now();
    feed(&mut r, &packets(0, true, 300, 0), now);
    let one = packets(1, false, 300, 0);
    feed(&mut r, &one[..1], now);
    // Frames 2 and 3 never come; 4 is the first after the outage.
    assert_eq!(
        frames(&feed(&mut r, &packets(4, false, 300, 0), now)),
        Vec::<u32>::new()
    );
    let first = now + t.reorder_window();
    let out = drain(&mut r, first);
    assert_eq!(requests(&out).len(), 3, "frames 1, 2 and 3 asked for again");
    let early = RecoveryRequest {
        stream: 0,
        from: 1,
        resending: true,
    };
    assert_eq!(
        out.iter()
            .filter(|a| **a == Assembled::Recover(early))
            .count(),
        1
    );
    assert_eq!(out.first(), Some(&Assembled::Recover(early)), "asked first");
    // The second round asks again, but not for another recovery frame.
    let second = first + t.resend_timeout();
    let out = drain(&mut r, second);
    assert!(!out.iter().any(|a| matches!(a, Assembled::Recover(_))));
    // The answer arrives whole first.
    let out = feed(&mut r, &recovery_packets(5, 1, 300), second);
    assert_eq!(frames(&out), vec![5]);
    assert_eq!(r.stats().recovered, 1);
    assert_eq!(frames(&feed(&mut r, &one[1..], second)), Vec::<u32>::new());
    assert_eq!(
        frames(&feed(&mut r, &packets(6, false, 300, 0), second)),
        vec![6]
    );
    assert_eq!(r.next_deadline(), None);
}

/// A decoder that does not take H.264 recovery frames (the default,
/// and `Hello::h264_recovery` absent): an outage asks for no recovery
/// frame beside its resends, an H.264 recovery frame that skips what
/// it lacks ends no wait, before the give-up or after, and only a
/// keyframe starts the chain again. The same frame in HEVC is taken.
#[test]
fn an_h264_recovery_frame_starts_nothing_for_a_decoder_that_does_not_take_one() {
    let t = timing();
    let mut r = Reassembler::new(t);
    let now = Instant::now();
    feed(&mut r, &packets(0, true, 300, 0), now);
    let one = packets(1, false, 300, 0);
    feed(&mut r, &one[..1], now);
    // Frames 2 and 3 never come; 4 is the first after the outage.
    feed(&mut r, &packets(4, false, 300, 0), now);
    let first = now + t.reorder_window();
    let out = drain(&mut r, first);
    assert_eq!(requests(&out).len(), 3, "frames 1, 2 and 3 asked for again");
    assert!(
        !out.iter().any(|a| matches!(a, Assembled::Recover(_))),
        "no recovery frame asked for beside the resends"
    );
    // A whole H.264 recovery frame skipping from frame 1 is held.
    assert_eq!(
        frames(&feed(&mut r, &recovery_packets(5, 1, 300), first)),
        Vec::<u32>::new()
    );
    drain(&mut r, first + t.resend_timeout());
    // The give-up asks from frame 1 (its host answers with a
    // keyframe), and drops the recovery frame it holds.
    let bound = now + t.give_up_after();
    assert_eq!(drain(&mut r, bound), vec![recover(1)]);
    assert_eq!(
        frames(&feed(&mut r, &recovery_packets(6, 1, 300), bound)),
        Vec::<u32>::new()
    );
    assert!(r.waiting_for_recovery().is_some());
    let out = feed(&mut r, &packets(7, true, 300, 0), bound);
    assert_eq!(frames(&out), vec![7]);
    assert_eq!(r.stats().recovered, 0);

    // The same loss in HEVC: the recovery frame answers.
    let mut r = Reassembler::new(t);
    let hevc = |frame: u32, keyframe: bool, recovers_from: Option<u32>| {
        let mut out = Vec::new();
        Packetizer::new(0).packetize(
            FrameMeta {
                format: Format::new(Codec::Hevc, Chroma::Yuv420),
                recovers_from,
                ..meta(frame, keyframe)
            },
            &payload(300, frame as u8),
            DGRAM,
            &mut out,
        );
        out
    };
    feed(&mut r, &hevc(0, true, None), now);
    feed(&mut r, &hevc(1, false, None)[..1], now);
    feed(&mut r, &hevc(4, false, None), now);
    let out = drain(&mut r, first);
    assert!(
        out.first()
            .is_some_and(|a| matches!(a, Assembled::Recover(_)))
    );
    let out = feed(&mut r, &hevc(5, false, Some(1)), first);
    assert_eq!(frames(&out), vec![5]);
    assert_eq!(r.stats().recovered, 1);
}

/// One frame lost whole is only sent again.
#[test]
fn one_frame_lost_whole_is_only_sent_again() {
    let t = timing();
    let mut r = reassembler();
    let now = Instant::now();
    feed(&mut r, &packets(0, true, 300, 0), now);
    feed(&mut r, &packets(2, false, 300, 0), now);
    let out = drain(&mut r, now + t.reorder_window());
    assert_eq!(requests(&out).len(), 1);
    assert!(!out.iter().any(|a| matches!(a, Assembled::Recover(_))));
}

/// A viewer that would rather see the present (a game): where a resend
/// takes more than two frames to come, the first loss parity cannot
/// mend asks for a recovery frame beside its one round of resends, and a
/// round that brings nothing ends in a plain request, not in another
/// round.
#[test]
fn a_viewer_that_wants_the_present_asks_for_it_at_the_first_round_of_any_loss() {
    let t = timing();
    let mut r = reassembler();
    r.set_present_first(true);
    let now = Instant::now();
    feed(&mut r, &packets(0, true, 300, 0), now);
    let one = packets(1, false, 300, 0);
    feed(&mut r, &one[..1], now);
    assert_eq!(
        frames(&feed(&mut r, &packets(2, false, 300, 0), now)),
        Vec::<u32>::new()
    );
    let first = now + t.reorder_window();
    let out = drain(&mut r, first);
    let early = Assembled::Recover(RecoveryRequest {
        stream: 0,
        from: 1,
        resending: true,
    });
    assert_eq!(out.first(), Some(&early), "asked first");
    assert_eq!(requests(&out).len(), 1, "and frame 1 asked for again");
    // No second round: the frame is given up on, and the request goes
    // plain, which a host with no recovery frame answers with a keyframe.
    let over = first + t.resend_timeout();
    assert!(drain(&mut r, over - Duration::from_micros(1)).is_empty());
    assert_eq!(drain(&mut r, over), vec![recover(1)]);
    assert_eq!(r.stats().frames_given_up, 1);
    // The answer: the present, with frames 1 and 2 skipped.
    let out = feed(&mut r, &recovery_packets(3, 1, 300), over);
    assert_eq!(frames(&out), vec![3]);
    assert_eq!(r.stats().recovered, 1);
    assert_eq!(r.next_deadline(), None);
}

/// The answer that comes before the round is over ends the wait there:
/// nothing is given up on, and nothing more is asked.
#[test]
fn the_present_arriving_in_time_ends_the_wait_with_nothing_given_up() {
    let t = timing();
    let mut r = reassembler();
    r.set_present_first(true);
    let now = Instant::now();
    feed(&mut r, &packets(0, true, 300, 0), now);
    feed(&mut r, &packets(1, false, 300, 0)[..1], now);
    feed(&mut r, &packets(2, false, 300, 0), now);
    let first = now + t.reorder_window();
    assert_eq!(drain(&mut r, first).len(), 2);
    let out = feed(&mut r, &recovery_packets(3, 1, 300), first + t.rtt);
    assert_eq!(frames(&out), vec![3]);
    assert_eq!(r.stats().frames_given_up, 0);
    assert_eq!(r.next_deadline(), None);
}

/// On a short path a resend is back within a frame or two and skips
/// nothing, so the present is not asked for; nor by a decoder that takes
/// no recovery frame of the stream's codec, which a keyframe would have
/// to answer. Both keep their two rounds.
#[test]
fn the_present_is_not_asked_for_where_a_resend_is_quick_or_no_recovery_frame_is_taken() {
    let short = Timing {
        rtt: Duration::from_millis(20),
        frame_interval: Duration::from_millis(16),
    };
    let mut near = Reassembler::new(short);
    near.set_h264_recovery(true);
    let mut plain = Reassembler::new(timing());
    for (r, t) in [(&mut near, short), (&mut plain, timing())] {
        r.set_present_first(true);
        let now = Instant::now();
        feed(r, &packets(0, true, 300, 0), now);
        feed(r, &packets(1, false, 300, 0)[..1], now);
        feed(r, &packets(2, false, 300, 0), now);
        let first = now + t.reorder_window();
        let out = drain(r, first);
        assert_eq!(requests(&out).len(), 1);
        assert!(!out.iter().any(|a| matches!(a, Assembled::Recover(_))));
        // The second round, not a give-up.
        let out = drain(r, first + t.resend_timeout());
        assert_eq!(requests(&out).len(), 1);
        assert_eq!(r.stats().frames_given_up, 0);
    }
}

/// A recovery frame that arrives whole while a frame before it is
/// still missing pieces ends the wait at once, as a keyframe would,
/// when it skips every frame from the missing one on.
#[test]
fn a_whole_recovery_frame_ends_a_wait_it_covers() {
    let mut r = reassembler();
    let now = Instant::now();
    feed(&mut r, &packets(0, true, 300, 0), now);
    let one = packets(1, false, 300, 0);
    assert_eq!(frames(&feed(&mut r, &one[1..], now)), Vec::<u32>::new());
    assert_eq!(
        frames(&feed(&mut r, &packets(2, false, 300, 0), now)),
        Vec::<u32>::new()
    );
    // Skipping from frame 2 leaves frame 1 needed: still held.
    assert_eq!(
        frames(&feed(&mut r, &recovery_packets(3, 2, 300), now)),
        Vec::<u32>::new()
    );
    let out = feed(&mut r, &recovery_packets(4, 1, 300), now);
    assert_eq!(frames(&out), vec![4]);
    assert_eq!(r.stats().recovered, 1);
    assert_eq!(frames(&feed(&mut r, &one[..1], now)), Vec::<u32>::new());
    assert_eq!(
        frames(&feed(&mut r, &packets(5, false, 300, 0), now)),
        vec![5]
    );
    assert_eq!(r.next_deadline(), None);
}

/// Without loss a recovery frame is an ordinary frame: delivered in
/// its turn (the viewer has everything it refers to).
#[test]
fn a_recovery_frame_without_loss_is_delivered_in_order() {
    let mut r = reassembler();
    let now = Instant::now();
    feed(&mut r, &packets(0, true, 300, 0), now);
    feed(&mut r, &packets(1, false, 300, 0), now);
    let out = feed(&mut r, &recovery_packets(2, 1, 300), now);
    assert_eq!(frames(&out), vec![2]);
    assert_eq!(r.stats().recovered, 0);
}

#[test]
fn recovery_requests_and_frames_round_trip_and_reject_garbage() {
    let req = RecoveryRequest {
        stream: 1,
        from: 0xdead_beef,
        resending: false,
    };
    let wire = req.encode();
    assert_eq!(wire.len(), RecoveryRequest::LEN);
    assert_eq!(RecoveryRequest::parse(&wire), Some(req));
    let early = RecoveryRequest {
        resending: true,
        ..req
    };
    assert_eq!(early.encode()[1], 1);
    assert_eq!(RecoveryRequest::parse(&early.encode()), Some(early));
    assert_eq!(RecoveryRequest::parse(&wire[..7]), None);
    let mut longer = wire.to_vec();
    longer.push(0);
    assert_eq!(RecoveryRequest::parse(&longer), None);
    let mut resend = wire.to_vec();
    resend[0] = KIND_RESEND;
    assert_eq!(RecoveryRequest::parse(&resend), None);

    // The flag and the field travel in every fragment.
    for p in recovery_packets(9, 4, 300) {
        assert_eq!(
            (p[1] & FLAG_RECOVERY, &p[32..36]),
            (FLAG_RECOVERY, &[4, 0, 0, 0][..])
        );
        assert_eq!(parse(&p).unwrap().0.meta.recovers_from, Some(4));
    }
    for p in packets(9, false, 300, 0) {
        assert_eq!((p[1] & FLAG_RECOVERY, &p[32..36]), (0, &[0, 0, 0, 0][..]));
    }
    // A keyframe never carries it, even when asked to.
    let mut out = Vec::new();
    Packetizer::new(0).packetize(
        FrameMeta {
            recovers_from: Some(3),
            ..meta(9, true)
        },
        &payload(10, 0),
        DGRAM,
        &mut out,
    );
    assert_eq!(parse(&out[0]).unwrap().0.meta.recovers_from, None);
    // Both flags at once, or a frame skipping frames after itself, is
    // malformed.
    let mut both = recovery_packets(9, 4, 10)[0].to_vec();
    both[1] |= FLAG_KEYFRAME;
    assert!(parse(&both).is_none());
    let mut ahead = recovery_packets(9, 4, 10)[0].to_vec();
    ahead[32..36].copy_from_slice(&10u32.to_le_bytes());
    assert!(parse(&ahead).is_none());
    // Skipping from itself, across the wrap, is fine.
    let wrapped = recovery_packets(2, u32::MAX - 1, 10);
    assert_eq!(
        parse(&wrapped[0]).unwrap().0.meta.recovers_from,
        Some(u32::MAX - 1)
    );
}

#[test]
fn a_late_timer_still_makes_every_request_round() {
    // A busy machine can run the timer long after it was due. That
    // must not skip straight to a keyframe.
    let t = timing();
    let mut r = reassembler();
    let now = Instant::now();
    feed(&mut r, &packets(0, true, 300, 0), now);
    feed(&mut r, &packets(1, false, 300, 0)[1..], now);
    feed(&mut r, &packets(2, false, 300, 0), now);
    let late = now + Duration::from_secs(1);
    assert_eq!(requests(&drain(&mut r, late)).len(), 1);
    let later = late + Duration::from_secs(1);
    assert_eq!(requests(&drain(&mut r, later)).len(), 1);
    let give_up = later + t.resend_timeout();
    assert!(drain(&mut r, give_up - Duration::from_micros(1)).is_empty());
    assert_eq!(drain(&mut r, give_up), vec![recover(1)]);
}

#[test]
fn the_hold_is_bounded_by_round_trip_and_frame_interval() {
    let t = Timing {
        rtt: Duration::from_millis(80),
        frame_interval: Duration::from_millis(8),
    };
    assert_eq!(t.reorder_window(), Duration::from_millis(10));
    assert_eq!(t.resend_timeout(), Duration::from_millis(90));
    assert_eq!(t.give_up_after(), Duration::from_millis(190));
    // On a LAN the timer granularity is the floor.
    let lan = Timing {
        rtt: Duration::from_micros(300),
        frame_interval: Duration::from_millis(16),
    };
    assert_eq!(lan.reorder_window(), TIMER_GRANULARITY);
}

#[test]
fn a_partly_lost_keyframe_is_recovered_without_asking_for_another() {
    let t = timing();
    let mut r = reassembler();
    let now = Instant::now();
    let key = packets(0, true, 1000, 0);
    let mut out = feed(&mut r, &key[1..], now);
    out.extend(feed(&mut r, &packets(1, false, 300, 0), now));
    out.extend(drain(&mut r, now + t.reorder_window()));
    assert_eq!(requests(&out)[0].indices, vec![0]);
    out.extend(feed(&mut r, &key[..1], now + t.reorder_window()));
    assert_eq!(frames(&out), vec![0, 1]);
    assert!(!out.contains(&Assembled::NeedKeyframe));
}

#[test]
fn a_whole_keyframe_after_a_stalled_frame_ends_the_wait() {
    let mut r = reassembler();
    let now = Instant::now();
    feed(&mut r, &packets(0, true, 300, 0), now);
    feed(&mut r, &packets(1, false, 300, 0)[1..], now);
    feed(&mut r, &packets(2, false, 300, 0), now);
    let out = feed(&mut r, &packets(3, true, 300, 0), now);
    assert_eq!(frames(&out), vec![3]);
    assert!(drain(&mut r, now + Duration::from_secs(1)).is_empty());
    assert_eq!(r.stats().frames_given_up, 0);
}

#[test]
fn delivers_nothing_before_the_first_keyframe() {
    let mut r = reassembler();
    let out = feed(&mut r, &packets(5, false, 50, 0), Instant::now());
    assert_eq!(out, vec![Assembled::NeedKeyframe]);
    let out = feed(&mut r, &packets(6, true, 50, 0), Instant::now());
    assert_eq!(frames(&out), vec![6]);
}

#[test]
fn frame_numbers_wrap() {
    let t = timing();
    let mut r = reassembler();
    let now = Instant::now();
    feed(&mut r, &packets(u32::MAX - 1, true, 300, 0), now);
    let lossy = packets(u32::MAX, false, 300, 0);
    feed(&mut r, &lossy[1..], now);
    feed(&mut r, &packets(0, false, 300, 0), now);
    let mut out = feed(&mut r, &packets(1, false, 300, 0), now);
    out.extend(drain(&mut r, now + t.reorder_window()));
    assert_eq!(requests(&out)[0].frame, u32::MAX);
    out.extend(feed(&mut r, &lossy[..1], now + t.reorder_window()));
    assert_eq!(frames(&out), vec![u32::MAX, 0, 1]);
}

#[test]
fn ignores_garbage_and_late_copies() {
    let mut r = reassembler();
    let now = Instant::now();
    let pkts = packets(0, true, 300, 50);
    let header = |p: &Bytes, at: usize, v: u16| {
        let mut bad = p.to_vec();
        bad[at..at + 2].copy_from_slice(&v.to_le_bytes());
        bad
    };
    let garbage = [
        vec![],
        vec![9; 64],                           // unknown kind
        pkts[0][..HEADER_LEN - 1].to_vec(),    // short
        header(&pkts[1], 8, 999),              // index past data and parity
        header(&pkts[1], 10, 0),               // no fragments
        header(&pkts[4], 28, 99),              // odd chunk with parity
        header(&pkts[0], 30, 40_000),          // more parity than data
        pkts[4][..pkts[4].len() - 1].to_vec(), // short parity
        ResendRequest {
            stream: 0,
            frame: 0,
            indices: vec![1],
        }
        .encode()
        .to_vec(),
    ];
    for g in &garbage {
        r.push(g, now);
        assert!(drain(&mut r, now).is_empty());
    }
    let out = feed(&mut r, &pkts, now);
    assert_eq!(out, vec![whole(0, true, 300)]);
    assert!(feed(&mut r, &pkts, now).is_empty(), "late copies");
}

/// A frame of the host's other stream: its own numbers, its own
/// capture time.
fn on_stream(stream: u16, frame: u32, keyframe: bool, capture_us: u64) -> Vec<Bytes> {
    let mut out = Vec::new();
    Packetizer::new(50).packetize(
        FrameMeta {
            stream,
            capture_us,
            ..meta(frame, keyframe)
        },
        &payload(300, frame as u8),
        DGRAM,
        &mut out,
    );
    out
}

fn streams(out: &[Assembled]) -> Vec<(u16, u32)> {
    out.iter()
        .filter_map(|a| match a {
            Assembled::Frame(f) => Some((f.meta.stream, f.meta.frame)),
            _ => None,
        })
        .collect()
}

/// The host moves a viewer to its other stream at a keyframe, whose
/// frame numbers have nothing to do with the first stream's: the
/// chain starts again there with nothing given up or asked for, and
/// what comes late of the stream it left is not taken for a move back.
#[test]
fn a_viewer_follows_the_host_to_its_other_stream_at_a_keyframe() {
    let mut r = reassembler();
    let now = Instant::now();
    let main = |frame: u32, keyframe| on_stream(0, frame, keyframe, 5_000 + frame as u64);
    let mut out = feed(&mut r, &main(900, true), now);
    out.extend(feed(&mut r, &main(901, false), now));
    // Frame 902 of the main stream is still arriving when the host
    // moves the viewer: its number on the low stream is far behind.
    let partly = main(902, false);
    out.extend(feed(&mut r, &partly[..2], now));
    let low_key = on_stream(STREAM_LOW, 7, true, 6_000);
    out.extend(feed(&mut r, &low_key[..1], now));
    assert_eq!(r.stream(), STREAM_LOW);
    // The rest of 902, and a resend of the main stream's keyframe, come
    // late: neither is the low stream's, and neither moves it back.
    out.extend(feed(&mut r, &partly[2..], now));
    out.extend(feed(&mut r, &main(900, true), now));
    out.extend(feed(&mut r, &low_key[1..], now));
    out.extend(feed(&mut r, &on_stream(STREAM_LOW, 8, false, 6_001), now));
    assert_eq!(
        streams(&out),
        [(0, 900), (0, 901), (STREAM_LOW, 7), (STREAM_LOW, 8)]
    );
    assert!(requests(&out).is_empty() && !out.contains(&Assembled::NeedKeyframe));
    assert_eq!(r.stats().frames_given_up, 0);

    // And back, to a number far ahead: again at the keyframe.
    out = feed(&mut r, &on_stream(0, 950, true, 7_000), now);
    out.extend(feed(&mut r, &on_stream(STREAM_LOW, 9, false, 6_002), now));
    out.extend(feed(&mut r, &on_stream(0, 951, false, 7_001), now));
    assert_eq!(streams(&out), [(0, 950), (0, 951)]);
    assert_eq!(r.stats().frames_given_up, 0);
}

/// A move whose keyframe was lost whole shows as the other stream's
/// later frames: the viewer follows, and asks for a keyframe there. A
/// probe (a datagram with no capture time, on whichever stream) moves
/// nothing.
#[test]
fn a_move_whose_keyframe_was_lost_asks_for_another() {
    let mut r = reassembler();
    let now = Instant::now();
    let mut out = feed(&mut r, &on_stream(0, 40, true, 5_000), now);
    let probe = on_stream(STREAM_LOW, 3, false, 0);
    out.extend(feed(&mut r, &probe, now));
    assert_eq!(r.stream(), STREAM_MAIN);
    assert_eq!(streams(&out), [(0, 40)]);
    // The low stream's keyframe (frame 7) never arrived.
    out = feed(&mut r, &on_stream(STREAM_LOW, 8, false, 6_001), now);
    assert_eq!(out, [Assembled::NeedKeyframe]);
    assert!(r.waiting_for_keyframe());
    out = feed(&mut r, &on_stream(STREAM_LOW, 12, true, 6_005), now);
    assert_eq!(streams(&out), [(STREAM_LOW, 12)]);
}

/// The host's start probe, before any frame, is no part of the stream:
/// it asks for nothing and delivers nothing.
#[test]
fn a_probe_before_the_first_frame_is_no_frame() {
    let mut r = reassembler();
    let now = Instant::now();
    let probe = on_stream(STREAM_MAIN, 0u32.wrapping_sub(1 << 30), false, 0);
    assert_eq!(feed(&mut r, &probe, now), []);
    assert!(r.waiting_for_keyframe());
    let out = feed(&mut r, &on_stream(STREAM_MAIN, 0, true, 5_000), now);
    assert_eq!(streams(&out), [(0, 0)]);
}

#[test]
fn resend_requests_round_trip_and_reject_garbage() {
    let req = ResendRequest {
        stream: 2,
        frame: 0xdead_beef,
        indices: vec![0, 7, 65535],
    };
    assert_eq!(ResendRequest::parse(&req.encode()), Some(req.clone()));
    let wire = req.encode();
    assert_eq!(ResendRequest::parse(&wire[..wire.len() - 1]), None);
    assert_eq!(ResendRequest::parse(&packets(0, true, 10, 0)[0]), None);
    let mut too_many = wire.to_vec();
    too_many[8..10].copy_from_slice(&1000u16.to_le_bytes());
    assert_eq!(ResendRequest::parse(&too_many), None);
}

#[test]
fn history_forgets_the_oldest_frames_past_its_bounds() {
    let mut history = SendHistory::new(3, 2000);
    for n in 0..5 {
        history.record(0, n, 3, packets(n, false, 300, 0));
    }
    let ask = |frame| ResendRequest {
        stream: 0,
        frame,
        indices: vec![1, 2, 9],
    };
    assert_eq!(history.lookup(&ask(1)).count(), 0);
    assert_eq!(history.lookup(&ask(4)).count(), 2, "unknown index skipped");
    // A frame bigger than the byte bound is still kept while newest.
    history.record(0, 5, 30, packets(5, false, 3000, 0));
    assert_eq!(history.lookup(&ask(4)).count(), 0);
    assert_eq!(history.lookup(&ask(5)).count(), 3);
    assert!(history.take_buffer().capacity() > 0, "lists are reused");
}

/// A frame of the low stream lost whole is asked for on that stream:
/// the host answers a request only for the stream the viewer rides.
#[test]
fn a_frame_lost_whole_on_the_low_stream_is_asked_for_on_it() {
    let t = timing();
    let mut r = reassembler();
    let now = Instant::now();
    let low = |frame: u32, keyframe| on_stream(STREAM_LOW, frame, keyframe, 6_000 + frame as u64);
    assert_eq!(
        streams(&feed(&mut r, &low(7, true), now)),
        [(STREAM_LOW, 7)]
    );
    // Frame 8 never comes; 9 does.
    assert!(feed(&mut r, &low(9, false), now).is_empty());
    let out = drain(&mut r, now + t.reorder_window());
    assert_eq!(
        requests(&out),
        [&ResendRequest {
            stream: STREAM_LOW,
            frame: 8,
            indices: vec![],
        }]
    );
}

/// A resend round that brings back part of what it asked for is a
/// round spent: the next asks for the rest a resend timeout after it,
/// not a round trip after the part arrived, and when that is lost too
/// the frame is given up at the usual bound.
#[test]
fn a_resend_round_that_brings_part_is_followed_on_time() {
    let t = timing();
    for second_lost in [false, true] {
        let mut r = reassembler();
        let now = Instant::now();
        feed(&mut r, &packets(0, true, 300, 0), now);
        // Frame 1: ten data fragments and two parity; four data lost.
        let one = packets(1, false, 1000, 20);
        assert_eq!(one.len(), 12);
        let kept: Vec<Bytes> = one
            .iter()
            .enumerate()
            .filter(|(i, _)| ![2, 3, 5, 6].contains(i))
            .map(|(_, p)| p.clone())
            .collect();
        feed(&mut r, &kept, now);
        feed(&mut r, &packets(2, false, 300, 0), now);
        let asked = now + t.reorder_window();
        assert_eq!(requests(&drain(&mut r, asked))[0].indices, vec![2, 3]);
        // One of the two comes back; the other is lost again.
        let back = asked + Duration::from_millis(30);
        assert!(feed(&mut r, &[one[2].clone()], back).is_empty());
        let again = asked + t.resend_timeout();
        assert!(drain(&mut r, again - Duration::from_micros(1)).is_empty());
        let out = drain(&mut r, again);
        assert_eq!(requests(&out).len(), 1, "{out:?}");
        assert_eq!(requests(&out)[0].indices, vec![3]);
        if second_lost {
            let bound = now + t.give_up_after();
            assert_eq!(bound, again + t.resend_timeout());
            assert!(drain(&mut r, bound - Duration::from_micros(1)).is_empty());
            assert_eq!(drain(&mut r, bound), vec![recover(1)]);
        } else {
            let out = feed(&mut r, &[one[3].clone()], again + Duration::from_millis(30));
            assert_eq!(frames(&out), vec![1, 2]);
        }
    }
}

/// The early recovery request goes once a loss, on whichever stream
/// the viewer follows: one made on the stream it left does not stand
/// for the first loss on the new one, whose frames are numbered apart.
#[test]
fn a_loss_on_a_new_stream_asks_early_whatever_the_old_one_asked() {
    let t = timing();
    let mut r = reassembler();
    let mut now = Instant::now();
    for (stream, base) in [(STREAM_MAIN, 5_000), (STREAM_LOW, 6_000)] {
        let on = |frame: u32, keyframe| on_stream(stream, frame, keyframe, base + frame as u64);
        feed(&mut r, &on(0, true), now);
        feed(&mut r, &on(1, false)[..1], now);
        // Frames 2 and 3 never come.
        feed(&mut r, &on(4, false), now);
        now += t.reorder_window();
        let out = drain(&mut r, now);
        let early = Assembled::Recover(RecoveryRequest {
            stream,
            from: 1,
            resending: true,
        });
        assert_eq!(out.first(), Some(&early), "{out:?}");
    }
}

/// A frame the decoder had no room for: what was handed over after it
/// is taken back, and the viewer asks for a frame that skips it, as
/// for a frame given up on.
#[test]
fn a_frame_the_decoder_had_no_room_for_is_asked_to_be_skipped() {
    let t = timing();
    let mut r = reassembler();
    let now = Instant::now();
    feed(&mut r, &packets(0, true, 300, 0), now);
    // Frames 1 and 2 are handed over together, 1 completed last.
    let one = packets(1, false, 300, 0);
    feed(&mut r, &one[1..], now);
    feed(&mut r, &packets(2, false, 300, 0), now);
    r.push(&one[0], now);
    let Some(Assembled::Frame(f)) = r.poll(now) else {
        panic!("frame 1 is handed over")
    };
    assert_eq!(f.meta.frame, 1);
    r.not_taken(&f.meta, now);
    assert_eq!(drain(&mut r, now), vec![recover(1)]);
    assert_eq!(r.waiting_for_recovery().map(|q| q.from), Some(1));
    assert_eq!(r.stats().frames_given_up, 1);
    // Later frames wait with it; the request goes again on its timer
    // until a frame that skips frame 1 on comes.
    assert_eq!(feed(&mut r, &packets(3, false, 300, 0), now), vec![]);
    assert_eq!(drain(&mut r, now + t.recover_again()), vec![recover(1)]);
    let out = feed(
        &mut r,
        &recovery_packets(4, 1, 300),
        now + t.recover_again(),
    );
    assert_eq!(frames(&out), vec![4]);
    assert_eq!(r.waiting_for_recovery(), None);
}

/// A frame not taken behind which a frame that skips it was already
/// handed over: that one starts the chain again, and nothing is asked.
#[test]
fn a_frame_not_taken_needs_nothing_when_a_skip_past_it_follows() {
    let mut r = reassembler();
    let now = Instant::now();
    feed(&mut r, &packets(0, true, 300, 0), now);
    let one = packets(1, false, 300, 0);
    feed(&mut r, &one[1..], now);
    feed(&mut r, &packets(2, false, 300, 0), now);
    // Frame 3 refers to nothing from frame 2 on.
    feed(&mut r, &recovery_packets(3, 2, 300), now);
    r.push(&one[0], now);
    assert!(matches!(r.poll(now), Some(Assembled::Frame(f)) if f.meta.frame == 1));
    let Some(Assembled::Frame(two)) = r.poll(now) else {
        panic!("frame 2 is handed over")
    };
    r.not_taken(&two.meta, now);
    assert_eq!(frames(&drain(&mut r, now)), vec![3]);
    assert_eq!(r.waiting_for_recovery(), None);
    assert_eq!(
        frames(&feed(&mut r, &packets(4, false, 300, 0), now)),
        vec![4]
    );
}

#[test]
fn a_runaway_backlog_is_given_up_on() {
    let mut r = reassembler();
    let now = Instant::now();
    feed(&mut r, &packets(0, true, 300, 0), now);
    let mut out = Vec::new();
    for n in 1..=(MAX_PARTIAL as u32 + 2) {
        out.extend(feed(&mut r, &packets(n, false, 300, 0)[1..], now));
    }
    assert!(out.contains(&recover(1)));
    assert!(r.partial.len() <= MAX_PARTIAL);
}
