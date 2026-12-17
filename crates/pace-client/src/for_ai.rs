//! Copy for AI in a session and a flow: what the app knows, gathered into
//! a [`Report`], whose every word is `pace_cli::for_ai`'s. The apps draw
//! one Copy button with [`for_ai_words`]'s label and copy the text as it
//! is.

use crate::{
    flow::{Effect, Out, Steps, Tone},
    native::HostCheck,
    net,
    permissions::Measured,
    records::EndKind,
    session::Session,
};
use pace_cli::for_ai::{self, Doing, End, Finding, Path, Report, Stream, Trouble};
use pace_network::lock::Locked;
use std::sync::atomic::Ordering;

/// The words of the button that copies a problem for an assistant.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ForAiWords {
    /// "Copy for AI".
    pub label: String,
    /// What it says for a moment once pressed.
    pub copied: String,
}

/// The words of the button that copies a problem for an assistant.
#[uniffi::export]
pub fn for_ai_words() -> ForAiWords {
    ForAiWords {
        label: for_ai::LABEL.to_owned(),
        copied: for_ai::COPIED.to_owned(),
    }
}

/// What an ending of this kind is about, where nothing closer is known.
pub(crate) fn trouble_of(kind: &EndKind) -> Trouble {
    match kind {
        EndKind::Closed | EndKind::Full { .. } | EndKind::TakenOver { .. } => Trouble::Chosen,
        EndKind::NotInFleet => Trouble::NotAdmitted,
        EndKind::Unreachable => Trouble::NoAnswer,
        EndKind::Refused => Trouble::Refused,
        EndKind::Lost => Trouble::Lost,
        EndKind::Other => Trouble::Unknown,
    }
}

/// What is known of the session `shared` belongs to, a guest's or not.
pub(crate) fn session(shared: &net::Shared, guest: bool, trouble: Option<Trouble>) -> Report {
    let codec = shared.codec_label.locked().clone();
    // A codec is named once the computer has let this device in.
    let opened = !codec.is_empty();
    let doing = match (guest, opened) {
        (false, false) => Doing::Opening,
        (false, true) => Doing::Using,
        (true, false) => Doing::Joining,
        (true, true) => Doing::Visiting,
    };
    let rate = shared.host.locked().rate;
    let stream = opened.then(|| {
        let mut s = Stream::of(&codec, &shared.encoder.locked());
        s.hardware = *shared.decodes_hw.locked();
        s.size = *shared.stream_size.locked();
        s.fps = shared.agreed_fps.load(Ordering::Relaxed);
        s.round_trip_ms = shared.rtt_us.load(Ordering::Relaxed) as f64 / 1000.0;
        s.frames_lost = shared.frames_given_up.load(Ordering::Relaxed);
        if let Some(rate) = rate {
            s.loss_percent = rate.loss_percent.into();
            s.queue_ms = rate.queue_ms.into();
            s.reduced_for_network = rate.reduced && !rate.decoder && !rate.encoder;
            s.reduced_for_decoder = rate.reduced && rate.decoder;
            s.reduced_for_encoder = rate.reduced && rate.encoder;
        }
        s
    });
    Report {
        there: Some(End::there(
            &shared.host_os.locked(),
            shared.host_version.locked().as_deref(),
        )),
        path: Path::of_label(&shared.path_label.locked()),
        stream,
        ..Report::new(doing, trouble)
    }
}

/// What to copy for a session that ended over `trouble`: nothing when
/// someone chose to end it.
pub(crate) fn ended(shared: &net::Shared, guest: bool, trouble: Trouble) -> Option<String> {
    trouble
        .is_one()
        .then(|| session(shared, guest, Some(trouble)).text())
}

/// A permission that is off, as a finding.
pub(crate) fn permission(m: &Measured) -> Option<Finding> {
    use crate::permissions::{Found, Holder};
    let words = match (m.found, m.holder) {
        (Found::Missing, Holder::SystemService) => {
            "The system hasn't allowed this for Pace Remote's system service. The person at the \
             computer turns it on."
        }
        (Found::Missing, _) => {
            "The system hasn't allowed Pace Remote this. The person at the device turns it on."
        }
        (Found::NotCounted, _) => {
            "It shows as allowed, for a copy of Pace Remote that an update replaced, so it doesn't \
             count. The person removes it from the list and adds it again."
        }
        _ => return None,
    };
    Some(Finding::permission(
        crate::permissions::name(m.grant),
        words,
    ))
}

/// The id of Copy for AI in a flow.
pub(crate) const PRESS: &str = "copy-for-ai";

/// A flow's Copy for AI was pressed: the text goes on the clipboard, and a
/// notice says what is in it.
pub(crate) fn copy<S: Steps>(report: &Report, out: &mut Out<S>) {
    out.effect(Effect::Copy {
        text: report.text(),
    });
    out.effect(Effect::Notice {
        notice: crate::kit::notice(
            Tone::Good,
            "Copied for AI".into(),
            "Paste it into any AI assistant or a bug report. It leaves out names, addresses and \
             keys."
                .into(),
        ),
    });
}

/// This computer, as its checks and its permissions stand; `None` when
/// nothing is wrong with it.
pub(crate) fn this_computer(
    checks: Option<&Result<Vec<HostCheck>, String>>,
    measured: &[Measured],
) -> Option<Report> {
    let permissions: Vec<Finding> = measured.iter().filter_map(permission).collect();
    let (trouble, mut findings) = match checks {
        Some(Err(_)) => (Some(Trouble::CannotCheck), Vec::new()),
        Some(Ok(checks)) => (
            None,
            checks
                .iter()
                // A permission is said once, as its own program found it.
                .filter(|c| {
                    !c.ok
                        && (permissions.is_empty()
                            || !crate::flows::share::is_permission_check(&c.name))
                })
                .filter_map(|c| Finding::of(&c.name, &c.detail, c.required))
                .collect(),
        ),
        None => (None, Vec::new()),
    };
    findings.extend(permissions);
    (trouble.is_some() || !findings.is_empty()).then(|| Report {
        findings: trouble.is_none().then_some(findings),
        ..Report::new(Doing::Sharing, trouble)
    })
}

/// The permissions that are off on this device; `None` when none is.
pub(crate) fn permissions(measured: &[Measured]) -> Option<Report> {
    let findings: Vec<Finding> = measured.iter().filter_map(permission).collect();
    (!findings.is_empty()).then(|| Report {
        findings: Some(findings),
        ..Report::new(Doing::Permissions, None)
    })
}

#[uniffi::export]
impl Session {
    /// How this session is going, to paste into an assistant or a bug
    /// report: Copy for AI under Statistics. No names or addresses.
    pub fn for_ai(&self) -> String {
        self.report(None).text()
    }
}

impl Session {
    /// The report of this session as it goes now.
    pub(crate) fn report(&self, trouble: Option<Trouble>) -> Report {
        let guest = self.shared.seat.locked().is_some();
        let mut report = session(&self.shared, guest, trouble);
        if let Some(stream) = &mut report.stream {
            let mut meter = self.meter.locked();
            let (fps, kbps) = meter.rates();
            stream.fps_now = Some(fps);
            stream.kbps = kbps;
            stream.delay_ms = meter.delay_ms(std::time::Instant::now());
            stream.silent_ms = crate::reconnecting::silent_for(&self.shared).as_millis() as u64;
        }
        report
    }
}
