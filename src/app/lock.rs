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
pub(super) type Then = Box<dyn FnOnce(&mut App)>;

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

    pub(super) fn save_lock(&mut self, sealed: Option<String>) {
        if let Some(store) = &self.tracker.store {
            store.set_value(library_lock::SETTING, sealed.as_deref().unwrap_or(""));
        }
        self.lock.password = sealed;
    }

    pub(super) fn clear_library(&mut self, ctx: &egui::Context) {
        self.library.clear();
        self.scanner.scan();
        self.show_library = false;
        self.show_osd(ctx, tr("Library cleared"));
    }

    pub(super) fn lock_dialogs(&mut self, ctx: &egui::Context, id: egui::Id) {
        let Some(mut dialog) = self.lock.dialog.take() else { return };
        let sealed = self.lock.password.clone().unwrap_or_default();
        let right = |password: &str| library_lock::verify(&sealed, password);
        let mut close = false;
        let mut enter = false;
        let mut then: Option<Then> = None;
        let password_field = |ui: &mut egui::Ui, text: &mut String, hint: &str, focus: bool, enter: &mut bool| {
            let edit = ui.add(egui::TextEdit::singleline(text).password(true).hint_text(hint).desired_width(f32::INFINITY));
            if focus && !edit.has_focus() && !edit.lost_focus() {
                edit.request_focus();
            }
            *enter |= edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        };
        egui::Modal::new(id).show(ctx, |ui| {
            ui.set_width(340.0);
            let wrong = tr("Wrong password");
            match &mut dialog {
                LockDialog::Unlock { password, error } => {
                    ui.label(tr("Enter the library password"));
                    ui.add_space(6.0);
                    password_field(ui, password, tr("Password"), true, &mut enter);
                    if *error {
                        ui.colored_label(Color32::from_rgb(0xF0, 0x71, 0x67), wrong);
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        close = ui.button(tr("Cancel")).clicked();
                        if ui.button(tr("Open library")).clicked() || enter {
                            if right(password) {
                                close = true;
                                then = Some(Box::new(|app| {
                                    app.lock.unlocked = true;
                                    app.show_library = true;
                                }));
                            } else {
                                *error = true;
                                password.clear();
                            }
                        }
                        if ui.button(tr("Forgot password")).clicked() {
                            then = Some(Box::new(|app| app.lock.dialog = Some(LockDialog::Forgot)));
                            close = true;
                        }
                    });
                }
                LockDialog::Set { first, second, error } => {
                    ui.label(tr("Set a library password"));
                    ui.add_space(6.0);
                    password_field(ui, first, tr("Password, at least 4 characters"), false, &mut enter);
                    password_field(ui, second, tr("Enter it again"), false, &mut enter);
                    ui.colored_label(theme::text_2(), tr("This only guards the library page. Files aren't encrypted."));
                    if let Some(e) = error {
                        ui.colored_label(Color32::from_rgb(0xF0, 0x71, 0x67), tr(e));
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        close = ui.button(tr("Cancel")).clicked();
                        if ui.button(tr("Set password")).clicked() || enter {
                            if first.chars().count() < library_lock::MIN_LENGTH {
                                *error = Some("Use at least 4 characters");
                            } else if first != second {
                                *error = Some("The two entries don't match");
                            } else {
                                let sealed = library_lock::seal(first);
                                close = true;
                                then = Some(Box::new(move |app| {
                                    app.save_lock(Some(sealed));
                                    app.lock.unlocked = true;
                                }));
                            }
                        }
                    });
                }
                LockDialog::Disable { password, error } => {
                    ui.label(tr("Turn off the library password"));
                    ui.add_space(6.0);
                    password_field(ui, password, tr("Password"), true, &mut enter);
                    if *error {
                        ui.colored_label(Color32::from_rgb(0xF0, 0x71, 0x67), wrong);
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        close = ui.button(tr("Cancel")).clicked();
                        if ui.button(tr("Turn off")).clicked() || enter {
                            if right(password) {
                                close = true;
                                then = Some(Box::new(|app| app.save_lock(None)));
                            } else {
                                *error = true;
                                password.clear();
                            }
                        }
                    });
                }
                LockDialog::Clear { password, error } => {
                    ui.label(tr("Clear the library?"));
                    ui.add_space(4.0);
                    ui.colored_label(theme::text_2(), tr("Removes all folders, tags, and sets. Video files and play history stay."));
                    let needs_password = !sealed.is_empty() && !self.lock.unlocked;
                    if needs_password {
                        ui.add_space(6.0);
                        password_field(ui, password, tr("Password"), true, &mut enter);
                    }
                    if *error {
                        ui.colored_label(Color32::from_rgb(0xF0, 0x71, 0x67), wrong);
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        close = ui.button(tr("Cancel")).clicked();
                        if ui.button(tr("Clear")).clicked() || enter {
                            if !needs_password || right(password) {
                                close = true;
                                let ctx = ctx.clone();
                                then = Some(Box::new(move |app| app.clear_library(&ctx)));
                            } else {
                                *error = true;
                                password.clear();
                            }
                        }
                    });
                }
                LockDialog::Forgot => {
                    ui.label(tr("Forgot the password?"));
                    ui.add_space(4.0);
                    ui.colored_label(theme::text_2(), tr("The library can only be cleared along with the password. Video files stay, and you can add folders again."));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        close = ui.button(tr("Cancel")).clicked();
                        if ui.button(tr("Clear library")).clicked() {
                            close = true;
                            let ctx = ctx.clone();
                            then = Some(Box::new(move |app| {
                                app.clear_library(&ctx);
                                app.save_lock(None);
                            }));
                        }
                    });
                }
            }
        });
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            close = true;
        }
        if !close {
            self.lock.dialog = Some(dialog);
        }
        if let Some(step) = then {
            step(self);
        }
    }
}
