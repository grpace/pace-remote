//! What stands where a computer has no last picture yet: a quiet piece of
//! the coast the store pictures show (`scripts/store-pictures/landscape.py`),
//! in the kit's own grays. A sun or a moon low over the sea, hazy ridges
//! behind it, a headland, and the near land the computer's drawing is set
//! in. Each computer has its own piece, the same on every device, and it is
//! plainly no screen.
//!
//! The shapes are decided here, once, from the computer's name; an app
//! fills them in order with the kit's colors for its theme (`coast` in
//! `brand/tokens.json`) and draws the computer's kind over them. They are
//! outlines, so they are crisp at any size; an app keeps what it made of
//! them for a size and draws that again.

use std::f32::consts::TAU;

/// What a shape of a coast is, which is the color it takes: `coast` in
/// `brand/tokens.json`, by the same names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CoastFill {
    Sky,
    /// The sun, and the moon in the dark theme.
    Sun,
    /// The ridges on the horizon, the ones behind lost in the haze.
    Far,
    Middle,
    Sea,
    /// The light lying on the sea.
    Glint,
    Headland,
    /// The land in front, at its left foot always deep enough to carry the
    /// drawing of the computer's kind.
    Near,
}

/// One flat shape of a coast.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CoastShape {
    pub fill: CoastFill,
    /// Its closed outline: x and y in turn, as shares of the place's width
    /// and height, from its top left.
    pub points: Vec<f32>,
}

/// The coast of the computer with this name in the fleet, for a place
/// `aspect` times as wide as it is tall: shapes to fill in this order, the
/// first of them the whole place.
#[uniffi::export]
pub fn coast(name: &str, aspect: f32) -> Vec<CoastShape> {
    let aspect = if aspect.is_finite() {
        aspect.clamp(0.5, 6.0)
    } else {
        2.0
    };
    let mut chance = Chance::of(name);
    // The headland stands on one side, the sun over open water on the other.
    let horizon = chance.between(0.56, 0.64);
    let right = chance.next() < 0.62;
    let sun = if right {
        chance.between(0.22, 0.38)
    } else {
        chance.between(0.64, 0.80)
    };
    let size = chance.between(0.075, 0.10);
    let height = horizon - chance.between(-0.03, 0.17);

    let mut shapes = vec![
        shape(
            CoastFill::Sky,
            [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)],
        ),
        shape(
            CoastFill::Sun,
            (0..SUN).map(|i| {
                let (y, x) = (TAU * i as f32 / SUN as f32).sin_cos();
                (sun + x * size / aspect, height + y * size)
            }),
        ),
    ];

    // Ridges sink toward the sun, which needs open water under it.
    let sinks =
        |t: f32, over: f32, by: f32| 1.0 - by * (-((t - sun) * aspect / over).powi(2)).exp();
    let far = ridge(&mut chance, aspect, [0.33, 0.85, 2.0], 0.005, |p| {
        horizon - ((0.03 + 0.17 * p.wave + p.rough) * sinks(p.t, 0.5, 0.9)).max(0.0)
    });
    let middle = ridge(&mut chance, aspect, [0.45, 1.2, 2.8], 0.005, |p| {
        horizon - ((0.13 * p.wave + p.rough) * sinks(p.t, 0.62, 1.0)).max(0.0)
    });
    shapes.push(land(CoastFill::Far, &far));
    shapes.push(land(CoastFill::Middle, &middle));
    shapes.push(shape(
        CoastFill::Sea,
        [(0.0, horizon), (1.0, horizon), (1.0, 1.0), (0.0, 1.0)],
    ));

    // The headland falls into the sea on the sun's side.
    let shore = chance.between(0.44, 0.60);
    let top = chance.between(0.20, 0.34);
    let side = |t: f32| if right { t } else { 1.0 - t };
    let headland = ridge(&mut chance, aspect, [0.42, 1.15, 2.6], 0.009, |p| {
        let s = side(p.t);
        let up = eased(shore - 0.10, shore + 0.34, s);
        horizon + 0.16
            - (0.06 + top * (0.55 + 0.9 * p.wave)) * up
            - p.rough * eased(shore - 0.10, shore + 0.05, s)
            + 0.35 * (1.0 - eased(shore - 0.16, shore + 0.02, s))
    });
    let foot = chance.between(0.24, 0.42);
    let dip = chance.between(0.05, 0.10);
    let rise = chance.between(0.10, 0.30);
    let near = ridge(&mut chance, aspect, [0.6, 1.5, 3.4], 0.009, |p| {
        let left = 1.0 - eased(foot * 0.55, foot + 0.22, p.t);
        let other = eased(0.62, 1.0, p.t);
        1.0 - (dip
            + 0.05 * p.wave
            + left * (0.27 + 0.08 * p.wave)
            + other * rise * (0.4 + 0.9 * p.wave)
            + p.rough * (0.4 + left * 0.6))
    });

    for i in 0..GLINTS {
        let down = i as f32 / GLINTS as f32;
        let wide = (0.20 - 0.10 * down) * chance.between(0.55, 1.0) / aspect;
        let y = horizon + 0.035 + 0.27 * down.powf(1.2);
        let x = sun + chance.between(-0.05, 0.05) * (1.0 + down) / aspect - wide / 2.0;
        shapes.push(shape(
            CoastFill::Glint,
            [(x, y), (x + wide, y), (x + wide, y + GLINT), (x, y + GLINT)],
        ));
    }
    shapes.push(land(CoastFill::Headland, &headland));
    // One in three has the lighthouse on its headland.
    if chance.next() < 0.34 {
        let s = shore + chance.between(0.10, 0.20);
        let (x, y) = headland[(side(s) * STEPS as f32).round() as usize];
        shapes.push(shape(
            CoastFill::Headland,
            LIGHTHOUSE
                .iter()
                .map(|(px, py)| (x + px * TOWER / aspect, y + 0.012 + py * TOWER)),
        ));
    }
    shapes.push(land(CoastFill::Near, &near));
    shapes
}

/// How many pieces a skyline has, and the sun's edge.
const STEPS: usize = 120;
const SUN: usize = 72;
const GLINTS: usize = 5;
/// How thick a stroke of light is, as a share of the height.
const GLINT: f32 = 0.0105;
/// The lighthouse of the store pictures, its foot at the origin, and its
/// unit as a share of the height.
const LIGHTHOUSE: [(f32, f32); 15] = [
    (-7.0, 0.0),
    (-4.6, -44.0),
    (-7.5, -44.0),
    (-7.5, -47.0),
    (-4.0, -47.0),
    (-4.0, -55.0),
    (-5.5, -55.0),
    (0.0, -61.5),
    (5.5, -55.0),
    (4.0, -55.0),
    (4.0, -47.0),
    (7.5, -47.0),
    (7.5, -44.0),
    (4.6, -44.0),
    (7.0, 0.0),
];
const TOWER: f32 = 0.0024;

/// Where a skyline is: along the place, how high its waves are there (0 to
/// 1), and the walk on top that makes it rock.
struct Along {
    t: f32,
    wave: f32,
    rough: f32,
}

/// A skyline from the left edge to the right one: slow waves of these
/// frequencies, in place heights, so land keeps its shape at any aspect.
fn ridge(
    chance: &mut Chance,
    aspect: f32,
    waves: [f32; 3],
    rough: f32,
    y: impl Fn(Along) -> f32,
) -> Vec<(f32, f32)> {
    let phases = waves.map(|_| chance.between(0.0, TAU));
    let weight = |i: usize| (i as f32 + 1.0).powf(-1.2);
    let all: f32 = (0..waves.len()).map(weight).sum();
    let mut walk = 0.0;
    (0..=STEPS)
        .map(|i| {
            let t = i as f32 / STEPS as f32;
            let x = (t - 0.5) * aspect;
            walk = walk * 0.86 + chance.between(-rough, rough);
            let sum: f32 = waves
                .iter()
                .zip(phases)
                .enumerate()
                .map(|(i, (f, p))| (x * f * TAU + p).sin() * weight(i))
                .sum();
            let wave = 0.5 + 0.5 * sum / all;
            (
                t,
                y(Along {
                    t,
                    wave,
                    rough: walk,
                }),
            )
        })
        .collect()
}

/// From 0 to 1 between `a` and `b`, easing at both ends.
fn eased(a: f32, b: f32, x: f32) -> f32 {
    let u = ((x - a) / (b - a)).clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

fn shape(fill: CoastFill, outline: impl IntoIterator<Item = (f32, f32)>) -> CoastShape {
    CoastShape {
        fill,
        points: outline.into_iter().flat_map(|(x, y)| [x, y]).collect(),
    }
}

/// Everything under a skyline.
fn land(fill: CoastFill, skyline: &[(f32, f32)]) -> CoastShape {
    let floor = [(1.0, 1.05), (0.0, 1.05)];
    shape(fill, skyline.iter().copied().chain(floor))
}

/// The same numbers for the same name on every device: FNV-1a, then
/// SplitMix64.
struct Chance(u64);

impl Chance {
    fn of(name: &str) -> Self {
        Self(name.bytes().fold(0xCBF2_9CE4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3)
        }))
    }

    /// The next one, from 0 up to 1.
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u32 << 24) as f32
    }

    fn between(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next()
    }
}
