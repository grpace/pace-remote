//! Choosing something on this device for a Files tab: the Upload dialog
//! (files or a whole folder), and Download To on a desktop with no system
//! file dialog, where a path is typed instead.

use crate::{
    files_view::Pick,
    widgets::{self, Button},
};
use eframe::egui::{Id, Key, Ui};
use pace_network::lock::Locked;
use pace_ssh::files as sftp;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

/// What a system file dialog came back with.
enum Chosen {
    Paths(Vec<PathBuf>),
    Canceled,
    /// This desktop has no dialog to show.
    NoChooser,
}

/// Whether this desktop can show a system file dialog. On Linux that takes
/// a desktop portal with a file chooser, or zenity (rfd's fallback); with
/// neither, rfd returns as if the person had canceled. A stand-in machine
/// never opens one: it would appear on the real desktop.
pub async fn has_chooser() -> bool {
    if pace_network::standin::only() {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let asked = tokio::task::spawn_blocking(|| portal_chooser() || zenity());
        matches!(
            tokio::time::timeout(Duration::from_secs(3), asked).await,
            Ok(Ok(true))
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = Duration::ZERO;
        true
    }
}

/// Whether the session's desktop portal offers a file chooser. Asking
/// starts the portal if it is installed and not running yet.
#[cfg(target_os = "linux")]
fn portal_chooser() -> bool {
    let Ok(bus) = zbus::blocking::Connection::session() else {
        return false;
    };
    bus.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.DBus.Properties"),
        "Get",
        &("org.freedesktop.portal.FileChooser", "version"),
    )
    .is_ok()
}

#[cfg(target_os = "linux")]
fn zenity() -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join("zenity").is_file()))
}

/// A path typed on this device: `~` is home.
fn typed_path(text: &str) -> PathBuf {
    let text = text.trim();
    match (text.strip_prefix('~'), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest.trim_start_matches(['/', '\\'])),
        _ => PathBuf::from(text),
    }
}

/// Download To, or where downloads go, typed: for a desktop with no
/// system file dialog.
pub struct SaveTo {
    /// What to download (its computer, port and paths); `None` chooses
    /// where downloads go from now on.
    what: Option<(String, u16, Vec<String>)>,
    folder: String,
    error: Option<String>,
    focus: bool,
}

/// Upload: files or a folder on this device, to a folder on the computer.
pub struct UploadFrom {
    member: String,
    port: u16,
    dir: String,
    path: String,
    picked: Arc<Mutex<Option<Chosen>>>,
    browsing: bool,
    /// This desktop turned out to have no system file dialog.
    no_chooser: bool,
    error: Option<String>,
    focus: bool,
}

impl UploadFrom {
    pub fn new(member: &str, port: u16, dir: String) -> Self {
        Self {
            member: member.to_owned(),
            port,
            dir,
            path: String::new(),
            picked: Arc::default(),
            browsing: false,
            no_chooser: false,
            error: None,
            focus: true,
        }
    }

    /// Opens the system's dialog for files, or for one folder.
    fn browse(&mut self, ui: &Ui, rt: &tokio::runtime::Runtime, folder: bool) {
        self.browsing = true;
        let (picked, ctx) = (self.picked.clone(), ui.ctx().clone());
        let start = dirs::home_dir().unwrap_or_default();
        rt.spawn(async move {
            let chosen = if !has_chooser().await {
                Chosen::NoChooser
            } else {
                let dialog = rfd::AsyncFileDialog::new().set_directory(start);
                let paths: Vec<PathBuf> = if folder {
                    dialog
                        .pick_folder()
                        .await
                        .map(|h| h.path().to_path_buf())
                        .into_iter()
                        .collect()
                } else {
                    dialog
                        .pick_files()
                        .await
                        .unwrap_or_default()
                        .iter()
                        .map(|h| h.path().to_path_buf())
                        .collect()
                };
                if paths.is_empty() {
                    Chosen::Canceled
                } else {
                    Chosen::Paths(paths)
                }
            };
            *picked.locked() = Some(chosen);
            ctx.request_repaint();
        });
    }
}

impl crate::app::App {
    /// The system's dialog could not open: the same choice, typed.
    pub fn no_chooser(&mut self, pick: Pick) {
        let what = match pick {
            Pick::DownloadTo {
                member,
                port,
                paths,
            } => Some((member, port, paths)),
            Pick::DownloadsFolder => None,
        };
        self.dialog = Some(crate::app::Dialog::SaveTo(Box::new(SaveTo {
            what,
            folder: self.download_dir().display().to_string(),
            error: None,
            focus: true,
        })));
    }

    /// Download To (or where downloads go), typed. False when it closes.
    pub fn save_to_dialog(&mut self, ui: &mut Ui, d: &mut SaveTo) -> bool {
        widgets::dialog_title(
            ui,
            if d.what.is_some() {
                "Download To"
            } else {
                "Where Downloads Go"
            },
        );
        let line = match &d.what {
            Some((member, _, paths)) => match paths.as_slice() {
                [one] => format!(
                    "Type the folder on this device that {} from {member} goes into.",
                    sftp::shown_name(sftp::file_name(one))
                ),
                many => format!(
                    "Type the folder on this device that {} items from {member} go into.",
                    many.len()
                ),
            },
            None => "Download, on a Files tab, saves into this folder on this device.".into(),
        };
        widgets::sentence(ui, line);
        widgets::sentence(ui, NO_CHOOSER);
        let field = widgets::Field::new("Folder on This Device")
            .mono()
            .id(Id::unique("save-to-folder"))
            .error(d.error.as_deref())
            .show(ui, &mut d.folder);
        if std::mem::take(&mut d.focus) {
            field.request_focus();
        }
        // Room for the focus ring: what follows is drawn in a slot of its own.
        ui.add_space(crate::theme::space::S1);
        let mut keep = true;
        let mut go = false;
        widgets::dialog_buttons_in_order(ui, |ui| {
            if Button::secondary("Cancel").show(ui).clicked() {
                keep = false;
            }
            let action = if d.what.is_some() {
                "Download"
            } else {
                "Use This Folder"
            };
            go = Button::primary(action).show(ui).clicked();
        });
        if go || (ui.input(|i| i.key_pressed(Key::Enter)) && !d.folder.trim().is_empty()) {
            let folder = typed_path(&d.folder);
            if !folder.is_dir() {
                d.error = Some(format!(
                    "{} isn't a folder on this device.",
                    folder.display()
                ));
                return true;
            }
            match d.what.take() {
                Some((member, port, paths)) => self.download(&member, port, paths, folder),
                None => {
                    self.settings.download_dir = Some(folder);
                    self.save_settings();
                }
            }
            keep = false;
        }
        keep
    }

    /// Upload: files or a folder from this device. False when it closes.
    pub fn upload_dialog(&mut self, ui: &mut Ui, d: &mut UploadFrom) -> bool {
        widgets::dialog_title(ui, "Upload");
        widgets::sentence(
            ui,
            format!(
                "To {} on {}. Files dropped on the list go there too.",
                match sftp::file_name(&d.dir) {
                    "" => sftp::shown_name(&d.dir),
                    name => sftp::shown_name(name),
                },
                d.member
            ),
        );
        let result = d.picked.locked().take();
        if let Some(result) = result {
            d.browsing = false;
            match result {
                Chosen::Paths(paths) => {
                    self.upload(&d.member, d.port, paths, d.dir.clone());
                    return false;
                }
                Chosen::NoChooser => d.no_chooser = true,
                Chosen::Canceled => {}
            }
        }
        if d.no_chooser {
            widgets::sentence(ui, NO_CHOOSER);
        }
        let field = widgets::Field::new("File or Folder on This Device")
            .mono()
            .id(Id::unique("upload-from-path"))
            .placeholder("~/Documents/report.pdf")
            .error(d.error.as_deref())
            .show(ui, &mut d.path);
        if std::mem::take(&mut d.focus) {
            field.request_focus();
        }
        // Room for the focus ring: what follows is drawn in a slot of its own.
        ui.add_space(crate::theme::space::S1);
        if !d.no_chooser {
            let (mut files, mut folder) = (false, false);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = crate::theme::space::S2;
                files = Button::secondary("Choose Files…")
                    .busy(d.browsing, "Choosing…")
                    .show(ui)
                    .clicked();
                folder = Button::secondary("Choose a Folder…")
                    .enabled(!d.browsing)
                    .show(ui)
                    .clicked();
            });
            if files || folder {
                d.browse(ui, &self.rt, folder);
            }
        }
        let mut keep = true;
        let mut go = false;
        widgets::dialog_buttons_in_order(ui, |ui| {
            if Button::secondary("Cancel").show(ui).clicked() {
                keep = false;
            }
            go = Button::primary("Upload")
                .disabled_because(d.path.trim().is_empty(), "Type a path, or choose files")
                .show(ui)
                .clicked();
        });
        if go || (ui.input(|i| i.key_pressed(Key::Enter)) && !d.path.trim().is_empty()) {
            let path = typed_path(&d.path);
            if std::fs::metadata(&path).is_err() {
                d.error = Some(format!("Nothing is at {} on this device.", path.display()));
                return true;
            }
            self.upload(&d.member, d.port, vec![path], d.dir.clone());
            keep = false;
        }
        keep
    }
}

/// Said where a path has to be typed.
const NO_CHOOSER: &str = "This desktop has no file chooser, so type the path. Installing \
                          xdg-desktop-portal and your desktop's portal adds one.";
