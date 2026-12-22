//! The controller against simulated paths: a bottleneck with a rate, a
//! delay of its own, a queue that drops from the tail when full, and
//! random loss. The sender sends what the controller asks for, as an
//! encoder at its target does, and reports come back as the viewer's
//! would, every tick.
use super::*;

const TICK: Duration = Duration::from_millis(100);

struct Path {
    /// Capacity, kilobits per second, as a function of time.
    capacity: fn(f64) -> f64,
    base_ms: f64,
    /// Longest queue before the tail is dropped.
    queue_limit_ms: f64,
    loss: f64,
    queue_kbit: f64,
    dice: u64,
    /// Packets dropped because the queue was full.
    tail_drops: u64,
    /// Whether the viewer reports trains: frames leave the host at
    /// several times the target, so they arrive at the path's rate when
    /// that is lower. With `train_noise`, each reading is scattered by
    /// up to that factor either way, as jitter scatters them.
    trains: bool,
    train_noise: f64,
}

struct Run {
    /// (seconds, target kbps, queue ms)
    trace: Vec<(f64, u32, f64)>,
    /// First time a tail drop happened, and first decrease.
    first_tail_drop: Option<f64>,
    first_decrease: Option<f64>,
}

impl Path {
    fn new(capacity: fn(f64) -> f64, base_ms: f64, queue_limit_ms: f64, loss: f64) -> Self {
        Self {
            capacity,
            base_ms,
            queue_limit_ms,
            loss,
            queue_kbit: 0.0,
            dice: 0x9e37_79b9_7f4a_7c15,
            tail_drops: 0,
            trains: false,
            train_noise: 1.0,
        }
    }

    fn with_trains(mut self, noise: f64) -> Self {
        self.trains = true;
        self.train_noise = noise;
        self
    }

    fn chance(&mut self) -> f64 {
        self.dice ^= self.dice << 13;
        self.dice ^= self.dice >> 7;
        self.dice ^= self.dice << 17;
        (self.dice % 1_000_000) as f64 / 1_000_000.0
    }

    /// Sends `kbps` for one tick at time `t`. Returns the tick for the
    /// controller.
    fn step(&mut self, t: f64, kbps: f64) -> Tick {
        let dt = TICK.as_secs_f64();
        let cap = (self.capacity)(t);
        let sent = kbps * dt;
        let packets = (sent / 9.6).max(1.0) as u64; // 1200-byte packets
        let mut lost = 0u64;
        let up = cap > 0.0;
        // The queue fills with what is sent and drains at the capacity.
        let mut queue = self.queue_kbit + sent;
        let drained = (cap * dt).min(queue);
        queue -= drained;
        let limit = cap.max(1.0) * self.queue_limit_ms / 1000.0;
        if up && queue > limit {
            let dropped = queue - limit;
            lost += (dropped / 9.6) as u64;
            self.tail_drops += (dropped / 9.6) as u64;
            queue = limit;
        }
        if !up {
            // An outage: nothing gets through and nothing is queued.
            queue = 0.0;
            lost = packets;
        }
        self.queue_kbit = queue;
        for _ in 0..packets {
            if self.chance() < self.loss {
                lost += 1;
            }
        }
        let delivered = drained * (1.0 - self.loss);
        let queue_ms = if up { queue / cap * 1000.0 } else { 0.0 };
        // The viewer's clock runs 3 s off the host's: only the trend
        // may matter.
        let delay_us = ((self.base_ms + queue_ms) * 1000.0) as i64 - 3_000_000;
        let jitter = (self.chance() * 2000.0) as i64;
        let scatter = self.train_noise.powf(self.chance() * 2.0 - 1.0);
        let train =
            (self.trains && up && kbps > 0.0).then(|| (cap.min(4.0 * kbps) * scatter) as u32);
        Tick {
            t: Duration::from_secs_f64(t),
            report: up.then_some(Feedback {
                received_kbps: (delivered / dt) as u32,
                peak_kbps: (delivered / dt) as u32,
                delay_us: Some(delay_us + jitter),
                stalled: false,
                train_kbps: train,
                burst_kbps: None,
                unrated: false,
            }),
            rtt: Duration::from_secs_f64((2.0 * self.base_ms + queue_ms) / 1000.0),
            min_rtt: Duration::from_secs_f64(2.0 * self.base_ms / 1000.0),
            sent_kbps: kbps as u32,
            sent_packets: packets,
            lost_packets: lost.min(packets),
            backlog: Duration::ZERO,
            silent: Duration::ZERO,
            outage_ended: false,
            quiet: false,
            acked: up,
        }
    }

    fn run(&mut self, c: &mut Controller, seconds: f64) -> Run {
        let mut run = Run {
            trace: Vec::new(),
            first_tail_drop: None,
            first_decrease: None,
        };
        let mut t = 0.0;
        let mut last_target = c.target_kbps();
        while t < seconds {
            let tick = self.step(t, c.target_kbps() as f64);
            if self.tail_drops > 0 && run.first_tail_drop.is_none() {
                run.first_tail_drop = Some(t);
            }
            let d = c.update(&tick);
            if d.target_kbps < last_target && run.first_decrease.is_none() {
                run.first_decrease = Some(t);
            }
            last_target = d.target_kbps;
            run.trace.push((
                t,
                d.target_kbps,
                self.queue_kbit / (self.capacity)(t).max(1.0) * 1000.0,
            ));
            t += TICK.as_secs_f64();
        }
        run
    }
}

impl Run {
    fn between(&self, from: f64, to: f64) -> impl Iterator<Item = &(f64, u32, f64)> {
        self.trace
            .iter()
            .filter(move |(t, ..)| *t >= from && *t < to)
    }
}

fn controller() -> Controller {
    Controller::new(20_000, 300, START_KBPS, true)
}

#[test]
fn a_clear_path_climbs_to_the_cap() {
    let mut path = Path::new(|_| 100_000.0, 20.0, 200.0, 0.0);
    let mut c = controller();
    let run = path.run(&mut c, 10.0);
    let reached = run.trace.iter().find(|(_, k, _)| *k >= 20_000).map(|r| r.0);
    assert!(
        reached.is_some_and(|t| t < 1.0),
        "reached the cap at {reached:?}"
    );
    assert!(run.between(1.0, 10.0).all(|(_, k, _)| *k == 20_000));
    assert_eq!(run.first_decrease, None);
}

#[test]
fn a_clear_path_with_random_loss_still_climbs() {
    // Wireless loss with no queue is parity's job, not the rate's.
    let mut path = Path::new(|_| 100_000.0, 150.0, 200.0, 0.02);
    let mut c = controller();
    let run = path.run(&mut c, 10.0);
    assert!(run.between(5.0, 10.0).all(|(_, k, _)| *k == 20_000));
}

#[test]
fn rising_delay_backs_off_before_any_loss() {
    // 3 Mb/s with a deep buffer: the queue grows long before it drops.
    let mut path = Path::new(|_| 3_000.0, 20.0, 1_000.0, 0.0);
    let mut c = controller();
    let run = path.run(&mut c, 20.0);
    let decreased = run.first_decrease.expect("it backed off");
    assert!(
        run.first_tail_drop.is_none_or(|t| t > decreased),
        "backed off at {decreased} s, first drop at {:?}",
        run.first_tail_drop
    );
    assert_eq!(path.tail_drops, 0, "no packet was dropped at all");
    // And the queue never got long.
    let worst = run.trace.iter().map(|r| r.2).fold(0.0, f64::max);
    assert!(worst < 200.0, "worst queue {worst} ms");
}

#[test]
fn a_two_megabit_path_settles_near_two_megabits() {
    let mut path = Path::new(|_| 2_000.0, 20.0, 300.0, 0.0);
    let mut c = controller();
    let run = path.run(&mut c, 60.0);
    let settled: Vec<u32> = run.between(10.0, 60.0).map(|r| r.1).collect();
    let mean = settled.iter().map(|&k| k as f64).sum::<f64>() / settled.len() as f64;
    let (lo, hi) = (
        *settled.iter().min().unwrap(),
        *settled.iter().max().unwrap(),
    );
    assert!((1_500.0..=2_100.0).contains(&mean), "mean {mean}");
    assert!(lo >= 1_300 && hi <= 2_400, "range {lo} to {hi}");
    // The delay stays bounded rather than growing.
    let worst = run.between(10.0, 60.0).map(|r| r.2).fold(0.0, f64::max);
    assert!(worst < 120.0, "worst queue {worst} ms");
    let d = c.decision();
    assert!(d.limited, "the stream says it is reduced");
}

#[test]
fn a_ten_second_outage_does_not_leave_the_rate_stuck_low() {
    // 8 Mb/s, then nothing for ten seconds, then 8 Mb/s again.
    let mut path = Path::new(
        |t| {
            if (20.0..30.0).contains(&t) {
                0.0
            } else {
                8_000.0
            }
        },
        30.0,
        300.0,
        0.0,
    );
    let mut c = controller();
    let run = path.run(&mut c, 45.0);
    let before: f64 = run.between(15.0, 20.0).map(|r| r.1 as f64).sum::<f64>() / 50.0;
    // During the outage the rate is held.
    assert!(
        run.between(21.5, 30.0).all(|r| r.1 as f64 >= 0.8 * before),
        "the rate fell during the outage"
    );
    // Within a few seconds of the link returning, it is back near where
    // it was.
    let after: f64 = run.between(34.0, 45.0).map(|r| r.1 as f64).sum::<f64>() / 110.0;
    assert!(after >= 0.8 * before, "before {before}, after {after}");
}

#[test]
fn a_step_down_and_back_up_is_followed_both_ways() {
    let mut path = Path::new(
        |t| {
            if (15.0..30.0).contains(&t) {
                1_000.0
            } else {
                20_000.0
            }
        },
        20.0,
        300.0,
        0.0,
    );
    let mut c = controller();
    let run = path.run(&mut c, 70.0);
    let down = run
        .between(15.0, 30.0)
        .find(|r| r.1 <= 1_100)
        .map(|r| r.0 - 15.0)
        .expect("followed the drop");
    assert!(down < 2.0, "took {down} s to come down");
    // A twentyfold drop fills any queue at once; it must then drain.
    let queue: Vec<f64> = run.between(18.0, 30.0).map(|r| r.2).collect();
    let mean = queue.iter().sum::<f64>() / queue.len() as f64;
    assert!(mean < 60.0, "mean queue {mean} ms after the drop");
    let up = run
        .between(30.0, 70.0)
        .find(|r| r.1 >= 18_000)
        .map(|r| r.0 - 30.0)
        .expect("climbed back");
    assert!(up < 20.0, "took {up} s to climb back");
}

#[test]
fn trains_hold_a_busy_stream_just_under_the_paths_rate() {
    // Without trains the target climbs past 5 Mb/s, queues, is cut and
    // climbs again, for as long as the stream is busy.
    let mut path = Path::new(|_| 5_000.0, 20.0, 300.0, 0.0);
    let cycling = path.run(&mut controller(), 40.0);
    let worst = cycling.between(5.0, 40.0).map(|r| r.2).fold(0.0, f64::max);
    assert!(worst > 15.0, "the cycle's queue was only {worst} ms");
    // With them it finds the rate in the first frames and stays there.
    let mut path = Path::new(|_| 5_000.0, 20.0, 300.0, 0.0).with_trains(1.02);
    let mut c = controller();
    let run = path.run(&mut c, 40.0);
    assert_eq!(path.tail_drops, 0);
    let worst = run.between(1.0, 40.0).map(|r| r.2).fold(0.0, f64::max);
    assert!(worst < 5.0, "queued {worst} ms");
    // Under the path all along: 0.85 of the trains' reading at first, and
    // up to 0.93 of it (4,743 kb/s here) while the queue stays empty.
    for (t, kbps, _) in run.between(1.0, 40.0) {
        assert!((4_000..4_800).contains(kbps), "{kbps} kbps at {t} s");
    }
}

#[test]
fn trains_show_a_path_that_got_faster_within_a_second() {
    let mut path = Path::new(
        |t| if t < 20.0 { 5_000.0 } else { 18_000.0 },
        20.0,
        300.0,
        0.0,
    )
    .with_trains(1.02);
    let mut c = controller();
    let run = path.run(&mut c, 40.0);
    let used = run
        .between(20.0, 40.0)
        .find(|r| r.1 >= 15_000)
        .map(|r| r.0 - 20.0)
        .expect("used the faster path");
    assert!(used < 1.0, "took {used} s");
    // And it stopped at the new rate without queueing past it.
    let worst = run.between(20.0, 40.0).map(|r| r.2).fold(0.0, f64::max);
    assert!(worst < 15.0, "queued {worst} ms on the way up");
    assert!(run.between(22.0, 40.0).all(|r| r.1 < 18_000));
}

#[test]
fn a_wrong_release_is_not_repeated() {
    // The path holds at 5 Mb/s, but now and then the viewer reads its
    // datagrams in batches for half a second and the trains read ten
    // times too fast.
    let mut path = Path::new(|_| 5_000.0, 20.0, 300.0, 0.0).with_trains(1.02);
    let mut c = controller();
    let (mut t, mut releases) = (0.0, 0);
    while t < 60.0 {
        let mut tick = path.step(t, c.target_kbps() as f64);
        let batching = t > 10.0 && (t % 8.0) < 0.5;
        if batching && let Some(r) = &mut tick.report {
            r.train_kbps = Some(50_000);
        }
        let was = c.train_limit;
        c.update(&tick);
        releases += (was && !c.train_limit && c.limit_at.is_none()) as u32;
        t += TICK.as_secs_f64();
    }
    assert_eq!(releases, 1, "released {releases} times");
}

#[test]
fn trains_that_disagree_decide_nothing() {
    // Jitter scatters the readings twofold either way: no rate to hold
    // to, and the controller does what it does without them.
    let run = |trains: bool| {
        let mut path = Path::new(|_| 100_000.0, 20.0, 300.0, 0.0);
        if trains {
            path = path.with_trains(2.0);
        }
        let mut c = Controller::new(40_000, 300, START_KBPS, true);
        path.run(&mut c, 20.0)
    };
    let (with, without) = (run(true), run(false));
    let at = |r: &Run, t: f64| r.between(t, t + 0.1).next().unwrap().1;
    assert_eq!(at(&without, 5.0), 40_000);
    assert_eq!(at(&with, 5.0), 40_000);
    assert!(with.between(5.0, 20.0).all(|r| r.1 == 40_000));
}

#[test]
fn an_app_limited_sender_does_not_climb_past_the_known_limit() {
    // A session that found its limit at 2 Mb/s.
    let mut c = Controller::new(20_000, 300, 2_000, true);
    c.state = PathState::Clear;
    c.limit_at = Some(2_000.0);
    c.limited = true;
    let mut t = Duration::ZERO;
    for _ in 0..200 {
        c.update(&Tick {
            t,
            report: Some(Feedback {
                received_kbps: 300,
                peak_kbps: 300,
                delay_us: Some(10_000),
                stalled: false,
                train_kbps: None,
                burst_kbps: None,
                unrated: false,
            }),
            rtt: Duration::from_millis(40),
            min_rtt: Duration::from_millis(40),
            sent_kbps: 300,
            sent_packets: 30,
            ..Tick::default()
        });
        t += TICK;
    }
    assert!(c.target_kbps() <= 2_000, "{}", c.target_kbps());
}

/// One tick of a viewer that reports `kbps` received, with a frame's
/// delay of `delay_ms` (the path's own is 10 ms) when one arrived.
fn reported(t: Duration, kbps: u32, delay_ms: Option<f64>, stalled: bool) -> Tick {
    Tick {
        t,
        report: Some(Feedback {
            received_kbps: kbps,
            peak_kbps: kbps,
            delay_us: delay_ms.map(|d| (d * 1000.0) as i64),
            stalled,
            train_kbps: None,
            burst_kbps: None,
            unrated: false,
        }),
        rtt: Duration::from_millis(20),
        min_rtt: Duration::from_millis(20),
        sent_kbps: kbps,
        sent_packets: (kbps as u64 / 96).max(1),
        ..Tick::default()
    }
}

/// A session whose screen was busy at 15 Mb/s for three seconds, which
/// proved the path and took the target to the cap, and has since been
/// idle for seven, sending 300 kb/s: a desktop left alone.
fn quiet_session() -> (Controller, Duration) {
    let mut c = controller();
    let mut t = Duration::ZERO;
    for i in 0..100 {
        let kbps = if i < 30 { 15_000 } else { 300 };
        c.update(&reported(t, kbps, Some(10.0), false));
        t += TICK;
    }
    assert_eq!(c.target_kbps(), 20_000);
    (c, t)
}

#[test]
fn a_single_late_sample_is_not_a_queue() {
    // Wi-Fi holds one frame 50 ms; the samples either side are clear.
    let (mut c, mut t) = quiet_session();
    for i in 0..30 {
        let delay = if i == 5 { 60.0 } else { 10.0 };
        let d = c.update(&reported(t, 300, Some(delay), false));
        assert_eq!(d.target_kbps, 20_000, "at {t:?}");
        t += TICK;
    }
    // Nor for a screen that uses its target.
    let mut c = controller();
    let mut t = Duration::ZERO;
    for i in 0..60 {
        let kbps = c.target_kbps();
        let delay = if i == 40 { 60.0 } else { 10.0 };
        c.update(&reported(t, kbps, Some(delay), false));
        t += TICK;
    }
    assert_eq!(c.target_kbps(), 20_000);
    assert_eq!(c.last_decrease, None);
}

#[test]
fn a_queue_that_persists_is_cut_first_to_what_the_path_proved() {
    // The idle screen's samples all show 50 ms of queue from now on:
    // not the radio, a path that cannot carry it.
    let (mut c, mut t) = quiet_session();
    let mut targets = Vec::new();
    for _ in 0..30 {
        let d = c.update(&reported(t, 300, Some(60.0), false));
        targets.push(d.target_kbps);
        t += TICK;
    }
    // The first cut follows the 15 Mb/s the path proved (0.85 of it,
    // less what the host sends over its target), not the 300 kb/s an
    // idle screen sent.
    let first = targets.iter().copied().find(|&k| k < 20_000).unwrap();
    assert!((10_500..=13_000).contains(&first), "first cut to {first}");
    // The queue outlasted it: then the stream's own rate is the
    // evidence.
    assert!(c.target_kbps() <= 400, "{}", c.target_kbps());
}

#[test]
fn a_cut_with_nothing_behind_it_is_undone() {
    // Three samples in a row late (a long radio stall), then clear: a
    // cut, then the target back where it was within a second.
    let (mut c, mut t) = quiet_session();
    let mut lowest = u32::MAX;
    let mut back = None;
    for i in 0..40 {
        let delay = if (3..6).contains(&i) { 60.0 } else { 10.0 };
        let d = c.update(&reported(t, 300, Some(delay), false));
        lowest = lowest.min(d.target_kbps);
        if lowest < 20_000 && back.is_none() && d.target_kbps == 20_000 {
            back = Some(i);
        }
        t += TICK;
    }
    assert!(lowest < 20_000, "it cut");
    assert!(back.is_some_and(|i| i <= 10), "back at sample {back:?}");
    // As if it had never happened: no limit, and still probing up.
    assert_eq!(c.limit_at, None);
    assert!(!c.decision().limited);
}

#[test]
fn reports_from_a_stalled_viewer_are_not_a_queue() {
    // A loaded viewer reads its datagrams 150 ms late, three reports
    // running, and says so in the reports' intervals.
    let (mut c, mut t) = quiet_session();
    for i in 0..20 {
        let (delay, stalled) = if (3..6).contains(&i) {
            (160.0, true)
        } else {
            (10.0, false)
        };
        c.update(&reported(t, 300, Some(delay), stalled));
        t += TICK;
    }
    assert_eq!(c.target_kbps(), 20_000);
    assert_eq!(c.last_decrease, None);
}

#[test]
fn the_ladder_steps_frame_rate_down_and_back_up_with_hysteresis() {
    let mut ladder = Ladder::new(Shape {
        pixels: 1920 * 1080,
        max_fps: 60,
        parity: 15,
        audio_kbps: 0,
        can_scale: false,
        gives_up: GivesUp::FrameRate,
    });
    let at = |kbps: u32| Decision {
        target_kbps: kbps,
        state: PathState::Clear,
        ..Decision::default()
    };
    let mut t = Duration::ZERO;
    let mut step = |ladder: &mut Ladder, kbps: u32, seconds: u64| {
        let mut last = None;
        for _ in 0..seconds * 10 {
            last = Some(ladder.update(t, &at(kbps)));
            t += TICK;
        }
        last.unwrap()
    };
    assert_eq!(step(&mut ladder, 20_000, 2).fps, 60);
    let s = step(&mut ladder, 2_000, 2);
    assert_eq!(s.fps, 30, "{s:?}");
    assert!(s.encoder_kbps < 2_000 && s.encoder_kbps > 1_500, "{s:?}");
    assert_eq!(step(&mut ladder, 500, 3).fps, 15);
    // Above the line down from 30 but below the line back up: no
    // flapping.
    assert_eq!(step(&mut ladder, 1_500, 10).fps, 15);
    assert_eq!(step(&mut ladder, 2_000, 5).fps, 30);
    assert_eq!(step(&mut ladder, 3_000, 10).fps, 30);
    assert_eq!(step(&mut ladder, 20_000, 5).fps, 60);
}

#[test]
fn parity_rises_with_loss_and_falls_when_the_path_is_full() {
    let mut ladder = Ladder::new(Shape {
        pixels: 1920 * 1080,
        max_fps: 60,
        parity: 15,
        audio_kbps: 128,
        can_scale: false,
        gives_up: GivesUp::FrameRate,
    });
    let lossy = Decision {
        target_kbps: 8_000,
        state: PathState::Clear,
        loss: 0.05,
        ..Decision::default()
    };
    let s = ladder.update(Duration::from_secs(10), &lossy);
    assert_eq!(s.parity, 21);
    let full = Decision {
        state: PathState::Backing,
        ..lossy
    };
    // Not again within two seconds.
    assert_eq!(ladder.update(Duration::from_secs(11), &full).parity, 21);
    assert_eq!(ladder.update(Duration::from_secs(13), &full).parity, 7);
}

#[test]
fn a_viewer_that_stops_reporting_on_a_live_link_is_steered_by_the_round_trip() {
    let (mut c, mut t) = quiet_session();
    // The reports stop; the viewer goes on acknowledging 15 Mb/s of video.
    let unreported = |t: Duration, rtt_ms: u64| Tick {
        t,
        rtt: Duration::from_millis(rtt_ms),
        min_rtt: Duration::from_millis(20),
        sent_kbps: 15_000,
        sent_packets: 156,
        acked: true,
        ..Tick::default()
    };
    let mut d = c.decision();
    for _ in 0..30 {
        d = c.update(&unreported(t, 20));
        t += TICK;
    }
    assert_ne!(d.state, PathState::Outage, "a link that carries is not out");
    let before = d.target_kbps;
    // A queue builds on the path: the round trip shows it.
    for _ in 0..10 {
        d = c.update(&unreported(t, 140));
        t += TICK;
    }
    assert!(d.target_kbps < before, "{} from {before}", d.target_kbps);
    // The first report after that is read as one after an outage.
    d = c.update(&reported(t, 10_000, Some(10.0), false));
    assert_ne!(d.state, PathState::Outage);
}

#[test]
fn a_viewer_that_never_reports_is_steered_by_the_round_trip_from_the_start() {
    // A 6 Mb/s path, and a viewer that sends no report at all.
    let mut path = Path::new(|_| 6_000.0, 20.0, 400.0, 0.0);
    let mut c = controller();
    let (mut t, mut peak) = (0.0, 0);
    while t < 10.0 {
        let mut tick = path.step(t, c.target_kbps() as f64);
        tick.report = None;
        let d = c.update(&tick);
        assert_ne!(d.state, PathState::Outage);
        peak = peak.max(d.target_kbps);
        t += TICK.as_secs_f64();
    }
    assert!(peak < 12_000, "climbed blind to {peak}");
    assert!(c.target_kbps() < 7_000, "{}", c.target_kbps());
}

#[test]
fn reports_that_cover_no_interval_are_not_a_rate() {
    let mut c = controller();
    let mut t = Duration::ZERO;
    for _ in 0..50 {
        c.update(&reported(t, 8_000, Some(10.0), false));
        t += TICK;
    }
    let before = c.received;
    // The empty reports of a silence: the viewer is heard, nothing more.
    for _ in 0..5 {
        let mut tick = reported(t, 0, None, false);
        tick.report.as_mut().unwrap().unrated = true;
        tick.sent_kbps = 8_000;
        c.update(&tick);
        t += TICK;
    }
    assert_eq!(c.received, before);
}

/// One tick of a stream that sent `sent` kb/s over a path that lost
/// `loss` of it, with `queue_ms` in front of the viewer (the path's own
/// delay is 10 ms).
fn lossy(t: Duration, sent: u32, loss: f64, queue_ms: f64) -> Tick {
    let packets = (sent as u64 / 96).max(1);
    let received = (sent as f64 * (1.0 - loss)) as u32;
    Tick {
        t,
        report: Some(Feedback {
            received_kbps: received,
            peak_kbps: received,
            delay_us: Some(((10.0 + queue_ms) * 1000.0) as i64),
            stalled: false,
            train_kbps: None,
            burst_kbps: None,
            unrated: false,
        }),
        rtt: Duration::from_millis(20),
        min_rtt: Duration::from_millis(20),
        sent_kbps: sent,
        sent_packets: packets,
        lost_packets: (packets as f64 * loss).round() as u64,
        ..Tick::default()
    }
}

/// A session whose screen was busy at its target for three seconds on a
/// clean path, which proved it and took the target to the cap.
fn busy_session() -> (Controller, Duration) {
    let mut c = controller();
    let mut t = Duration::ZERO;
    for _ in 0..30 {
        c.update(&lossy(t, c.target_kbps(), 0.0, 2.0));
        t += TICK;
    }
    assert_eq!(c.target_kbps(), 20_000);
    (c, t)
}

/// What a run of ticks did to the target: each fall, each rise, and
/// each time the stream went from reduced to not or back.
#[derive(Default)]
struct Moves {
    falls: u32,
    rises: u32,
    flips: u32,
    lowest: u32,
    last: Option<Decision>,
}

impl Moves {
    fn note(&mut self, d: Decision) {
        if let Some(last) = self.last {
            self.falls += (d.target_kbps < last.target_kbps) as u32;
            self.rises += (d.target_kbps > last.target_kbps) as u32;
            self.flips += (d.limited != last.limited) as u32;
        } else {
            self.lowest = u32::MAX;
        }
        self.lowest = self.lowest.min(d.target_kbps);
        self.last = Some(d);
    }
}

#[test]
fn loss_on_a_stream_that_sends_little_moves_nothing() {
    // A game over a link that loses 21 to 33% of what it is sent with 2
    // to 3 ms of queue, from an encoder that does not make what it is
    // asked: the session this was written for. Sending a steady 5 Mb/s
    // whatever the target, a cut for the loss was undone 200 ms later, as
    // a queue's cut with nothing behind it is, and made again, 198 times
    // in a minute; sending a quarter of its target, each cut went to 0.85
    // of what had arrived, and four of them reached the floor. No cut
    // would have changed what such a stream sent.
    let streams: [fn(u32) -> u32; 2] = [|_| 5_000, |target| target / 4];
    for sends in streams {
        let (mut c, mut t) = busy_session();
        // Three quiet seconds first, so the stream reads as sending little.
        for _ in 0..30 {
            c.update(&lossy(t, sends(c.target_kbps()), 0.0, 2.0));
            t += TICK;
        }
        let mut moves = Moves::default();
        for i in 0..600 {
            let loss = [0.21, 0.33, 0.25, 0.18, 0.28][i % 5];
            let queue = [2.0, 3.0][i % 2];
            moves.note(c.update(&lossy(t, sends(c.target_kbps()), loss, queue)));
            t += TICK;
        }
        assert_eq!((moves.falls, moves.rises, moves.flips), (0, 0, 0));
        let d = moves.last.unwrap();
        assert_eq!(d.target_kbps, 20_000);
        // Parity is what answers it, as on any path that is not full.
        let mut ladder = Ladder::new(Shape {
            pixels: 1920 * 1080,
            max_fps: 60,
            parity: 15,
            audio_kbps: 0,
            can_scale: true,
            gives_up: GivesUp::Size,
        });
        assert_eq!(ladder.update(t, &d).parity, 50);
    }
}

#[test]
fn loss_the_rate_does_not_answer_costs_a_second() {
    // A stream that uses its target, on a radio that loses a quarter of
    // whatever it is sent: one cut, read a second later, and since less
    // was sent and as much was lost, the target is back where it was and
    // stays there. Cut again each time it settled, it went to the floor.
    let (mut c, mut t) = busy_session();
    let mut moves = Moves::default();
    let mut back = None;
    for i in 0..600 {
        let loss = [0.21, 0.33, 0.25, 0.18, 0.28][i % 5];
        let d = c.update(&lossy(t, c.target_kbps(), loss, 2.0));
        if moves.falls > 0 && back.is_none() && d.target_kbps == 20_000 {
            back = Some(i);
        }
        moves.note(d);
        t += TICK;
    }
    assert_eq!(moves.falls, 1, "cut {} times", moves.falls);
    assert!(moves.lowest >= 9_990, "down to {}", moves.lowest);
    assert!(back.is_some_and(|i| i <= 25), "back at tick {back:?}");
    assert_eq!(c.target_kbps(), 20_000);
    assert!(!c.decision().limited && c.limit_at.is_none());
}

#[test]
fn no_cut_takes_more_than_half_from_a_screen_that_sent_little() {
    // The same stream, and a queue that lasts: a radio that holds
    // everything for a second. A second cut to 0.85 of what the viewer
    // had just received, which is what it was sent, would take 20 Mb/s to
    // 425 kb/s in one step, then the smallest picture for a minute.
    let (mut c, mut t) = busy_session();
    let mut moves = Moves::default();
    let mut least = 1.0f64;
    for _ in 0..10 {
        let before = c.target_kbps();
        // 500 kb/s is all a still moment of the game sends.
        moves.note(c.update(&lossy(t, 500, 0.0, 60.0)));
        least = least.min(c.target_kbps() as f64 / before as f64);
        t += TICK;
    }
    assert!(moves.falls >= 2, "cut {} times", moves.falls);
    assert!(least >= 0.49, "one cut left {least:.2} of the target");
    assert!(moves.lowest >= 2_500, "down to {}", moves.lowest);
    // The queue goes. The screen still sends little, and the target is
    // back where the path had carried it within two seconds: no limit was
    // learned from a screen that sent little.
    let mut back = None;
    for i in 0..50 {
        let d = c.update(&lossy(t, 500, 0.0, 2.0));
        if back.is_none() && d.target_kbps == 20_000 && !d.limited {
            back = Some(i);
        }
        t += TICK;
    }
    assert!(back.is_some_and(|i| i <= 20), "back at tick {back:?}");
    assert_eq!(c.limit_at, None);
}

#[test]
fn loss_that_answers_to_the_rate_is_the_paths_limit() {
    // A link that drops whatever is over 5 Mb/s without queueing it: the
    // loss is the only sign, it ends when the stream sends less, and what
    // got through is the limit.
    let mut path = Path::new(|_| 5_000.0, 20.0, 0.0, 0.0);
    let mut c = controller();
    let run = path.run(&mut c, 40.0);
    let settled: Vec<u32> = run.between(3.0, 40.0).map(|r| r.1).collect();
    let mean = settled.iter().map(|&k| k as f64).sum::<f64>() / settled.len() as f64;
    let (lo, hi) = (
        *settled.iter().min().unwrap(),
        *settled.iter().max().unwrap(),
    );
    assert!((4_000.0..=5_800.0).contains(&mean), "mean {mean}");
    assert!(lo >= 3_400 && hi <= 7_500, "range {lo} to {hi}");
    assert!(c.decision().limited, "the stream says it is reduced");
    assert!(c.limit_at.is_some_and(|l| (4_000.0..6_000.0).contains(&l)));
}

#[test]
fn a_cut_for_loss_is_read_once_the_stream_uses_its_target() {
    // Loss on a screen that sends little says nothing of the rate.
    let (mut c, mut t) = busy_session();
    for _ in 0..30 {
        c.update(&lossy(t, 400, 0.3, 2.0));
        t += TICK;
    }
    assert_eq!(c.target_kbps(), 20_000);
    // The screen turns busy, and the link drops what is over 5 Mb/s: now
    // a cut lowers what is sent, the loss answers, and the target follows
    // the link down.
    for _ in 0..30 {
        let sent = c.target_kbps();
        let loss = (1.0 - 5_000.0 / sent as f64).max(0.0);
        c.update(&lossy(t, sent, loss, 2.0));
        t += TICK;
    }
    assert!(c.target_kbps() <= 5_000, "{}", c.target_kbps());
    assert!(c.target_kbps() >= 3_000, "{}", c.target_kbps());
}

#[test]
fn reduced_and_full_quality_do_not_alternate_within_two_seconds() {
    // A cut that is undone 200 ms later, once a second: said once, and
    // unsaid only after two seconds without one.
    let mut said = Reduced::default();
    let mut t = Duration::ZERO;
    let mut changes = 0;
    let mut last = false;
    for i in 0..100 {
        let now = said.update(t, i % 10 < 2);
        changes += (now != last) as u32;
        last = now;
        t += TICK;
    }
    assert!(last, "still said to be reduced");
    assert_eq!(changes, 1);
    // One more, then nothing: said for two seconds after it, and no longer.
    assert!(said.update(t, true));
    for _ in 0..20 {
        t += TICK;
        assert!(said.update(t, false), "at {t:?}");
    }
    t += TICK;
    assert!(!said.update(t, false));
}

#[test]
fn a_path_that_loses_what_is_sent_fast_is_tried_loosely_ever_less_often() {
    // The loss is the pace's doing: none while paced gently, back as soon
    // as the pace is loose again.
    let mut gentle = Gentle::default();
    let mut t = Duration::ZERO;
    let mut paced_gently = false;
    // When each loose spell began.
    let mut loose_at = vec![t];
    while t < Duration::from_secs(600) {
        let loss = if paced_gently { 0.0 } else { 0.08 };
        let now = gentle.update(t, loss);
        if paced_gently && !now {
            loose_at.push(t);
        }
        paced_gently = now;
        t += TICK;
    }
    // Gently for 30 s, 60, 120 and 240, each ended by one loose tick.
    let spells: Vec<u64> = loose_at
        .windows(2)
        .map(|w| (w[1] - w[0]).as_secs())
        .collect();
    assert_eq!(spells, [30, 60, 120, 240]);
}

#[test]
fn a_loss_long_after_the_last_is_held_as_the_first_was() {
    let mut gentle = Gentle::default();
    assert!(!gentle.update(Duration::ZERO, 0.005), "under one percent");
    assert!(gentle.update(Duration::from_secs(1), 0.03));
    // A radio's own loss goes on while paced gently: gentle for as long,
    // and for the hold after it.
    assert!(gentle.update(Duration::from_secs(20), 0.03));
    assert!(gentle.update(Duration::from_secs(50), 0.0));
    assert!(!gentle.update(Duration::from_secs(51), 0.0));
    // A minute later, another: held 30 s again, not 60.
    assert!(gentle.update(Duration::from_secs(111), 0.02));
    assert!(gentle.update(Duration::from_secs(141), 0.0));
    assert!(!gentle.update(Duration::from_secs(142), 0.0));
}

/// What is sent less than the ceiling in ten minutes on a path that loses
/// `full` of what it is sent at the ceiling and `less` of what it is sent
/// under it, in seconds.
fn seconds_of_less(full: f32, less: f32) -> f64 {
    let mut sends = SendsLess::default();
    let (mut t, mut now, mut ticks) = (Duration::ZERO, false, 0);
    while t < Duration::from_secs(600) {
        now = sends.update(t, true, if now { less } else { full });
        ticks += now as u32;
        t += TICK;
    }
    ticks as f64 * TICK.as_secs_f64()
}

#[test]
fn less_is_sent_only_where_the_loss_answers_to_it() {
    assert!(seconds_of_less(0.14, 0.03) > 590.0, "a short queue");
    assert!(seconds_of_less(0.015, 0.014) < 40.0, "a radio's own loss");
}

/// A radio, frame by frame: a path of `capacity` that now and then
/// delivers nothing for a while and then all it held at once, behind which
/// is no queue of the stream's making.
struct Radio {
    capacity: fn(f64) -> f64,
    fps: f64,
    /// When the stalls are: start and length, seconds.
    stalls: Vec<(f64, f64)>,
    /// The share of the target the screen uses, as a function of time.
    uses: fn(f64) -> f64,
    /// How long a radio spreads a frame's datagrams beyond their time on
    /// the link, seconds: the slots it waits for between them.
    spread: f64,
    /// The viewer reads bursts (a release after 0.1.6).
    answers: bool,
    /// When the link is free again after the last frame.
    free_at: f64,
    /// Frames on their way: sent, arrival of the first and last datagram,
    /// kilobits.
    flying: VecDeque<(f64, f64, f64, f64)>,
    frames: u64,
}

impl Radio {
    fn new(capacity: fn(f64) -> f64, uses: fn(f64) -> f64, stalls: Vec<(f64, f64)>) -> Self {
        Self {
            capacity,
            fps: 120.0,
            stalls,
            uses,
            spread: 0.0,
            answers: true,
            free_at: 0.0,
            flying: VecDeque::new(),
            frames: 0,
        }
    }

    /// Stalls of 60 to 240 ms, about every other second.
    fn stalls(seconds: f64) -> Vec<(f64, f64)> {
        let mut dice = 0x9e37_79b9_7f4a_7c15u64;
        let mut roll = || {
            dice ^= dice << 13;
            dice ^= dice >> 7;
            dice ^= dice << 17;
            (dice % 1_000) as f64 / 1_000.0
        };
        let mut at = 3.0;
        let mut stalls = Vec::new();
        while at < seconds {
            stalls.push((at, 0.06 + 0.18 * roll()));
            at += 0.8 + 2.4 * roll();
        }
        stalls
    }

    /// Runs the controller for `seconds`; the targets by time, and the
    /// queue the stream itself stood in the path, in ms.
    fn run(&mut self, c: &mut Controller, seconds: f64) -> Vec<(f64, u32, f64)> {
        let tick = TICK.as_secs_f64();
        let mut trace = Vec::new();
        let mut probe = 0.0;
        let (mut heard, mut spell) = (0.0f64, false);
        let mut burst: Option<u32> = None;
        for n in 1..(seconds / tick) as u64 {
            let t = n as f64 * tick;
            let kbps = c.target_kbps() as f64 * (self.uses)(t);
            let mut sent = 0.0;
            while (self.frames as f64) / self.fps < t {
                let at = self.frames as f64 / self.fps;
                self.frames += 1;
                let size = (kbps + probe) / self.fps;
                sent += size;
                let capacity = (self.capacity)(at);
                let mut starts = self.free_at.max(at);
                if let Some(&(from, len)) = self
                    .stalls
                    .iter()
                    .find(|&&(from, len)| starts >= from && starts < from + len)
                {
                    starts = from + len;
                }
                let ends = starts + size / capacity;
                self.free_at = ends;
                self.flying
                    .push_back((at, starts + 0.005, ends + 0.005, size));
            }
            let (mut kbit, mut delay, mut trains) = (0.0, f64::INFINITY, Vec::new());
            while let Some(&(at, first, last, size)) = self.flying.front()
                && last <= t
            {
                self.flying.pop_front();
                kbit += size;
                delay = delay.min(first - at);
                // A frame leaves at eight times the target at most.
                let paced = size / (8.0 * c.target_kbps() as f64);
                trains.push(size / ((last - first).max(paced) + self.spread));
                if last - heard >= 0.15 {
                    spell = true;
                }
                heard = last;
            }
            trains.sort_by(f64::total_cmp);
            let silent = self.flying.front().map_or(0.0, |f| t - f.0.max(heard));
            let quiet = silent > 0.045;
            let any = kbit > 0.0;
            // The viewer's reports cross the same radio.
            let up = !self
                .stalls
                .iter()
                .any(|&(from, len)| t >= from && t < from + len);
            let d = c.update(&Tick {
                t: Duration::from_secs_f64(t),
                report: up.then(|| Feedback {
                    received_kbps: (kbit / tick) as u32,
                    peak_kbps: (kbit / tick) as u32,
                    delay_us: any.then_some((delay * 1e6) as i64),
                    stalled: false,
                    train_kbps: trains.get(trains.len() / 2).map(|&k| k as u32),
                    burst_kbps: burst.take(),
                    unrated: false,
                }),
                rtt: Duration::from_millis(12),
                min_rtt: Duration::from_millis(8),
                sent_kbps: (sent / tick) as u32,
                sent_packets: (sent / 9.6).ceil() as u64,
                lost_packets: 0,
                backlog: Duration::ZERO,
                silent: Duration::from_secs_f64(silent.max(0.0)),
                outage_ended: std::mem::take(&mut spell),
                quiet,
                acked: any,
            });
            probe = c
                .probe(Duration::from_secs_f64(t))
                .map_or(0.0, |p| p.kbps as f64);
            if let Some(kbps) = c.burst(Duration::from_secs_f64(t))
                && self.answers
            {
                let kbit = (kbps as f64 * 0.04).clamp(8.0 * 9.6, 32.0 * 9.6);
                burst = Some((kbit / (kbit / (self.capacity)(t) + self.spread)) as u32);
            }
            let queue = if any { delay * 1000.0 - 5.0 } else { 0.0 };
            trace.push((t, d.target_kbps, queue));
        }
        trace
    }
}

/// The mean target from `from` on, and the share of the time it was under
/// half of `cap`.
fn held(trace: &[(f64, u32, f64)], from: f64, cap: f64) -> (f64, f64) {
    let after: Vec<f64> = trace
        .iter()
        .filter(|r| r.0 >= from)
        .map(|r| r.1 as f64)
        .collect();
    let low = after.iter().filter(|&&k| k < 0.5 * cap).count();
    (
        after.iter().sum::<f64>() / after.len() as f64,
        low as f64 / after.len() as f64,
    )
}

#[test]
fn a_radios_stalls_leave_a_busy_stream_its_rate() {
    let mut c = controller();
    let mut radio = Radio::new(|_| 200_000.0, |_| 1.0, Radio::stalls(60.0));
    let (mean, low) = held(&radio.run(&mut c, 60.0), 3.0, 20_000.0);
    assert!(mean > 18_000.0, "mean {mean}");
    assert!(low < 0.01, "under half {low}");
}

#[test]
fn a_radios_stalls_do_not_strand_a_screen_that_turns_quiet() {
    // Busy for ten seconds, then a page that hardly changes, and at 40 s
    // busy again.
    let mut c = controller();
    let uses = |t: f64| if (10.0..40.0).contains(&t) { 0.1 } else { 1.0 };
    let mut radio = Radio::new(|_| 200_000.0, uses, Radio::stalls(60.0));
    let (mean, low) = held(&radio.run(&mut c, 60.0), 3.0, 20_000.0);
    assert!(mean > 17_000.0, "mean {mean}");
    assert!(low < 0.05, "under half {low}");
}

#[test]
fn a_radio_that_spreads_small_frames_is_no_slow_path() {
    // A screen that sends a tenth of its target over a path with room: its
    // frames are a few datagrams, and the radio's slots set the time
    // between them.
    let mut c = controller();
    let uses = |t: f64| if t < 5.0 { 1.0 } else { 0.1 };
    let mut radio = Radio::new(|_| 200_000.0, uses, Vec::new());
    radio.spread = 0.004;
    let (mean, low) = held(&radio.run(&mut c, 30.0), 3.0, 20_000.0);
    assert!(mean > 18_000.0, "mean {mean}");
    assert!(low < 0.01, "under half {low}");
}

#[test]
fn a_limit_that_was_a_moments_does_not_hold_a_light_screen() {
    // The path carries 3 Mb/s for two seconds, then as much as before,
    // while the screen turns nearly still: nothing it sends shows that.
    // With a viewer that reads bursts, and with one that does not.
    for answers in [true, false] {
        let mut c = controller();
        let capacity = |t: f64| {
            if (8.0..10.0).contains(&t) {
                3_000.0
            } else {
                200_000.0
            }
        };
        let uses = |t: f64| if t < 10.0 { 1.0 } else { 0.05 };
        let mut radio = Radio::new(capacity, uses, Vec::new());
        radio.spread = 0.003;
        radio.answers = answers;
        let trace = radio.run(&mut c, 40.0);
        let cut = trace.iter().any(|r| r.0 > 8.0 && r.1 < 5_000);
        assert!(cut, "the slow moment was followed");
        let back = trace.iter().find(|r| r.0 > 10.5 && r.1 >= 15_000);
        let most = if answers { 14.0 } else { 20.0 };
        assert!(back.is_some_and(|r| r.0 < most), "back at {back:?}");
    }
}

#[test]
fn a_slow_path_still_holds_a_light_screen() {
    // The other side of it: 3 Mb/s for good, a light screen that turns
    // busy at 20 s. The bursts say so, and the first busy moment does not
    // go out at a rate the path never showed.
    let mut c = controller();
    let uses = |t: f64| if t < 20.0 { 0.1 } else { 1.0 };
    let mut radio = Radio::new(|_| 3_000.0, uses, Vec::new());
    radio.spread = 0.003;
    let trace = radio.run(&mut c, 40.0);
    let worst = trace.iter().filter(|r| r.0 > 20.0).map(|r| r.2);
    let worst = worst.fold(0.0, f64::max);
    assert!(worst < 150.0, "queued {worst} ms");
}

#[test]
fn a_start_on_a_slow_path_stops_at_its_first_readings() {
    // A screen that uses half its target while the start climbs, then all
    // of it: the frames' readings hold the climb, though what is sent is
    // far below them.
    let mut c = controller();
    let uses = |t: f64| if t < 1.0 { 0.35 } else { 1.0 };
    let mut radio = Radio::new(|_| 5_000.0, uses, Vec::new());
    radio.fps = 60.0;
    let trace = radio.run(&mut c, 10.0);
    let worst = trace.iter().map(|r| r.2).fold(0.0, f64::max);
    let top = trace.iter().map(|r| r.1).max().unwrap();
    assert!(
        worst < 40.0 && top < 5_000,
        "queued {worst} ms, up to {top}"
    );
}

#[test]
fn a_screen_that_uses_most_of_its_target_is_not_held_there() {
    // A screen that sends six tenths of whatever it is given, on a path with
    // room: what it receives proves nine tenths of the target, never more,
    // and it sends too much for a probe.
    let mut c = controller();
    let mut radio = Radio::new(|_| 200_000.0, |_| 0.6, Vec::new());
    radio.spread = 0.003;
    let trace = radio.run(&mut c, 10.0);
    let there = trace.iter().find(|r| r.1 >= 18_000).map(|r| r.0);
    assert!(there.is_some_and(|t| t < 3.0), "at the cap at {there:?}");
    // And on one that carries 5 Mb/s it is not taken past that.
    let mut c = controller();
    let mut radio = Radio::new(|_| 5_000.0, |_| 0.6, Vec::new());
    radio.spread = 0.003;
    let trace = radio.run(&mut c, 20.0);
    let worst = trace.iter().map(|r| r.2).fold(0.0, f64::max);
    let top = trace.iter().map(|r| r.1).max().unwrap();
    assert!(worst < 40.0 && top <= 8_000, "queued {worst}, up to {top}");
}
