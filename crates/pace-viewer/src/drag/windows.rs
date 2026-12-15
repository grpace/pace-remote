//! A drag source on Windows: OLE's `DoDragDrop`, on a thread of its own so
//! the window goes on drawing, with its input joined to the window's so it
//! can take over the mouse the window holds. It offers the files as
//! `CF_HDROP`, the list every program that takes dropped files reads.
//!
//! When the button comes up before the files are here, the drop waits in
//! `QueryContinueDrag`, on this thread: the program under the pointer is
//! not left waiting inside its own `Drop`.

use super::{Ended, FETCH_LIMIT, Fetch, finish};
use std::{
    os::windows::ffi::OsStrExt,
    path::PathBuf,
    sync::{Arc, mpsc},
};
use windows::{
    Win32::{
        Foundation::{
            DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS,
            DV_E_FORMATETC, E_NOTIMPL, GlobalFree, HGLOBAL, HWND, OLE_E_ADVISENOTSUPPORTED, S_OK,
        },
        System::{
            Com::{
                DATADIR_GET, DVASPECT_CONTENT, FORMATETC, IAdviseSink, IDataObject,
                IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA, STGMEDIUM, STGMEDIUM_0,
                TYMED_HGLOBAL,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::{
                CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, DoDragDrop, IDropSource,
                IDropSource_Impl, OleInitialize, OleUninitialize,
            },
            SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS},
            Threading::{AttachThreadInput, GetCurrentThreadId},
        },
        UI::{
            Shell::{DROPFILES, SHCreateStdEnumFmtEtc},
            WindowsAndMessaging::GetWindowThreadProcessId,
        },
    },
    core::{BOOL, HRESULT, Ref, implement},
};

fn hdrop_format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

/// The list of files as `CF_HDROP` holds it: a header, then each path in
/// UTF-16 with its NUL, and one NUL more.
fn hdrop_bytes(paths: &[PathBuf]) -> Vec<u8> {
    let header = size_of::<DROPFILES>();
    let mut out = vec![0u8; header];
    out[..4].copy_from_slice(&(header as u32).to_le_bytes());
    // `fWide`, the header's last four bytes: the paths are UTF-16.
    out[header - 4..].copy_from_slice(&1u32.to_le_bytes());
    for path in paths {
        for unit in path.as_os_str().encode_wide().chain([0]) {
            out.extend_from_slice(&unit.to_le_bytes());
        }
    }
    out.extend_from_slice(&[0, 0]);
    out
}

#[implement(IDataObject)]
struct Data(Arc<Fetch>);

impl IDataObject_Impl for Data_Impl {
    fn GetData(&self, format: *const FORMATETC) -> windows::core::Result<STGMEDIUM> {
        // SAFETY: OLE passes a valid format for the call.
        let format = unsafe { &*format };
        if format.cfFormat != CF_HDROP.0 || format.tymed & TYMED_HGLOBAL.0 as u32 == 0 {
            return Err(DV_E_FORMATETC.into());
        }
        let paths = self
            .0
            .wait(FETCH_LIMIT)
            .map_err(|_| windows::core::Error::from(DV_E_FORMATETC))?;
        let bytes = hdrop_bytes(&paths);
        // SAFETY: fresh movable memory of this size, filled while locked,
        // and handed to the caller, who frees it (no release object).
        unsafe {
            let global: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
            let at = GlobalLock(global);
            if at.is_null() {
                let _ = GlobalFree(Some(global));
                return Err(DV_E_FORMATETC.into());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), at.cast::<u8>(), bytes.len());
            let _ = GlobalUnlock(global);
            Ok(STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: STGMEDIUM_0 { hGlobal: global },
                pUnkForRelease: std::mem::ManuallyDrop::new(None),
            })
        }
    }

    fn GetDataHere(
        &self,
        _format: *const FORMATETC,
        _medium: *mut STGMEDIUM,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn QueryGetData(&self, format: *const FORMATETC) -> HRESULT {
        // SAFETY: OLE passes a valid format for the call.
        let format = unsafe { &*format };
        if format.cfFormat == CF_HDROP.0 && format.tymed & TYMED_HGLOBAL.0 as u32 != 0 {
            S_OK
        } else {
            DV_E_FORMATETC
        }
    }

    fn GetCanonicalFormatEtc(&self, _format: *const FORMATETC, out: *mut FORMATETC) -> HRESULT {
        // SAFETY: OLE passes a writable format, or none.
        if let Some(out) = unsafe { out.as_mut() } {
            out.ptd = std::ptr::null_mut();
        }
        DATA_S_SAMEFORMATETC
    }

    fn SetData(
        &self,
        _format: *const FORMATETC,
        _medium: *const STGMEDIUM,
        _release: BOOL,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn EnumFormatEtc(&self, direction: u32) -> windows::core::Result<IEnumFORMATETC> {
        if direction != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        // SAFETY: one valid format, which the call copies.
        unsafe { SHCreateStdEnumFmtEtc(&[hdrop_format()]) }
    }

    fn DAdvise(
        &self,
        _format: *const FORMATETC,
        _flags: u32,
        _sink: Ref<IAdviseSink>,
    ) -> windows::core::Result<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn DUnadvise(&self, _connection: u32) -> windows::core::Result<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn EnumDAdvise(&self) -> windows::core::Result<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

#[implement(IDropSource)]
struct Source(Arc<Fetch>);

impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            return DRAGDROP_S_CANCEL;
        }
        if keys.0 & MK_LBUTTON.0 != 0 {
            return S_OK;
        }
        // Let go: the drop waits here for the files.
        match self.0.wait(FETCH_LIMIT) {
            Ok(_) => DRAGDROP_S_DROP,
            Err(_) => DRAGDROP_S_CANCEL,
        }
    }

    fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Starts the drag from the window `window`, on a thread of its own.
pub fn begin(window: isize, fetch: Arc<Fetch>, tell: mpsc::Sender<Ended>) -> Result<(), String> {
    std::thread::Builder::new()
        .name("drag-source".into())
        .spawn(move || {
            let ended = run(window, &fetch);
            let _ = tell.send(ended);
        })
        .map_err(|e| format!("couldn't start the drag: {e}"))?;
    Ok(())
}

fn run(window: isize, fetch: &Arc<Fetch>) -> Ended {
    // SAFETY: OLE is started and ended on this thread. The handle is the
    // live window this drag started from; joining the two threads' input
    // lets `DoDragDrop` take the mouse capture that window holds, and it
    // is undone before the thread ends. The objects stay alive through the
    // call.
    unsafe {
        if let Err(e) = OleInitialize(None) {
            fetch.cancel();
            return Ended::Failed(format!("couldn't start OLE: {e}"));
        }
        let here = GetCurrentThreadId();
        let there = GetWindowThreadProcessId(HWND(window as *mut _), None);
        let joined = there != 0 && AttachThreadInput(here, there, true).as_bool();
        let data: IDataObject = Data(fetch.clone()).into();
        let source: IDropSource = Source(fetch.clone()).into();
        let mut effect = DROPEFFECT_NONE;
        let result = DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut effect);
        if joined {
            let _ = AttachThreadInput(here, there, false);
        }
        drop((data, source));
        OleUninitialize();
        let delivered = result == DRAGDROP_S_DROP && effect != DROPEFFECT_NONE;
        if result.is_err() {
            fetch.cancel();
            return Ended::Failed(format!("Windows ended the drag: {result:?}"));
        }
        // A failed fetch was said to the drop as a cancel.
        if let Some(why) = fetch.failure() {
            fetch.cancel();
            return Ended::Failed(why);
        }
        finish(fetch, delivered)
    }
}
