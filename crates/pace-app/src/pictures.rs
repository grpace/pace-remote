//! Each computer's last picture, as this app shows it: on Home's cards, in
//! the sidebar and its rail, and in the Fleet table. What is kept, and
//! when, is the shared core's (`pace_client::pictures`); this hands it the
//! picture of the screen in front, and draws the ones it kept.
//!
//! **Drawing.** A place asks for its picture at the size it is drawn, in
//! the window's own pixels. One thread reads the file, cuts it to the
//! place's shape from the bottom and scales it once, so it is sharp, never
//! stretched, and the interface never waits. Until a new size is ready
//! (the window being resized) the last one is drawn, cut to the new shape.
//! A card of a computer that has none shows its piece of the coast
//! (`pace_client::coast`), made by the same thread in the same way.
//!
//! **Taking.** Once a second the core is asked whether the screen in front
//! is due (`App::keep_pictures`); after a yes, a thread of its own turns
//! the newest picture's planes into pixels. Nothing runs on the frame path.

use crate::{app::App, screen::Screen, theme};
use eframe::egui::{self, ColorImage, Rect, TextureHandle, TextureOptions, Vec2, pos2, vec2};
use image::{RgbImage, imageops};
use pace_client::{CoastFill, LastPicture, PictureMoment, PixelOrder, TakenPicture};
use pace_network::lock::Locked;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

/// Where a computer's picture is drawn: each place holds its own size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Place {
    Lead,
    Card,
    Sidebar,
    Rail,
    Table,
}

impl Place {
    /// Large enough for a landscape where there is no picture. The small
    /// ones have the computer's drawing alone.
    fn scenic(self) -> bool {
        matches!(self, Self::Lead | Self::Card)
    }
}

/// What a texture is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Of {
    /// The last picture written at this time.
    Picture(u64),
    /// The computer's coast, in the dark theme or the light one.
    Coast { dark: bool },
}

/// How long a picture nobody drew keeps its texture.
const UNSEEN: Duration = Duration::from_secs(20);
/// How often the core is asked whether the screen in front is due.
const ASK_EVERY: Duration = Duration::from_secs(1);
/// The pictures the loader keeps decoded, for the sizes asked for next.
const DECODED: usize = 6;

type Key = (String, Place);

/// One picture, cut and scaled for one place.
#[derive(Clone)]
struct Drawn {
    texture: TextureHandle,
    size: [u32; 2],
    of: Of,
}

/// What a place holds.
struct Held {
    drawn: Option<Drawn>,
    /// The one before it, while the new one fades in over it.
    before: Option<Drawn>,
    changed: f64,
    /// What the loader was last asked for, and the size.
    asked: Option<(Of, [u32; 2])>,
    /// The file could not be read, as of this one.
    unreadable: Option<u64>,
    seen: Instant,
}

/// A picture to load.
struct Ask {
    key: Key,
    /// The file of a picture; a coast has none.
    path: PathBuf,
    of: Of,
    size: [u32; 2],
}

/// A picture loaded, or `None` where its file is none.
struct Loaded {
    key: Key,
    of: Of,
    size: [u32; 2],
    image: Option<ColorImage>,
}

/// What a place draws now.
pub enum Shown {
    /// The computer has no picture: its drawing goes there.
    Nothing,
    /// It is on its way: the ground alone.
    Loading,
    /// These, bottom to top: the texture, the part of it to draw, and how
    /// opaque; and over them the computer's drawing, set in its coast.
    Picture {
        layers: Vec<(egui::TextureId, Rect, f32)>,
        drawing: f32,
    },
}

/// The app's pictures.
#[derive(Default)]
pub struct Pictures {
    /// Each computer's, by its name in the fleet, as the core last said.
    pub kept: HashMap<String, LastPicture>,
    /// Whether they are kept, once Settings asked.
    pub on: Option<bool>,
    held: HashMap<Key, Held>,
    loader: Option<mpsc::Sender<Ask>>,
    done: Arc<Mutex<Vec<Loaded>>>,
    asked_core: Option<Instant>,
    /// The screen that was in front at the last look, by its tab.
    front: Option<u64>,
}

impl Pictures {
    /// The part of a picture of `size` that fills a place of `want`, both
    /// in pixels: never squeezed, cut from the bottom, or from both sides
    /// where the place is the narrower.
    fn cut(size: [f32; 2], want: [f32; 2]) -> Rect {
        let scale = (want[0] / size[0]).max(want[1] / size[1]);
        let part = vec2(want[0] / scale / size[0], want[1] / scale / size[1]);
        Rect::from_min_size(pos2((1.0 - part.x) / 2.0, 0.0), part)
    }

    /// Takes what the loader finished. Once a frame, before drawing.
    pub fn take_loaded(&mut self, ctx: &egui::Context) {
        let done = std::mem::take(&mut *self.done.locked());
        let now = ctx.input(|i| i.time);
        for loaded in done {
            let Some(held) = self.held.get_mut(&loaded.key) else {
                continue;
            };
            let Some(image) = loaded.image else {
                if let Of::Picture(taken) = loaded.of {
                    held.unreadable = Some(taken);
                }
                continue;
            };
            let texture = ctx.load_texture(
                format!("last-picture-{}-{:?}", loaded.key.0, loaded.key.1),
                image,
                TextureOptions::LINEAR,
            );
            let new = Drawn {
                texture,
                size: loaded.size,
                of: loaded.of,
            };
            // Another picture fades in; the same one at another size is
            // there at once.
            let old = held.drawn.replace(new);
            if old.as_ref().is_some_and(|o| o.of != loaded.of) {
                held.before = old;
                held.changed = now;
            } else if old.is_none() {
                held.changed = f64::NEG_INFINITY;
            }
        }
        self.held.retain(|_, h| h.seen.elapsed() < UNSEEN);
    }

    /// What to draw of `name`'s picture at `place`, over `size` points.
    pub fn shown(
        &mut self,
        ctx: &egui::Context,
        name: &str,
        place: Place,
        picture: Option<&LastPicture>,
        size: Vec2,
    ) -> Shown {
        let key = (name.to_owned(), place);
        let picture = picture.filter(|p| {
            let held = self.held.get(&key);
            held.is_none_or(|h| h.unreadable != Some(p.taken))
        });
        let (of, path) = match picture {
            Some(picture) => (Of::Picture(picture.taken), PathBuf::from(&picture.path)),
            None if place.scenic() => {
                let dark = theme::palette(ctx).dark;
                (Of::Coast { dark }, PathBuf::new())
            }
            None => return Shown::Nothing,
        };
        let ppp = ctx.pixels_per_point();
        let want = [
            ((size.x * ppp).round() as u32).max(1),
            ((size.y * ppp).round() as u32).max(1),
        ];
        let held = self.held.entry(key.clone()).or_insert_with(|| Held {
            drawn: None,
            before: None,
            changed: f64::NEG_INFINITY,
            asked: None,
            unreadable: None,
            seen: Instant::now(),
        });
        held.seen = Instant::now();
        if held.asked != Some((of, want)) {
            held.asked = Some((of, want));
            let ask = Ask {
                key,
                path,
                of,
                size: want,
            };
            let loader = self
                .loader
                .get_or_insert_with(|| start(ctx.clone(), self.done.clone()));
            if let Err(mpsc::SendError(ask)) = loader.send(ask) {
                // It ended (a bug, already logged): another takes over.
                let again = start(ctx.clone(), self.done.clone());
                let _ = again.send(ask);
                self.loader = Some(again);
            }
        }
        let Some(drawn) = &held.drawn else {
            return Shown::Loading;
        };
        let want = want.map(|n| n as f32);
        let part = |d: &Drawn| Self::cut(d.size.map(|n| n as f32), want);
        let t = {
            let seconds = pace_viewer::motion::seconds(theme::Motion::State, true) as f64;
            let now = ctx.input(|i| i.time);
            (((now - held.changed) / seconds).clamp(0.0, 1.0)) as f32
        };
        let coast = |d: &Drawn| matches!(d.of, Of::Coast { .. });
        let shown = pace_brand::motion::ease(t);
        let mut layers = Vec::with_capacity(2);
        let mut drawing = if coast(drawn) { shown } else { 0.0 };
        if t < 1.0
            && let Some(before) = &held.before
        {
            layers.push((before.texture.id(), part(before), 1.0));
            if coast(before) {
                drawing = if coast(drawn) { 1.0 } else { 1.0 - shown };
            }
            ctx.request_repaint();
        }
        layers.push((drawn.texture.id(), part(drawn), shown));
        if t >= 1.0 {
            held.before = None;
        }
        Shown::Picture { layers, drawing }
    }
}

/// The loader: one thread that answers the newest ask of each place.
fn start(ctx: egui::Context, done: Arc<Mutex<Vec<Loaded>>>) -> mpsc::Sender<Ask> {
    let (tx, rx) = mpsc::channel::<Ask>();
    let spawned = std::thread::Builder::new()
        .name("card-pictures".into())
        .spawn(move || {
            let mut decoded: Vec<(PathBuf, u64, Option<Arc<RgbImage>>)> = Vec::new();
            let mut waiting: Vec<Ask> = Vec::new();
            loop {
                if waiting.is_empty() {
                    match rx.recv() {
                        Ok(ask) => waiting.push(ask),
                        Err(_) => return,
                    }
                }
                // A window being resized asks for many sizes: only the
                // last of each place is made.
                for ask in rx.try_iter() {
                    waiting.retain(|w| w.key != ask.key);
                    waiting.push(ask);
                }
                let ask = waiting.remove(0);
                let taken = match ask.of {
                    Of::Picture(taken) => taken,
                    Of::Coast { dark } => {
                        done.locked().push(Loaded {
                            image: Some(coast(&ask.key.0, dark, ask.size)),
                            key: ask.key,
                            of: ask.of,
                            size: ask.size,
                        });
                        ctx.request_repaint();
                        continue;
                    }
                };
                let at = decoded
                    .iter()
                    .position(|(path, at, _)| *path == ask.path && *at == taken);
                let source = match at {
                    Some(at) => decoded[at].2.clone(),
                    None => {
                        let read = image::open(&ask.path).map(|i| Arc::new(i.into_rgb8())).ok();
                        decoded.retain(|(path, ..)| *path != ask.path);
                        if decoded.len() >= DECODED {
                            decoded.remove(0);
                        }
                        decoded.push((ask.path.clone(), taken, read.clone()));
                        read
                    }
                };
                done.locked().push(Loaded {
                    image: source.map(|source| fitted(&source, ask.size)),
                    key: ask.key,
                    of: ask.of,
                    size: ask.size,
                });
                ctx.request_repaint();
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("the computers' pictures can't be loaded: {e}");
    }
    tx
}

/// The coast of the computer called `name`, in a theme's grays.
fn coast(name: &str, dark: bool, size: [u32; 2]) -> ColorImage {
    let k = if dark {
        pace_brand::COAST_DARK
    } else {
        pace_brand::COAST_LIGHT
    };
    let [w, h] = size.map(|n| n as usize);
    let (wide, tall) = (w as f32, h as f32);
    let mut pixels = vec![egui::Color32::TRANSPARENT; w * h];
    for shape in pace_client::coast(name, wide / tall) {
        let fill = match shape.fill {
            CoastFill::Sky => k.sky,
            CoastFill::Sun => k.sun,
            CoastFill::Far => k.far,
            CoastFill::Middle => k.middle,
            CoastFill::Sea => k.sea,
            CoastFill::Glint => k.glint,
            CoastFill::Headland => k.headland,
            CoastFill::Near => k.near,
        };
        let fill = theme::color(fill);
        // The whole place, first: nothing to work out.
        if shape.fill == CoastFill::Sky {
            pixels.fill(fill);
            continue;
        }
        let outline: Vec<_> = shape
            .points
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| {
                ab_glyph_rasterizer::point(
                    (p[0] * wide).clamp(0.0, wide),
                    (p[1] * tall).clamp(0.0, tall),
                )
            })
            .collect();
        let mut raster = ab_glyph_rasterizer::Rasterizer::new(w, h);
        for (i, from) in outline.iter().enumerate() {
            raster.draw_line(*from, outline[(i + 1) % outline.len()]);
        }
        raster.for_each_pixel(|i, covered| {
            if covered > 0.0 {
                pixels[i] = pixels[i].lerp_to_gamma(fill, covered.min(1.0));
            }
        });
    }
    ColorImage::new([w, h], pixels)
}

/// `source` cut to the shape of `want` and scaled to it.
fn fitted(source: &RgbImage, want: [u32; 2]) -> ColorImage {
    let size = [source.width() as f32, source.height() as f32];
    let cut = Pictures::cut(size, want.map(|n| n as f32));
    let side = |n: f32, most: u32| (n.round() as u32).clamp(1, most);
    let (w, h) = (
        side(cut.width() * size[0], source.width()),
        side(cut.height() * size[1], source.height()),
    );
    let x = ((cut.left() * size[0]).round() as u32).min(source.width() - w);
    let part = imageops::crop_imm(source, x, 0, w, h);
    // Lanczos for a picture made smaller, its lines kept; a softer curve
    // where it is made larger, which rings less.
    let filter = if want[0] <= w {
        imageops::FilterType::Lanczos3
    } else {
        imageops::FilterType::CatmullRom
    };
    let made = imageops::resize(&*part, want[0], want[1], filter);
    ColorImage::from_rgb([want[0] as usize, want[1] as usize], made.as_raw())
}

/// Tells the interface that the core kept a picture, or deleted some.
struct Changed(crate::ops::Env);

impl pace_client::LastPicturesListener for Changed {
    fn last_pictures_changed(&self) {
        self.0.send(crate::ops::Event::PicturesChanged);
    }
}

impl App {
    /// Hears from the core when a picture changes, from the app's start.
    pub fn watch_pictures(&self) {
        if let Some(device) = &self.device {
            device.watch_last_pictures(Arc::new(Changed(self.env.clone())));
        }
    }

    /// Reads which pictures there are, off the interface's thread.
    pub fn read_pictures(&self) {
        let Some(device) = self.device.clone() else {
            return;
        };
        let env = self.env.clone();
        self.rt.spawn_blocking(move || {
            env.send(crate::ops::Event::Pictures(device.last_pictures()));
        });
    }

    /// Once a second, whether the screen in front is due for its picture;
    /// and the picture of one that has just left the front.
    pub fn keep_pictures(&mut self) {
        let front = self
            .work
            .tabs
            .get(self.work.selected)
            .filter(|t| self.work.open && !self.hidden && t.screen().is_some())
            .map(|t| t.id);
        if front != self.pictures.front {
            let left = std::mem::replace(&mut self.pictures.front, front);
            if let Some(screen) = self
                .work
                .tabs
                .iter()
                .find(|t| Some(t.id) == left)
                .and_then(|t| t.screen())
            {
                keep(screen, PictureMoment::Leaving, false);
            }
        }
        if self
            .pictures
            .asked_core
            .is_some_and(|at| at.elapsed() < ASK_EVERY)
        {
            return;
        }
        self.pictures.asked_core = Some(Instant::now());
        if let Some(screen) = self
            .work
            .tabs
            .get(self.work.selected)
            .filter(|t| Some(t.id) == front)
            .and_then(|t| t.screen())
        {
            keep(screen, PictureMoment::InFront, false);
        }
    }

    /// The screen in the tab at `index` is about to close, the whole app
    /// with it when `here`.
    pub fn keep_last_look(&mut self, index: usize, here: bool) {
        if let Some(tab) = self.work.tabs.get(index)
            // One behind the others gave its picture as it left the front.
            && self.pictures.front == Some(tab.id)
            && let Some(screen) = tab.screen()
        {
            keep(screen, PictureMoment::Leaving, here);
            self.pictures.front = None;
        }
    }
}

/// Hands the core the picture `screen` shows, if it asks for one now. Made
/// on a thread of its own, or here when the app is about to be gone
/// (`here`).
fn keep(screen: &Screen, moment: PictureMoment, here: bool) {
    let (Some(session), Some(planes)) = (&screen.session, screen.newest()) else {
        return;
    };
    if !screen.live() || !session.picture_due(moment) {
        return;
    }
    let session = session.clone();
    let make = move || {
        let [width, height] = planes.size;
        let mut pixels = vec![0; width * height * 4];
        planes.to_rgba(&mut pixels);
        session.keep_picture(TakenPicture::Pixels {
            width: width as u32,
            height: height as u32,
            stride: width as u32 * 4,
            order: PixelOrder::Rgba,
            pixels,
        });
    };
    if here {
        return make();
    }
    let spawned = std::thread::Builder::new()
        .name("last-picture".into())
        .spawn(make);
    if let Err(e) = spawned {
        tracing::debug!("a last picture was not taken: {e}");
    }
}
