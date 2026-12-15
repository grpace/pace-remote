//! This computer, as the flows see it (`pace_client::native`): where its
//! keys and fleet are, how it reaches the others, and its host program.
//!
//! The flows a person walks (creating a fleet, adding a machine, This
//! Computer's Share switch) are in `pace-client`, shared with the phone
//! and tablet apps. What they need of a desktop is here: the places the
//! `pace` command uses, Tailscale as this app last saw it, and
//! `pace-host` with the system's service manager (`crate::ops`).

use crate::ops::{self, Env};
use pace_client::native::{
    Desk, Host, HostChange, HostChanged, HostCheck, HostFacts, HostFailed, OwnLog, Tailnet,
};
use pace_network::lock::Locked;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

pub struct AppDesk {
    env: Env,
    tailnet: Mutex<Option<Result<Tailnet, String>>>,
    pub host: Arc<AppHost>,
}

pub struct AppHost {
    env: Env,
    rt: tokio::runtime::Handle,
    /// What the app last heard from `pace-host doctor` and `settings`.
    facts: Mutex<HostFacts>,
    /// Check Again was pressed: the app asks the host again.
    pub recheck: AtomicBool,
    /// Whether the This Computer page is currently visible and unhidden.
    pub visible: AtomicBool,
    /// The host is measuring its permissions now.
    measuring: AtomicBool,
    #[cfg(target_os = "linux")]
    launcher: Mutex<Option<Option<pace_client::native::LauncherFacts>>>,
}

impl AppDesk {
    pub fn new(env: Env, rt: tokio::runtime::Handle) -> Arc<Self> {
        Arc::new(Self {
            host: Arc::new(AppHost {
                env: env.clone(),
                rt,
                facts: Mutex::new(HostFacts::default()),
                recheck: AtomicBool::new(false),
                visible: AtomicBool::new(false),
                measuring: AtomicBool::new(false),
                #[cfg(target_os = "linux")]
                launcher: Mutex::new(None),
            }),
            env,
            tailnet: Mutex::new(None),
        })
    }

    /// Tailscale's answer, as the app's own check heard it.
    pub fn heard_tailnet(&self, devices: &Result<Vec<crate::tailnet::Device>, String>) {
        let now = match devices {
            Ok(devices) => Ok(match devices.iter().find(|d| d.me) {
                Some(me) => Tailnet {
                    name: me.short.clone(),
                    ip: pace_cli::tailnet_ip(&me.addresses),
                    key_expires: me.key_expires,
                },
                None => Tailnet {
                    name: String::new(),
                    ip: None,
                    key_expires: None,
                },
            }),
            Err(why) => Err(why.clone()),
        };
        *self.tailnet.locked() = Some(now);
    }
}

impl Desk for AppDesk {
    fn paths(&self) -> pace_cli::Paths {
        self.env.paths.clone()
    }

    fn resolver(&self) -> pace_cli::Resolver {
        self.env.resolver()
    }

    fn tailnet(&self) -> Option<Result<Tailnet, String>> {
        self.tailnet.locked().clone()
    }

    fn join_listen(&self) -> Option<std::net::SocketAddr> {
        self.env.tailnet.demo_join_listen()
    }

    fn tailnet_peers(&self) -> std::pin::Pin<Box<dyn Future<Output = Vec<String>> + Send>> {
        if !self.env.tailnet.is_demo() {
            return Box::pin(pace_cli::recovery::own_tailnet_peers());
        }
        // A stand-in fleet's tailnet: every device in the demo file is the
        // person's own.
        let tailnet = self.env.tailnet.clone();
        Box::pin(async move {
            tailnet
                .devices()
                .await
                .unwrap_or_default()
                .into_iter()
                .filter(|d| !d.me && d.online)
                .map(|d| d.short)
                .collect()
        })
    }

    fn host(&self) -> Arc<dyn Host> {
        self.host.clone()
    }

    fn shown(&self, text: &str) -> String {
        self.env.tailnet.redact(text)
    }
}

impl AppHost {
    /// The doctor's answer.
    pub fn heard_doctor(&self, result: &Result<ops::Doctor, String>) {
        self.facts.locked().checks = Some(result.clone().map(|d| {
            d.checks
                .into_iter()
                .map(|c| HostCheck {
                    name: c.name,
                    purpose: c.purpose,
                    ok: c.ok,
                    required: c.required,
                    detail: c.detail,
                    fix: c.fix,
                    action: c.action,
                    alternatives: c.alternatives,
                    removable: c.removable,
                })
                .collect()
        }));
    }

    /// What the host measured of its permissions.
    pub fn heard_permissions(&self, said: Option<Vec<pace_client::permissions::Measured>>) {
        self.measuring.store(false, Ordering::Relaxed);
        let mut facts = self.facts.locked();
        // A host that couldn't say keeps what it said last, once it has.
        if said.is_some() || facts.permissions.is_none() {
            facts.permissions = Some(said.unwrap_or_default());
        }
    }

    /// The running host's process, as its settings say.
    pub fn heard_settings(&self, result: &Result<ops::HostSettings, String>) {
        let mut facts = self.facts.locked();
        let said = result.as_ref().ok();
        facts.running = said.and_then(|s| s.running);
        facts.local_network = said.and_then(|s| s.switch("local-network"));
        facts.open_to_internet = said.and_then(|s| s.switch("open-to-internet"));
        facts.gamepads = said.and_then(|s| s.switch("gamepads"));
        facts.agent_marks = said.and_then(|s| s.switch("agent-marks"));
        facts.port = said
            .and_then(|s| s.number("port"))
            .and_then(|p| u16::try_from(p).ok());
        facts.reached = said
            .map(|s| {
                s.reached
                    .iter()
                    .map(|r| {
                        self.env
                            .tailnet
                            .redact(&format!("{} at {}", r.label, r.address))
                    })
                    .collect()
            })
            .unwrap_or_default();
    }

    /// How this copy stands with the launcher, when that needs fixing: a
    /// copy nothing installed (an AppImage, or a folder of the programs).
    /// A package did all of it already. Read once, and again after it is
    /// changed.
    #[cfg(target_os = "linux")]
    fn launcher(&self) -> Option<pace_client::native::LauncherFacts> {
        let mut kept = self.launcher.locked();
        kept.get_or_insert_with(|| {
            if matches!(pace_update::PACKAGE, Some("rpm" | "deb")) {
                return None;
            }
            let status = pace_cli::launcher::status().ok()?;
            let needs =
                status.service_lost.is_some() || status.entry.as_ref().is_none_or(|e| !e.here);
            needs.then(|| pace_client::native::LauncherFacts {
                here: status.here.display().to_string(),
                appimage: status.appimage,
                entry: status
                    .entry
                    .as_ref()
                    .map(|e| (e.file.display().to_string(), e.exists)),
                service_lost: status
                    .service_lost
                    .as_ref()
                    .map(|p| p.display().to_string()),
            })
        })
        .clone()
    }
}

impl Host for AppHost {
    fn facts(&self) -> HostFacts {
        let mut facts = self.facts.locked().clone();
        // A demo's host, run by this app instead of a service.
        facts.demo =
            self.env.tailnet.is_demo().then(|| {
                self.env.demo_host.lock().ok().is_some_and(|mut h| {
                    h.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
                })
            });
        #[cfg(target_os = "linux")]
        {
            facts.launcher = self.launcher();
        }
        if cfg!(target_os = "macos") {
            facts.listed_as = ops::mac_listed_as().to_owned();
        }
        facts
    }

    fn check_again(&self) {
        self.facts.locked().checks = None;
        #[cfg(target_os = "linux")]
        {
            *self.launcher.locked() = None;
        }
        self.recheck.store(true, Ordering::Relaxed);
        self.env.ctx.request_repaint();
    }

    fn recheck_quietly(&self) {
        if !self.visible.load(Ordering::Relaxed) {
            return;
        }
        self.recheck.store(true, Ordering::Relaxed);
        self.env.ctx.request_repaint();
    }

    fn recheck_permissions(&self) {
        if self.measuring.swap(true, Ordering::Relaxed) {
            return;
        }
        self.rt.spawn(ops::host_permissions(self.env.clone()));
    }

    fn measure_permissions(&self) -> Option<Vec<pace_client::permissions::Measured>> {
        let said = self.rt.block_on(ops::measure_permissions(&self.env));
        self.heard_permissions(said.clone());
        said
    }

    fn address(&self) -> String {
        self.rt.block_on(ops::own_address(&self.env))
    }

    fn change(&self, change: HostChange) -> Result<HostChanged, HostFailed> {
        self.rt.block_on(ops::host_change(&self.env, change))
    }

    fn own_log(&self) -> Result<OwnLog, String> {
        self.rt.block_on(ops::own_log(&self.env))
    }
}
