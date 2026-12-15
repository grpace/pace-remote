//! How the computer is reached: Tailscale, the local network, a port open
//! to the internet, and guests on IPv6.

use super::*;

/// The host's settings that open a way in beside the tailnet: the local
/// network, the open port, and the port.
pub(super) fn other_ways(data_dir: &Path) -> (bool, bool, u16) {
    let file = crate::settings::load(data_dir).unwrap_or_default();
    let s = crate::settings::Resolved::new(&file, &crate::settings::Values::new());
    // As the running host has it too, which a flag may have said.
    let now = crate::reached::read(data_dir);
    let open_at = now.iter().find(|r| r.way == "open");
    (
        s.bool("local-network") || now.iter().any(|r| r.way == "lan"),
        s.bool("open-to-internet") || open_at.is_some(),
        open_at
            .and_then(|r| r.address.rsplit_once(':')?.1.parse().ok())
            .unwrap_or(s.number("port") as u16),
    )
}

/// How this computer is reached: each way its running host listens, said
/// plainly, and the open port named for what it is.
pub(super) fn reached(data_dir: &Path) -> Check {
    let (lan, open, port) = other_ways(data_dir);
    let now = crate::reached::read(data_dir);
    let ways = if now.is_empty() {
        "Pace Remote isn't running, so nothing listens now".to_owned()
    } else {
        now.iter()
            .map(|r| match r.way.as_str() {
                "tailscale" => format!("over Tailscale at {}", r.address),
                "built-in" => format!("over the built-in Tailscale at {}", r.address),
                "lan" => format!("on the local network at {}", r.address),
                "open" => format!("on every address at {}", r.address),
                _ => format!("at {} only, as it was told", r.address),
            })
            .collect::<Vec<_>>()
            .join("; ")
    };
    let rule = "every way asks for a key the fleet lists";
    if open {
        return Check {
            name: "Reached",
            purpose: "Knowing each way into this computer",
            ok: false,
            required: false,
            detail: format!(
                "open to the internet: it answers on every address at UDP port {port}, so anyone \
                 can knock wherever that port is forwarded. Only a key the fleet lists gets in, \
                 and Tailscale isn't asked who is calling. Now: {ways}"
            ),
            fix: Some(
                "Meant for a port you forward from your router. When you don't need it: `pace \
                 share set open-to-internet off`."
                    .to_owned(),
            ),
        };
    }
    Check {
        name: "Reached",
        purpose: "Knowing each way into this computer",
        ok: true,
        required: false,
        detail: format!(
            "{ways}; {rule}{}",
            if lan {
                ". On the local network nothing says whose device is calling: its key is the \
                 whole check"
            } else {
                ""
            }
        ),
        fix: None,
    }
}

/// Whether an invite for someone elsewhere can use IPv6 here. It reads the
/// system's addresses and default route; the router is asked nothing, and
/// the address is not printed, since a report like this gets shared.
pub(super) fn guests_on_ipv6() -> Check {
    let public = !pace_network::portmap::six::door_addresses(None).is_empty();
    Check {
        name: "Guests on IPv6",
        purpose: "Letting a guest elsewhere in without IPv4",
        ok: true,
        required: false,
        detail: if public {
            "this computer has a public IPv6 address and a default IPv6 router: an invite for \
             someone elsewhere asks that router for a pinhole and names both IP versions"
                .to_owned()
        } else {
            "no public IPv6 address with a default route: an invite for someone elsewhere uses \
             IPv4 alone"
                .to_owned()
        },
        fix: None,
    }
}

pub(super) fn tailscale(data_dir: &Path) -> anyhow::Result<Vec<Check>> {
    let purpose = "Reaching this computer from your other devices";
    let (lan, open, _) = other_ways(data_dir);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let chosen = runtime.block_on(pace_network::tailnet::choose());
    let built_in = chosen
        .as_ref()
        .is_some_and(|c| c.way == pace_network::reach::Way::BuiltIn);
    let Some(api) = chosen.map(|c| c.api) else {
        // Without it, a host with another way in is still reached.
        return Ok(vec![Check {
            name: "Tailscale",
            purpose,
            ok: lan || open,
            required: false,
            detail: if lan || open {
                "not on this computer; it is reached without it".to_owned()
            } else {
                "not installed on this computer".to_owned()
            },
            fix: (!(lan || open)).then(|| {
                "Install Tailscale and sign in, or sign in to the one built into Pace Remote \
                 (`pace tailnet sign-in`). For your local network alone: `pace share set \
                 local-network on`. Until then Pace Remote listens on this computer only, and no \
                 other device can reach it."
                    .to_owned()
            }),
        }]);
    };
    let (status, auto_updates) =
        runtime.block_on(async { (api.status().await, api.auto_updates().await) });
    let status = match status {
        Ok(status) if status.running => status,
        Ok(status) => {
            return Ok(vec![Check {
                name: "Tailscale",
                purpose,
                ok: false,
                required: false,
                detail: format!("installed but not connected ({})", status.state),
                fix: Some(
                    if built_in {
                        "Sign the built-in Tailscale in: `pace tailnet sign-in`."
                    } else if cfg!(windows) {
                        "Sign in from the Tailscale icon in the notification area, or run \
                         `tailscale up`."
                    } else if cfg!(target_os = "macos") {
                        "Open Tailscale from the menu bar and sign in, or turn it on."
                    } else {
                        "Run `tailscale up` and sign in."
                    }
                    .to_owned(),
                ),
            }]);
        }
        Err(e) => {
            return Ok(vec![Check {
                name: "Tailscale",
                purpose,
                ok: false,
                required: false,
                detail: e.to_string(),
                fix: Some(
                    if built_in {
                        "Check that Pace Remote's host is running (`pace share`): the built-in \
                         Tailscale runs with it."
                    } else if cfg!(target_os = "macos") {
                        "Check that the Tailscale app is running: open it from Applications."
                    } else {
                        "Check that the Tailscale service is running."
                    }
                    .to_owned(),
                ),
            }]);
        }
    };

    let owner = if status.me.tags.is_empty() {
        status
            .me
            .login
            .clone()
            .unwrap_or_else(|| "unknown user".to_owned())
    } else {
        status.me.tags.join(", ")
    };
    let address = status
        .me
        .addresses
        .first()
        .map_or_else(|| "no address".to_owned(), |a| a.to_string());
    let mut checks = vec![Check {
        name: "Tailscale",
        purpose,
        ok: true,
        required: false,
        detail: format!(
            "{} at {address}, owned by {owner}{}",
            status.me.name,
            if built_in {
                ", through the Tailscale built into Pace Remote"
            } else {
                ""
            }
        ),
        fix: None,
    }];
    // A tagged machine belongs to the tailnet, not a person, so the host
    // cannot ask whether a caller is its owner's device.
    if !status.me.tags.is_empty() {
        checks.push(Check {
            name: "Tailscale Tags",
            purpose: "Deciding which tailnet devices may reach Pace Remote at all",
            ok: false,
            required: false,
            detail: format!(
                "this computer is tagged ({owner}), so the same-user check doesn't apply: your \
                 tailnet's access rules decide who reaches Pace Remote's port, and any device \
                 they let through only needs a key your fleet lists"
            ),
            fix: Some(
                "Check that your tailnet's access rules (ACLs or grants) let only your own \
                 devices reach this computer, or remove the tags."
                    .to_owned(),
            ),
        });
    }

    // A host is a machine nobody is sitting at. If its Tailscale key
    // expires it drops off the tailnet, and only someone at the machine
    // can sign it back in.
    checks.push(match status.me.key_expires {
        None => Check {
            name: "Tailscale Key Expiry",
            purpose: "Staying reachable without anyone at the computer",
            ok: true,
            required: false,
            detail: "turned off".to_owned(),
            fix: None,
        },
        Some(when) => {
            let days = days_from_now(when);
            Check {
                name: "Tailscale Key Expiry",
                purpose: "Staying reachable without anyone at the computer",
                ok: false,
                required: false,
                detail: if days >= 0 {
                    match days {
                        0 => "this computer's key expires today".to_owned(),
                        d => format!(
                            "this computer's key expires in {}",
                            pace_protocol::text::count(d, "day")
                        ),
                    }
                } else {
                    "this computer's key has expired".to_owned()
                },
                fix: Some(
                    "When it expires this computer goes offline until someone signs in again at \
                     the computer. In the Tailscale admin console, open Machines, find this \
                     computer, and choose Disable Key Expiry."
                        .to_owned(),
                ),
            }
        }
    });

    checks.push(match auto_updates {
        // The built-in one is part of Pace Remote, and has no updater of
        // its own to turn on.
        _ if built_in => Check {
            name: "Tailscale Updates",
            purpose: "Getting Tailscale's security fixes without a visit",
            ok: true,
            required: false,
            detail: "the built-in one arrives with Pace Remote's updates".to_owned(),
            fix: None,
        },
        Ok(Some(true)) => Check {
            name: "Tailscale Updates",
            purpose: "Getting Tailscale's security fixes without a visit",
            ok: true,
            required: false,
            detail: "installed automatically".to_owned(),
            fix: None,
        },
        Ok(Some(false)) | Ok(None) => Check {
            name: "Tailscale Updates",
            purpose: "Getting Tailscale's security fixes without a visit",
            ok: false,
            required: false,
            detail: "not installed automatically".to_owned(),
            fix: Some(
                if cfg!(windows) {
                    "In a command prompt run as administrator, run `tailscale set --auto-update`."
                } else if cfg!(target_os = "macos") {
                    "Open Tailscale from the menu bar, choose Settings, and turn on \
                     automatic updates."
                } else {
                    "Run `sudo tailscale set --auto-update`."
                }
                .to_owned(),
            ),
        },
        Err(e) => Check {
            name: "Tailscale Updates",
            purpose: "Getting Tailscale's security fixes without a visit",
            ok: false,
            required: false,
            detail: format!("couldn't be checked: {e}"),
            fix: None,
        },
    });
    Ok(checks)
}
