//! A clipboard board on a thread of its own, for a viewer: what it claims
//! is served there, so a paste that waits for the network never holds the
//! window's thread.

use crate::{Board, Claimer, Promised};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

enum Cmd {
    Claim(Arc<Promised>),
    Release(Arc<Promised>),
    Drop,
}

/// A thread holding this machine's clipboard for a viewer's claims.
pub struct Owner {
    cmds: mpsc::Sender<Cmd>,
    /// Whether the clipboard holds this owner's claim. Set before the
    /// claim is made, so the change it causes is never taken for a copy.
    holding: Arc<AtomicBool>,
}

impl Owner {
    /// Starts the thread, with the board `make` opens there. `None` when
    /// it cannot be opened: the viewer then fetches what is copied at once.
    pub fn start<B: Board + 'static>(
        make: impl FnOnce() -> anyhow::Result<B> + Send + 'static,
    ) -> Option<Self> {
        let (cmds, queue) = mpsc::channel();
        let (ready_tx, ready) = mpsc::channel();
        let holding = Arc::new(AtomicBool::new(false));
        let flag = holding.clone();
        std::thread::Builder::new()
            .name("clipboard-claim".into())
            .spawn(move || {
                let board = match make() {
                    Ok(board) => {
                        let _ = ready_tx.send(true);
                        board
                    }
                    Err(e) => {
                        tracing::info!("this viewer fetches copies at once: {e:#}");
                        let _ = ready_tx.send(false);
                        return;
                    }
                };
                if let Err(e) = serve(board, &queue, &flag) {
                    tracing::warn!("the clipboard's claim stopped: {e:#}");
                }
                flag.store(false, Ordering::Relaxed);
            })
            .ok()?;
        ready
            .recv_timeout(Duration::from_secs(2))
            .ok()?
            .then_some(Self { cmds, holding })
    }

    /// Whether the clipboard still holds what this owner claimed.
    pub fn holds(&self) -> bool {
        self.holding.load(Ordering::Relaxed)
    }

    /// Lets go of whatever this owner claimed.
    pub fn drop_claim(&self) {
        let _ = self.cmds.send(Cmd::Drop);
    }
}

impl Claimer for Owner {
    fn claim(&self, promised: Arc<Promised>) -> bool {
        self.holding.store(true, Ordering::Relaxed);
        let sent = self.cmds.send(Cmd::Claim(promised)).is_ok();
        if !sent {
            self.holding.store(false, Ordering::Relaxed);
        }
        sent
    }

    fn release(&self, promised: &Arc<Promised>) {
        let _ = self.cmds.send(Cmd::Release(promised.clone()));
    }
}

fn serve(
    mut board: impl Board,
    queue: &mpsc::Receiver<Cmd>,
    holding: &AtomicBool,
) -> anyhow::Result<()> {
    let mut claim: Option<Arc<Promised>> = None;
    loop {
        loop {
            match queue.try_recv() {
                Ok(Cmd::Claim(promised)) => match board.claim(promised.clone()) {
                    Ok(()) => claim = Some(promised),
                    Err(e) => {
                        tracing::warn!("could not claim the clipboard: {e:#}");
                        claim = None;
                        holding.store(false, Ordering::Relaxed);
                    }
                },
                Ok(Cmd::Release(promised)) => {
                    if claim.as_ref().is_some_and(|c| Arc::ptr_eq(c, &promised)) {
                        claim = None;
                        let _ = board.release(&promised);
                        holding.store(false, Ordering::Relaxed);
                    }
                }
                Ok(Cmd::Drop) => {
                    if let Some(promised) = claim.take() {
                        let _ = board.release(&promised);
                    }
                    holding.store(false, Ordering::Relaxed);
                }
                Err(mpsc::TryRecvError::Empty) => break,
                // The viewer is gone, and what it promised with it.
                Err(mpsc::TryRecvError::Disconnected) => {
                    if let Some(promised) = claim.take() {
                        let _ = board.release(&promised);
                    }
                    return Ok(());
                }
            }
        }
        board.wait_for_change(Duration::from_millis(50))?;
        if claim.as_ref().is_some_and(|p| !board.holds(p)) {
            claim = None;
            holding.store(false, Ordering::Relaxed);
        }
    }
}
