//! A named pipe for one account: only it may open the pipe, and each end
//! can check who made or opened it.

use std::{io, os::windows::io::AsRawHandle, path::Path};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        },
    },
    core::PCWSTR,
};

/// `SECURITY_IDENTIFICATION`: the pipe's server may learn who this caller
/// is and nothing more; it cannot act as the caller.
pub(crate) const IDENTIFY_ONLY: u32 = 0x0001_0000;

/// An access list of one entry: everything, for `sid` alone, who also owns
/// the pipe. Not inherited from anywhere, so nobody the default list would
/// let in (the system account, administrators, readers) is.
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Descriptor {
    fn only(sid: &str) -> io::Result<Self> {
        let sddl: Vec<u16> = format!("O:{sid}D:P(A;;GA;;;{sid})")
            .encode_utf16()
            .chain([0])
            .collect();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        // SAFETY: a NUL-terminated string and an out-pointer to a local;
        // the descriptor is freed in `drop`.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
        }
        .map_err(io::Error::other)?;
        Ok(Self(sd))
    }
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: allocated by the conversion above, freed once.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0.0)));
        }
    }
}

/// One instance of the pipe at `place`, open to the account `own` alone.
/// `first` refuses a name something else already holds.
pub(crate) fn instance(place: &Path, own: &str, first: bool) -> io::Result<NamedPipeServer> {
    let descriptor = Descriptor::only(own)?;
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0.0,
        bInheritHandle: false.into(),
    };
    // SAFETY: the attributes and the descriptor they point to live until
    // the pipe is made, which copies them.
    unsafe {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(
                place,
                (&raw mut attributes).cast::<std::ffi::c_void>(),
            )
    }
}

/// Whether the pipe's client runs as `own`. Asked after a read from it.
pub(crate) fn client_is(pipe: &NamedPipeServer, own: &str) -> bool {
    pace_network::pipe_client_sid(pipe.as_raw_handle()).is_ok_and(|sid| sid == own)
}

fn is_owned_by(pipe: &NamedPipeClient, own: &str) -> bool {
    pace_network::object_owner_sid(pipe.as_raw_handle()).is_ok_and(|sid| sid == own)
}

/// Whether a pipe this account made answers at `place`. Opened so that
/// whatever is there can learn who asked and cannot act as them.
pub(crate) fn is_own(place: &Path) -> bool {
    let Ok(own) = pace_network::current_user_sid() else {
        return false;
    };
    ClientOptions::new()
        .security_qos_flags(IDENTIFY_ONLY)
        .open(place)
        .is_ok_and(|pipe| is_owned_by(&pipe, &own))
}
