//! Waking the computer from its session: Wake on the panel of a session
//! that couldn't reach it, and on the banner of one that is reconnecting.
//! The wake is `pace_cli::wake`'s, as the Wake flow's is; what it asked
//! and how it ended come back as the session's own words.

use crate::{
    EndKind, Seat,
    net::{Ending, Step},
};
use pace_cli::{
    for_ai::Trouble,
    wake::{DEFAULT_WAIT, Woke},
};
use std::sync::Arc;

/// Wakes the computer the roster calls `member` (`name` in words), saying
/// what was asked (`asked`), and returns once it answers. The ending when
/// it didn't, or couldn't be asked to.
pub(crate) async fn wake(
    seat: &Arc<dyn Seat>,
    member: &str,
    name: &str,
    asked: impl FnOnce(String) + Send,
) -> Result<(), Ending> {
    let Some(waker) = seat.waker() else {
        return Err(Ending::other("This device can't wake computers.")
            .titled(format!("Couldn't wake {name}"))
            .about(Trouble::CannotWake));
    };
    let woke = pace_cli::wake::wake(&waker.paths, member, waker.resolver, DEFAULT_WAIT, |news| {
        asked(news.sentence())
    })
    .await;
    match woke {
        Ok(Woke::AlreadyAwake | Woke::Answered(_)) => Ok(()),
        Ok(Woke::NoAnswer(waited)) => Err(Ending::new(
            EndKind::Unreachable,
            pace_cli::wake::no_answer_words(waited),
            false,
        )
        .titled(format!("{name} didn't wake"))
        .offering(Step::TryAgain)
        .about(Trouble::DidNotWake)),
        Err(e) => Err(
            Ending::other(pace_protocol::text::sentence(&format!("{e:#}")))
                .titled(format!("Couldn't wake {name}"))
                .about(Trouble::CannotWake),
        ),
    }
}
