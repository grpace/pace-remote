//! Whether the compositor's outputs are lit, and lighting them: through
//! KWin's private protocol on KDE Plasma, and `wlr-output-power-management`
//! on Sway, Hyprland, labwc, niri and others. GNOME has neither, and says
//! it on the session bus (`crate::awake`).

use super::kwin::protocol::{
    org_kde_kwin_dpms::{self as kwin_power, OrgKdeKwinDpms as KwinPower},
    org_kde_kwin_dpms_manager::OrgKdeKwinDpmsManager as KwinManager,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_output, wl_registry},
};
use wayland_protocols_wlr::output_power_management::v1::client::{
    zwlr_output_power_manager_v1::ZwlrOutputPowerManagerV1 as WlrManager,
    zwlr_output_power_v1::{self as wlr_power, ZwlrOutputPowerV1 as WlrPower},
};

/// `org_kde_kwin_dpms`'s mode of an output that is lit.
const KWIN_ON: u32 = 0;

enum Output {
    Kwin(KwinPower),
    Wlr(WlrPower),
}

/// Whether each output is lit, as the compositor said; `None` until it has.
#[derive(Default)]
struct State {
    lit: Vec<Option<bool>>,
}

/// The compositor's outputs, for one look or one change.
pub struct Outputs {
    outputs: Vec<Output>,
    state: State,
    queue: EventQueue<State>,
}

impl Outputs {
    /// Connects and asks. `None` where the compositor offers neither way,
    /// or has no output.
    pub fn read() -> Option<Self> {
        let conn = Connection::connect_to_env().ok()?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn).ok()?;
        let qh = queue.handle();
        let kwin: Option<KwinManager> = globals.bind(&qh, 1..=1, ()).ok();
        let wlr: Option<WlrManager> = match kwin {
            Some(_) => None,
            None => globals.bind(&qh, 1..=1, ()).ok(),
        };
        let mut outputs = Vec::new();
        for global in globals.contents().clone_list() {
            if global.interface != "wl_output" {
                continue;
            }
            let output: wl_output::WlOutput = globals.registry().bind(global.name, 1, &qh, ());
            let at = outputs.len();
            outputs.push(match (&kwin, &wlr) {
                (Some(manager), _) => Output::Kwin(manager.get(&output, &qh, at)),
                (None, Some(manager)) => Output::Wlr(manager.get_output_power(&output, &qh, at)),
                (None, None) => return None,
            });
        }
        let mut state = State {
            lit: vec![None; outputs.len()],
        };
        queue.roundtrip(&mut state).ok()?;
        (!outputs.is_empty()).then_some(Self {
            outputs,
            state,
            queue,
        })
    }

    /// Whether every output is off: one that is lit means nobody let the
    /// computer fall asleep, and the others are off on purpose.
    pub fn all_off(&self) -> bool {
        self.state.lit.iter().all(|lit| *lit == Some(false))
    }

    /// Lights every output.
    pub fn light(&mut self) {
        for output in &self.outputs {
            match output {
                Output::Kwin(power) => power.set(KWIN_ON),
                Output::Wlr(power) => power.set_mode(wlr_power::Mode::On),
            }
        }
        let _ = self.queue.roundtrip(&mut self.state);
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<KwinPower, usize> for State {
    fn event(
        state: &mut Self,
        _: &KwinPower,
        event: kwin_power::Event,
        at: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let kwin_power::Event::Mode { mode } = event {
            state.lit[*at] = Some(mode == KWIN_ON);
        }
    }
}

impl Dispatch<WlrPower, usize> for State {
    fn event(
        state: &mut Self,
        _: &WlrPower,
        event: wlr_power::Event,
        at: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wlr_power::Event::Mode {
            mode: WEnum::Value(mode),
        } = event
        {
            state.lit[*at] = Some(mode == wlr_power::Mode::On);
        }
    }
}

delegate_noop!(State: ignore wl_output::WlOutput);
delegate_noop!(State: KwinManager);
delegate_noop!(State: WlrManager);
