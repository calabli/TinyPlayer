//! Opening files and folders, the library, and its password dialogs.

use super::*;

/// The library's password and the dialog asking for it.
pub(super) struct LibraryLock {
    /// The stored password; None if the library has none.
    pub(super) password: Option<String>,
    pub(super) unlocked: bool,
    pub(super) dialog: Option<LockDialog>,
}

/// A step that needs the library's password, or a confirmation.
pub(super) enum LockDialog {
    Unlock { password: String, error: bool },
    Set { first: String, second: String, error: Option<&'static str> },
    Disable { password: String, error: bool },
    Clear { password: String, error: bool },
    /// Clears the library and the password, for a forgotten one.
    Forgot,
}

/// What a lock dialog does to the app once it closes.
pub(super) type Then = Box<dyn FnOnce(&mut App, &egui::Context)>;

const ERROR_RED: Color32 = Color32::from_rgb(0xF0, 0x71, 0x67);

/// What a lock dialog decided this frame.
#[derive(Default)]
pub(super) struct LockStep {
    close: bool,
    then: Option<Then>,
}

/// A password box. Returns true when Enter was pressed in it.
fn password_field(ui: &mut egui::Ui, text: &mut String, hint: &str, focus: bool) -> bool {
    let edit = ui.add(egui::TextEdit::singleline(text).password(true).hint_text(hint).desired_width(f32::INFINITY));
    if focus && !edit.has_focus() && !edit.lost_focus() {
        edit.request_focus();
    }
    edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

impl App {
    pub(super) fn open_dialog(&mut self) {
        if let Some(files) = rfd::FileDialog::new()
            .add_filter(tr("Media files"), playlist::MEDIA_EXTS)
            .add_filter(tr("All files"), &["*"])
            .pick_files()
        {
            self.pending_open
                .extend(files.into_iter().map(|p| p.to_string_lossy().into_owned()));
        }
    }

    pub(super) fn add_folder_dialog(&mut self) {
        if let Some(dir) = rfd::FileDialog::new().set_title(tr("Add to library")).pick_folder()
            && self.library.add_folder(&dir.to_string_lossy()) {
                self.scanner.scan();
                self.show_library = true;
            }
    }

    pub(super) fn library_locked(&self) -> bool {
        self.lock.password.is_some() && !self.lock.unlocked
    }

    /// Goes to the library, asking for its password first if it has one.
    pub(super) fn open_library(&mut self) {
        if self.library_locked() {
            self.lock.dialog = Some(LockDialog::Unlock { password: String::new(), error: false });
        } else {
            self.show_library = true;
        }
    }

    /// Returns false if it couldn't be saved; the password then stays as it was.
    pub(super) fn save_lock(&mut self, ctx: &egui::Context, sealed: Option<String>) -> bool {
        let saved = self.tracker.store.as_ref()
            .is_some_and(|store| store.set_value(library_lock::SETTING, sealed.as_deref().unwrap_or("")));
        if saved {
            self.lock.password = sealed;
        } else {
            self.show_osd(ctx, tr(NOT_SAVED));
        }
        saved
    }

    /// Returns false if the database was busy and nothing was cleared.
    pub(super) fn clear_library(&mut self, ctx: &egui::Context) -> bool {
        if !self.library.clear() {
            self.show_osd(ctx, tr("Couldn't clear the library. Try again in a moment."));
            return false;
        }
        self.scanner.scan();
        self.show_library = false;
        self.show_osd(ctx, tr("Library cleared"));
        true
    }

    pub(super) fn lock_dialogs(&mut self, ctx: &egui::Context, id: egui::Id) {
        let Some(mut dialog) = self.lock.dialog.take() else { return };
        let sealed = self.lock.password.clone().unwrap_or_default();
        let needs_password = !sealed.is_empty() && !self.lock.unlocked;
        let mut step = LockStep::default();
        egui::Modal::new(id).show(ctx, |ui| {
            ui.set_width(340.0);
            step = match &mut dialog {
                LockDialog::Unlock { password, error } => Self::unlock_dialog(ui, &sealed, password, error),
                LockDialog::Set { first, second, error } => Self::set_lock_dialog(ui, first, second, error),
                LockDialog::Disable { password, error } => Self::disable_lock_dialog(ui, &sealed, password, error),
                LockDialog::Clear { password, error } => Self::clear_library_dialog(ui, &sealed, needs_password, password, error),
                LockDialog::Forgot => Self::forgot_dialog(ui),
            };
        });
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            step.close = true;
        }
        if !step.close {
            self.lock.dialog = Some(dialog);
        }
        if let Some(then) = step.then {
            then(self, ctx);
        }
    }

    /// Asks for the password before the library opens.
    fn unlock_dialog(ui: &mut egui::Ui, sealed: &str, password: &mut String, error: &mut bool) -> LockStep {
        let mut step = LockStep::default();
        let mut enter = false;
        ui.label(tr("Enter the library password"));
        ui.add_space(6.0);
        enter |= password_field(ui, password, tr("Password"), true);
        if *error {
            ui.colored_label(ERROR_RED, tr("Wrong password"));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            step.close = ui.button(tr("Cancel")).clicked();
            if ui.button(tr("Unlock")).clicked() || enter {
                if library_lock::verify(sealed, password) {
                    step.close = true;
                    step.then = Some(Box::new(|app, _| {
                        app.lock.unlocked = true;
                        // Asked for in the settings, it only opens the page there.
                        app.show_library |= !app.settings_overlay.open;
                    }));
                } else {
                    *error = true;
                    password.clear();
                }
            }
            if ui.button(tr("Forgot password")).clicked() {
                step.then = Some(Box::new(|app, _| app.lock.dialog = Some(LockDialog::Forgot)));
                step.close = true;
            }
        });
        step
    }

    /// Sets a new password, typed twice.
    fn set_lock_dialog(ui: &mut egui::Ui, first: &mut String, second: &mut String, error: &mut Option<&'static str>) -> LockStep {
        let mut step = LockStep::default();
        let mut enter = false;
        ui.label(tr("Set a library password"));
        ui.add_space(6.0);
        enter |= password_field(ui, first, tr("Password, at least 4 characters"), false);
        enter |= password_field(ui, second, tr("Enter it again"), false);
        ui.colored_label(theme::text_2(), tr("This only guards the library page. Files aren't encrypted."));
        if let Some(e) = error {
            ui.colored_label(ERROR_RED, tr(e));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            step.close = ui.button(tr("Cancel")).clicked();
            if ui.button(tr("Set password")).clicked() || enter {
                if first.chars().count() < library_lock::MIN_LENGTH {
                    *error = Some("Use at least 4 characters");
                } else if first != second {
                    *error = Some("The two entries don't match");
                } else {
                    let sealed = library_lock::seal(first);
                    step.close = true;
                    step.then = Some(Box::new(move |app, ctx| {
                        if app.save_lock(ctx, Some(sealed)) {
                            app.lock.unlocked = true;
                        }
                    }));
                }
            }
        });
        step
    }

    /// Turns the password off, once it is typed.
    fn disable_lock_dialog(ui: &mut egui::Ui, sealed: &str, password: &mut String, error: &mut bool) -> LockStep {
        let mut step = LockStep::default();
        let mut enter = false;
        ui.label(tr("Turn off the library password"));
        ui.add_space(6.0);
        enter |= password_field(ui, password, tr("Password"), true);
        if *error {
            ui.colored_label(ERROR_RED, tr("Wrong password"));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            step.close = ui.button(tr("Cancel")).clicked();
            if ui.button(tr("Turn off")).clicked() || enter {
                if library_lock::verify(sealed, password) {
                    step.close = true;
                    step.then = Some(Box::new(|app, ctx| { app.save_lock(ctx, None); }));
                } else {
                    *error = true;
                    password.clear();
                }
            }
        });
        step
    }

    /// Clears the library, asking for the password if it is locked.
    fn clear_library_dialog(ui: &mut egui::Ui, sealed: &str, needs_password: bool, password: &mut String, error: &mut bool) -> LockStep {
        let mut step = LockStep::default();
        let mut enter = false;
        ui.label(tr("Clear the library?"));
        ui.add_space(4.0);
        ui.colored_label(theme::text_2(), tr("Removes all folders, tags, and sets. Video files and play history stay."));
        if needs_password {
            ui.add_space(6.0);
            enter |= password_field(ui, password, tr("Password"), true);
        }
        if *error {
            ui.colored_label(ERROR_RED, tr("Wrong password"));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            step.close = ui.button(tr("Cancel")).clicked();
            if ui.button(tr("Clear")).clicked() || enter {
                if !needs_password || library_lock::verify(sealed, password) {
                    step.close = true;
                    step.then = Some(Box::new(|app, ctx| { app.clear_library(ctx); }));
                } else {
                    *error = true;
                    password.clear();
                }
            }
        });
        step
    }

    /// Clears the library together with a forgotten password.
    fn forgot_dialog(ui: &mut egui::Ui) -> LockStep {
        let mut step = LockStep::default();
        ui.label(tr("Forgot the password?"));
        ui.add_space(4.0);
        ui.colored_label(theme::text_2(), tr("The library can only be cleared along with the password. Video files stay, and you can add folders again."));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            step.close = ui.button(tr("Cancel")).clicked();
            if ui.button(tr("Clear library")).clicked() {
                step.close = true;
                step.then = Some(Box::new(|app, ctx| {
                    // The password goes only with the library it protects.
                    if app.clear_library(ctx) {
                        app.save_lock(ctx, None);
                    }
                }));
            }
        });
        step
    }
}
