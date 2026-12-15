//! What the computer's own screens are showing, read from the kernel's
//! display driver (KMS) rather than from any desktop: each screen's
//! framebuffer and pointer image, as files another process can map.
//!
//! This is the one thing only root can ask for. The kernel hands out a
//! framebuffer's memory to the program that is drawing on the screen (the
//! display manager's greeter, a user's compositor) or to a caller with
//! `CAP_SYS_ADMIN`; a login screen belongs to no user, so there is no
//! other way to it on Wayland. The keeper ([`super::keeper`]) runs this
//! and nothing else of note.
//!
//! The ioctls are the kernel's own (`drm.h`, `drm_mode.h`), called through
//! `libc` with the structures as the kernel lays them out, so no display
//! library is loaded into a root process. Nothing here writes to the
//! display: every call reads.

use super::seat::{Stamp, stamp};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::File,
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
    path::PathBuf,
};

/// One plane of a screen: its picture, or its pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Picture,
    Pointer,
}

/// A framebuffer: its size, its pixel format and layout as the kernel
/// names them, and which of the files sent with the message is its memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Framebuffer {
    /// The kernel's number for it, which changes when the screen flips to
    /// another buffer.
    pub id: u32,
    pub width: u32,
    pub height: u32,
    /// The format's four-character code (`XR24` is BGRX in memory).
    pub format: u32,
    /// The layout modifier, when the driver says one; `None` when it is
    /// the driver's own business.
    pub modifier: Option<u64>,
    /// Its memory: one layer for the formats a desktop is drawn in, more
    /// when the driver keeps compression data beside the pixels.
    pub layers: Vec<Layer>,
}

/// One layer of a framebuffer's memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layer {
    /// Which file of the message holds it. `None` in an answer that
    /// carries no files (a poll).
    pub file: Option<usize>,
    pub offset: u32,
    pub pitch: u32,
}

/// One plane that is on a screen now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plane {
    pub kind: Kind,
    pub fb: Framebuffer,
    /// Where it is on the screen, in the screen's pixels.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// The part of the framebuffer shown, in its pixels.
    pub src: (u32, u32, u32, u32),
    /// The pointer's hot spot within its image, where the driver says.
    pub hotspot: Option<(i32, i32)>,
    /// How the plane turns its framebuffer as it is shown: the kernel's
    /// `rotation`, in quarter turns counter-clockwise. A desktop that turns
    /// a monitor this way draws its framebuffer upright; most turn the
    /// picture as they draw it, and leave this 0.
    #[serde(default)]
    pub turn: u8,
}

/// One screen that is lit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screen {
    /// The card it is on, and the driver's name.
    pub card: String,
    pub driver: String,
    pub crtc: u32,
    /// The connector's name, as desktops name it (`DP-1`, `eDP-1`).
    pub name: String,
    /// The mode's size.
    pub width: u32,
    pub height: u32,
    pub planes: Vec<Plane>,
    /// The monitor is sent a high dynamic range signal (its connector has
    /// HDR metadata), so a framebuffer of floats holds PQ-coded light.
    #[serde(default)]
    pub hdr: bool,
}

const DRM_IOCTL_BASE: u64 = b'd' as u64;
const fn iowr(nr: u64, size: usize) -> u64 {
    (3 << 30) | ((size as u64) << 16) | (DRM_IOCTL_BASE << 8) | nr
}
const fn iow(nr: u64, size: usize) -> u64 {
    (1 << 30) | ((size as u64) << 16) | (DRM_IOCTL_BASE << 8) | nr
}

#[repr(C)]
#[derive(Default)]
struct Version {
    major: i32,
    minor: i32,
    patch: i32,
    name_len: usize,
    name: usize,
    date_len: usize,
    date: usize,
    desc_len: usize,
    desc: usize,
}

#[repr(C)]
#[derive(Default)]
struct ClientCap {
    capability: u64,
    value: u64,
}

#[repr(C)]
#[derive(Default)]
struct GemClose {
    handle: u32,
    pad: u32,
}

#[repr(C)]
#[derive(Default)]
struct PrimeHandle {
    handle: u32,
    flags: u32,
    fd: i32,
}

#[repr(C)]
#[derive(Default)]
struct CardRes {
    fb_id_ptr: u64,
    crtc_id_ptr: u64,
    connector_id_ptr: u64,
    encoder_id_ptr: u64,
    count_fbs: u32,
    count_crtcs: u32,
    count_connectors: u32,
    count_encoders: u32,
    min_width: u32,
    max_width: u32,
    min_height: u32,
    max_height: u32,
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct ModeInfo {
    clock: u32,
    hdisplay: u16,
    hsync_start: u16,
    hsync_end: u16,
    htotal: u16,
    hskew: u16,
    vdisplay: u16,
    vsync_start: u16,
    vsync_end: u16,
    vtotal: u16,
    vscan: u16,
    vrefresh: u32,
    flags: u32,
    kind: u32,
    name: [u8; 32],
}

#[repr(C)]
#[derive(Default)]
struct Crtc {
    set_connectors_ptr: u64,
    count_connectors: u32,
    crtc_id: u32,
    fb_id: u32,
    x: u32,
    y: u32,
    gamma_size: u32,
    mode_valid: u32,
    mode: ModeInfo,
}

#[repr(C)]
#[derive(Default)]
struct Encoder {
    encoder_id: u32,
    encoder_type: u32,
    crtc_id: u32,
    possible_crtcs: u32,
    possible_clones: u32,
}

#[repr(C)]
#[derive(Default)]
struct Connector {
    encoders_ptr: u64,
    modes_ptr: u64,
    props_ptr: u64,
    prop_values_ptr: u64,
    count_modes: u32,
    count_props: u32,
    count_encoders: u32,
    encoder_id: u32,
    connector_id: u32,
    connector_type: u32,
    connector_type_id: u32,
    connection: u32,
    mm_width: u32,
    mm_height: u32,
    subpixel: u32,
    pad: u32,
}

#[repr(C)]
#[derive(Default)]
struct PlaneRes {
    plane_id_ptr: u64,
    count_planes: u32,
}

#[repr(C)]
#[derive(Default)]
struct GetPlane {
    plane_id: u32,
    crtc_id: u32,
    fb_id: u32,
    possible_crtcs: u32,
    gamma_size: u32,
    count_format_types: u32,
    format_type_ptr: u64,
}

#[repr(C)]
#[derive(Default)]
struct ObjProperties {
    props_ptr: u64,
    prop_values_ptr: u64,
    count_props: u32,
    obj_id: u32,
    obj_type: u32,
}

#[repr(C)]
#[derive(Default)]
struct GetProperty {
    values_ptr: u64,
    enum_blob_ptr: u64,
    prop_id: u32,
    flags: u32,
    name: [u8; 32],
    count_values: u32,
    count_enum_blobs: u32,
}

#[repr(C)]
#[derive(Default)]
struct FbCmd2 {
    fb_id: u32,
    width: u32,
    height: u32,
    pixel_format: u32,
    flags: u32,
    handles: [u32; 4],
    pitches: [u32; 4],
    offsets: [u32; 4],
    modifier: [u64; 4],
}

const IOCTL_DROP_MASTER: u64 = (DRM_IOCTL_BASE << 8) | 0x1f;
const IOCTL_VERSION: u64 = iowr(0x00, size_of::<Version>());
const IOCTL_GEM_CLOSE: u64 = iow(0x09, size_of::<GemClose>());
const IOCTL_SET_CLIENT_CAP: u64 = iow(0x0d, size_of::<ClientCap>());
const IOCTL_PRIME_HANDLE_TO_FD: u64 = iowr(0x2d, size_of::<PrimeHandle>());
const IOCTL_GETRESOURCES: u64 = iowr(0xA0, size_of::<CardRes>());
const IOCTL_GETCRTC: u64 = iowr(0xA1, size_of::<Crtc>());
const IOCTL_GETENCODER: u64 = iowr(0xA6, size_of::<Encoder>());
const IOCTL_GETCONNECTOR: u64 = iowr(0xA7, size_of::<Connector>());
const IOCTL_GETPROPERTY: u64 = iowr(0xAA, size_of::<GetProperty>());
const IOCTL_GETPLANERESOURCES: u64 = iowr(0xB5, size_of::<PlaneRes>());
const IOCTL_GETPLANE: u64 = iowr(0xB6, size_of::<GetPlane>());
const IOCTL_OBJ_GETPROPERTIES: u64 = iowr(0xB9, size_of::<ObjProperties>());
const IOCTL_GETFB2: u64 = iowr(0xCE, size_of::<FbCmd2>());

const CLIENT_CAP_UNIVERSAL_PLANES: u64 = 2;
const CLIENT_CAP_ATOMIC: u64 = 3;
const OBJECT_PLANE: u32 = 0xeeee_eeee;
const OBJECT_CONNECTOR: u32 = 0xc0c0_c0c0;
const FB_MODIFIERS: u32 = 1 << 1;
const PLANE_TYPE_PRIMARY: u64 = 1;
const PLANE_TYPE_CURSOR: u64 = 2;
const CONNECTED: u32 = 1;
/// The most screens, planes and properties this reads from one card: far
/// more than any has, and a bound on what one request can cost.
const MOST: u32 = 256;

fn ioctl<T>(fd: RawFd, request: u64, arg: &mut T) -> io::Result<()> {
    loop {
        // SAFETY: `request` is the ioctl whose argument the kernel defines
        // as `T`, laid out as `#[repr(C)]` above; `arg` is valid for the
        // call. Pointers inside `arg` are set by the caller to buffers
        // that outlive it.
        let r = unsafe { libc::ioctl(fd, request as _, arg as *mut T) };
        if r == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if !matches!(e.raw_os_error(), Some(libc::EINTR | libc::EAGAIN)) {
            return Err(e);
        }
    }
}

/// A display card, opened to read.
pub struct Card {
    file: File,
    pub path: String,
    pub driver: String,
    /// Property names by number: they never change while the card is
    /// open.
    names: HashMap<u32, String>,
    /// The device manager's record of the card, and what it said last.
    seat: SeatRecord,
}

/// The seat a card is on, as the device manager (udev) records it, which
/// is what the login manager goes by: `ID_SEAT` in the device's record,
/// and `seat0` where the record names none or there is no record (a
/// computer without udev has one seat).
pub fn seat_in_record(record: Option<&str>) -> &str {
    record
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("E:ID_SEAT="))
        })
        .map(str::trim)
        .filter(|seat| !seat.is_empty())
        .unwrap_or("seat0")
}

/// The seat whose screen the system service shows: the one the login
/// manager is asked about ([`super::seat`]). A card another seat has is
/// another person's screen.
pub const FIRST_SEAT: &str = "seat0";

struct SeatRecord {
    path: Option<PathBuf>,
    stamp: Stamp,
    first: bool,
}

impl SeatRecord {
    /// The record of the device at `node`, by its device number.
    fn of(node: &std::path::Path) -> Self {
        use std::os::unix::fs::MetadataExt;
        let path = std::fs::metadata(node).ok().map(|meta| {
            let dev = meta.rdev();
            // The kernel's split of a device number (glibc's `major` and
            // `minor`).
            let major = ((dev >> 8) & 0xfff) | ((dev >> 32) & !0xfff);
            let minor = (dev & 0xff) | ((dev >> 12) & !0xff);
            PathBuf::from(format!("/run/udev/data/c{major}:{minor}"))
        });
        let mut record = Self {
            path,
            stamp: None,
            first: false,
        };
        record.read();
        record
    }

    fn read(&mut self) {
        let Some(path) = &self.path else {
            self.first = true;
            return;
        };
        self.stamp = stamp(path);
        let text = std::fs::read_to_string(path).ok();
        self.first = seat_in_record(text.as_deref()) == FIRST_SEAT;
    }

    /// Whether the card is on the first seat now: read again only when
    /// the record changed.
    fn first(&mut self) -> bool {
        if let Some(path) = &self.path
            && stamp(path) != self.stamp
        {
            self.read();
        }
        self.first
    }
}

/// The names connectors go by, in the kernel's order.
const CONNECTOR_TYPES: [&str; 22] = [
    "Unknown",
    "VGA",
    "DVI-I",
    "DVI-D",
    "DVI-A",
    "Composite",
    "SVIDEO",
    "LVDS",
    "Component",
    "DIN",
    "DP",
    "HDMI-A",
    "HDMI-B",
    "TV",
    "eDP",
    "Virtual",
    "DSI",
    "DPI",
    "Writeback",
    "SPI",
    "USB",
    "Unknown",
];

impl Card {
    /// Every display card of the first seat that can be opened. A card
    /// the device manager gives another seat is never opened: its screen
    /// is whoever sits there's, which the login manager is not asked about.
    pub fn all() -> Vec<Card> {
        let mut paths: Vec<PathBuf> = std::fs::read_dir("/dev/dri")
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("card"))
            })
            .collect();
        paths.sort();
        paths
            .into_iter()
            .filter_map(|p| {
                let mut seat = SeatRecord::of(&p);
                if !seat.first() {
                    tracing::info!("{} is on another seat, and is not read", p.display());
                    return None;
                }
                Card::open(p, seat).ok()
            })
            .collect()
    }

    /// Whether the card is still on the first seat (the device manager can
    /// move it while it is open).
    pub fn on_first_seat(&mut self) -> bool {
        self.seat.first()
    }

    fn open(path: PathBuf, seat: SeatRecord) -> io::Result<Card> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)?;
        let fd = file.as_raw_fd();
        // Opening a card that no program is drawing on makes the opener
        // the one in charge of it, and the display manager would then be
        // refused. This process never draws: let go at once. (When some
        // program already has the screen, this is refused, as it should.)
        // SAFETY: an ioctl that takes no argument.
        unsafe {
            libc::ioctl(fd, IOCTL_DROP_MASTER as _, 0);
        }
        // Planes of every kind, and the properties that say where each
        // is. A driver without them has only what `GETCRTC` gives.
        for capability in [CLIENT_CAP_UNIVERSAL_PLANES, CLIENT_CAP_ATOMIC] {
            let _ = ioctl(
                fd,
                IOCTL_SET_CLIENT_CAP,
                &mut ClientCap {
                    capability,
                    value: 1,
                },
            );
        }
        let mut name = [0u8; 64];
        let mut version = Version {
            name_len: name.len(),
            name: name.as_mut_ptr() as usize,
            ..Default::default()
        };
        ioctl(fd, IOCTL_VERSION, &mut version)?;
        let driver = String::from_utf8_lossy(&name[..version.name_len.min(name.len())])
            .trim_end_matches('\0')
            .to_owned();
        Ok(Card {
            file,
            path: path.to_string_lossy().into_owned(),
            driver,
            names: HashMap::new(),
            seat,
        })
    }

    fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    /// The numbers of a card's objects of one kind, read the way every
    /// such list is: ask how many, then ask for that many.
    fn resources(&self) -> io::Result<(Vec<u32>, Vec<u32>)> {
        let mut res = CardRes::default();
        ioctl(self.fd(), IOCTL_GETRESOURCES, &mut res)?;
        let mut crtcs = vec![0u32; res.count_crtcs.min(MOST) as usize];
        let mut connectors = vec![0u32; res.count_connectors.min(MOST) as usize];
        let mut res = CardRes {
            crtc_id_ptr: crtcs.as_mut_ptr() as u64,
            connector_id_ptr: connectors.as_mut_ptr() as u64,
            count_crtcs: crtcs.len() as u32,
            count_connectors: connectors.len() as u32,
            ..Default::default()
        };
        ioctl(self.fd(), IOCTL_GETRESOURCES, &mut res)?;
        crtcs.truncate(res.count_crtcs as usize);
        connectors.truncate(res.count_connectors as usize);
        Ok((crtcs, connectors))
    }

    /// The connector that feeds each lit screen, by the screen's number,
    /// and whether it sends the monitor HDR.
    fn connector_names(&mut self, connectors: &[u32]) -> HashMap<u32, (String, bool)> {
        let mut names = HashMap::new();
        for &id in connectors {
            // Asked for no modes: a caller that is not drawing on the
            // screen cannot make the driver probe the cable.
            let mut c = Connector {
                connector_id: id,
                ..Default::default()
            };
            if ioctl(self.fd(), IOCTL_GETCONNECTOR, &mut c).is_err()
                || c.connection != CONNECTED
                || c.encoder_id == 0
            {
                continue;
            }
            let mut e = Encoder {
                encoder_id: c.encoder_id,
                ..Default::default()
            };
            if ioctl(self.fd(), IOCTL_GETENCODER, &mut e).is_err() || e.crtc_id == 0 {
                continue;
            }
            let kind = CONNECTOR_TYPES
                .get(c.connector_type as usize)
                .copied()
                .unwrap_or("Unknown");
            if names.contains_key(&e.crtc_id) {
                continue;
            }
            let hdr = self
                .properties(id, OBJECT_CONNECTOR)
                .get("HDR_OUTPUT_METADATA")
                .is_some_and(|&blob| blob != 0);
            names.insert(e.crtc_id, (format!("{kind}-{}", c.connector_type_id), hdr));
        }
        names
    }

    fn property_name(&mut self, id: u32) -> Option<&str> {
        if !self.names.contains_key(&id) {
            let mut p = GetProperty {
                prop_id: id,
                ..Default::default()
            };
            ioctl(self.fd(), IOCTL_GETPROPERTY, &mut p).ok()?;
            let end = p.name.iter().position(|&b| b == 0).unwrap_or(p.name.len());
            self.names
                .insert(id, String::from_utf8_lossy(&p.name[..end]).into_owned());
        }
        self.names.get(&id).map(String::as_str)
    }

    /// A plane's properties, by name.
    fn plane_properties(&mut self, plane: u32) -> HashMap<String, u64> {
        self.properties(plane, OBJECT_PLANE)
    }

    /// An object's properties, by name.
    fn properties(&mut self, object: u32, kind: u32) -> HashMap<String, u64> {
        let mut found = HashMap::new();
        let mut ask = ObjProperties {
            obj_id: object,
            obj_type: kind,
            ..Default::default()
        };
        if ioctl(self.fd(), IOCTL_OBJ_GETPROPERTIES, &mut ask).is_err() {
            return found;
        }
        let count = ask.count_props.min(MOST) as usize;
        let (mut ids, mut values) = (vec![0u32; count], vec![0u64; count]);
        let mut ask = ObjProperties {
            props_ptr: ids.as_mut_ptr() as u64,
            prop_values_ptr: values.as_mut_ptr() as u64,
            count_props: count as u32,
            obj_id: object,
            obj_type: kind,
        };
        if ioctl(self.fd(), IOCTL_OBJ_GETPROPERTIES, &mut ask).is_err() {
            return found;
        }
        for i in 0..(ask.count_props as usize).min(count) {
            if let Some(name) = self.property_name(ids[i]) {
                found.insert(name.to_owned(), values[i]);
            }
        }
        found
    }

    /// The lit screens of this card and what each shows. With `files`,
    /// each framebuffer's memory is added to `out` as a file opened to
    /// read; without, only the numbers, which is all a caller needs to
    /// see that a screen flipped. `skip` is asked of each plane's screen
    /// and framebuffer before it is read, and one it names is left out,
    /// unread.
    pub fn screens(
        &mut self,
        files: bool,
        out: &mut Vec<OwnedFd>,
        skip: &mut dyn FnMut(u32, u32, Kind) -> bool,
    ) -> io::Result<Vec<Screen>> {
        let (crtcs, connectors) = self.resources()?;
        let names = self.connector_names(&connectors);
        let mut screens: Vec<Screen> = Vec::new();
        for &id in &crtcs {
            let mut crtc = Crtc {
                crtc_id: id,
                ..Default::default()
            };
            if ioctl(self.fd(), IOCTL_GETCRTC, &mut crtc).is_err() || crtc.mode_valid == 0 {
                continue;
            }
            screens.push(Screen {
                card: self.path.clone(),
                driver: self.driver.clone(),
                crtc: id,
                name: names
                    .get(&id)
                    .map(|(name, _)| name.clone())
                    .unwrap_or_else(|| format!("Screen-{id}")),
                width: crtc.mode.hdisplay as u32,
                height: crtc.mode.vdisplay as u32,
                planes: Vec::new(),
                hdr: names.get(&id).is_some_and(|(_, hdr)| *hdr),
            });
        }
        let mut res = PlaneRes::default();
        ioctl(self.fd(), IOCTL_GETPLANERESOURCES, &mut res)?;
        let mut planes = vec![0u32; res.count_planes.min(MOST) as usize];
        let mut res = PlaneRes {
            plane_id_ptr: planes.as_mut_ptr() as u64,
            count_planes: planes.len() as u32,
        };
        ioctl(self.fd(), IOCTL_GETPLANERESOURCES, &mut res)?;
        planes.truncate(res.count_planes as usize);
        for plane_id in planes {
            let mut plane = GetPlane {
                plane_id,
                ..Default::default()
            };
            if ioctl(self.fd(), IOCTL_GETPLANE, &mut plane).is_err()
                || plane.crtc_id == 0
                || plane.fb_id == 0
            {
                continue;
            }
            let Some(screen) = screens.iter_mut().find(|s| s.crtc == plane.crtc_id) else {
                continue;
            };
            let props = self.plane_properties(plane_id);
            let kind = match props.get("type").copied() {
                Some(PLANE_TYPE_PRIMARY) => Kind::Picture,
                Some(PLANE_TYPE_CURSOR) => Kind::Pointer,
                // An overlay (a video shown under or over the desktop) is
                // not read.
                _ => continue,
            };
            if skip(plane.crtc_id, plane.fb_id, kind) {
                continue;
            }
            let mut fb = FbCmd2 {
                fb_id: plane.fb_id,
                ..Default::default()
            };
            if ioctl(self.fd(), IOCTL_GETFB2, &mut fb).is_err() {
                continue;
            }
            // The kernel gave this process a handle to each of the
            // framebuffer's buffers. Each distinct one is turned into a
            // file opened to read, and every handle is closed, so nothing
            // is left behind however often this runs.
            let mut layers = Vec::new();
            let mut exported: [(u32, Option<usize>); 4] = [(0, None); 4];
            for i in 0..4 {
                let handle = fb.handles[i];
                if handle == 0 {
                    continue;
                }
                let known = exported[..i].iter().find(|(h, _)| *h == handle).copied();
                let file = match known {
                    Some((_, file)) => file,
                    None if files => {
                        let mut prime = PrimeHandle {
                            handle,
                            // Close on exec, and to read only.
                            flags: libc::O_CLOEXEC as u32,
                            fd: -1,
                        };
                        match ioctl(self.fd(), IOCTL_PRIME_HANDLE_TO_FD, &mut prime) {
                            Ok(()) if prime.fd >= 0 => {
                                // SAFETY: the kernel returned a new
                                // descriptor that this process owns.
                                out.push(unsafe { OwnedFd::from_raw_fd(prime.fd) });
                                Some(out.len() - 1)
                            }
                            _ => None,
                        }
                    }
                    None => None,
                };
                if known.is_none() {
                    let _ = ioctl(self.fd(), IOCTL_GEM_CLOSE, &mut GemClose { handle, pad: 0 });
                }
                exported[i] = (handle, file);
                layers.push(Layer {
                    file,
                    offset: fb.offsets[i],
                    pitch: fb.pitches[i],
                });
            }
            let get = |name: &str| props.get(name).copied();
            let (width, height) = (
                get("CRTC_W").map_or(fb.width, |v| v as u32),
                get("CRTC_H").map_or(fb.height, |v| v as u32),
            );
            screen.planes.push(Plane {
                kind,
                fb: Framebuffer {
                    id: fb.fb_id,
                    width: fb.width,
                    height: fb.height,
                    format: fb.pixel_format,
                    modifier: (fb.flags & FB_MODIFIERS != 0).then_some(fb.modifier[0]),
                    layers,
                },
                x: get("CRTC_X").map_or(0, |v| v as i64 as i32),
                y: get("CRTC_Y").map_or(0, |v| v as i64 as i32),
                width,
                height,
                // Source rectangles are 16.16 fixed point.
                src: (
                    get("SRC_X").map_or(0, |v| (v >> 16) as u32),
                    get("SRC_Y").map_or(0, |v| (v >> 16) as u32),
                    get("SRC_W").map_or(fb.width, |v| (v >> 16) as u32),
                    get("SRC_H").map_or(fb.height, |v| (v >> 16) as u32),
                ),
                hotspot: match (get("HOTSPOT_X"), get("HOTSPOT_Y")) {
                    (Some(x), Some(y)) => Some((x as i64 as i32, y as i64 as i32)),
                    _ => None,
                },
                // DRM_MODE_ROTATE_0, _90, _180 and _270 are its low bits.
                turn: match get("rotation").unwrap_or(1) & 0xf {
                    2 => 1,
                    4 => 2,
                    8 => 3,
                    _ => 0,
                },
            });
        }
        // A screen with nothing on it (a driver that shows no planes to
        // this caller) is of no use to anyone.
        screens.retain(|s| s.planes.iter().any(|p| p.kind == Kind::Picture));
        Ok(screens)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the first seat's cards are read: a card the device manager
    /// gives another seat shows another person's screen.
    #[test]
    fn a_card_on_another_seat_is_not_the_first_seats() {
        let other = "S:dri/by-path/pci-0000:00:03.0-card\nE:ID_PATH=pci-0000:00:03.0\n\
                     E:ID_SEAT=seat1\nE:ID_FOR_SEAT=drm-pci-0000_00_03_0\nG:seat\n";
        assert_eq!(seat_in_record(Some(other)), "seat1");
        let first = "E:ID_PATH=pci-0000:00:02.0\nG:seat\nG:master-of-seat\n";
        assert_eq!(seat_in_record(Some(first)), FIRST_SEAT);
        assert_eq!(seat_in_record(Some("E:ID_SEAT=seat0\n")), FIRST_SEAT);
        assert_eq!(seat_in_record(None), FIRST_SEAT);
    }

    /// The structures are the kernel's: a size that differs from the
    /// kernel's would make an ioctl number it does not know.
    #[test]
    fn the_structures_are_the_size_the_kernel_expects() {
        assert_eq!(size_of::<FbCmd2>(), 104);
        assert_eq!(size_of::<ModeInfo>(), 68);
        assert_eq!(size_of::<Crtc>(), 104);
        assert_eq!(size_of::<Connector>(), 80);
        assert_eq!(size_of::<GetPlane>(), 32);
        assert_eq!(size_of::<GetProperty>(), 64);
        assert_eq!(size_of::<CardRes>(), 64);
        assert_eq!(size_of::<ObjProperties>(), 32);
        assert_eq!(IOCTL_GETFB2, 0xC068_64CE);
        assert_eq!(IOCTL_PRIME_HANDLE_TO_FD, 0xC00C_642D);
    }
}
