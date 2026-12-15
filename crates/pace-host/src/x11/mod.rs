//! The X11 host: the screen captured through MIT-SHM (`capture`), input
//! injected through XTEST (`inject`), and the pointer's shape read through
//! XFIXES (`cursor`). `crate::linux` chooses between this and Wayland at
//! run time.

pub mod capture;
pub mod cursor;
pub mod inject;
