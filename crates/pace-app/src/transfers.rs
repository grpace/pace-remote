//! Downloads and uploads between this device and a computer's files: the
//! engine is `pace_ssh::transfers`, which the phone runs too; the drawer
//! reaches each computer through [`crate::shell::Reach`].

pub use pace_ssh::transfers::*;
