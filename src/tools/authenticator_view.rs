use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, ApplicationWindow, Box as GtkBox, Button, DrawingArea, DropDown, DropTarget, Entry,
    Grid, Label, Orientation, PropagationPhase, Revealer, ScrolledWindow, ToggleButton, Window,
    pango,
};

use crate::bg;
use crate::tools::audio::open_file_dialog;
use crate::tools::qr::{
    EcLevelChoice, QrMatrix, decode_qr_from_bytes, decode_qr_from_path, encode_qr_matrix,
};
use crate::tools::qr_view::draw_qr_matrix;
use crate::tools::totp::{
    AuthenticatorStore, OtpAccount, OtpAlgorithm, OtpKind, build_otpauth_uri, current_unix_secs,
    format_otp_code, generate_code_at,
};

#[derive(Clone)]
pub struct AuthenticatorViewHandle {
    pub widget: GtkBox,
    refresh_fn: Rc<dyn Fn()>,
}

impl AuthenticatorViewHandle {
    pub fn refresh(&self) {
        (self.refresh_fn)();
    }
}

struct RowHandle {
    account: OtpAccount,
    code_label: Label,
    timer_label: Option<Label>,
    progress_pct: Option<Rc<Cell<f64>>>,
    urgency: Option<Rc<Cell<u8>>>,
    progress_bar: Option<DrawingArea>,
}

fn current_unix_secs_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn build_authenticator_view(
    window: &ApplicationWindow,
    auth_store: &AuthenticatorStore,
) -> AuthenticatorViewHandle {
    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .build();

    // --- Toolbar ---
    let toolbar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .css_classes(["toolbar-bar"])
        .build();

    let search_entry = Entry::builder()
        .placeholder_text("Filter accounts...")
        .hexpand(true)
        .build();

    let add_toggle = ToggleButton::builder()
        .label("+ Add Account")
        .css_classes(["suggested-action"])
        .build();

    let import_qr_btn = Button::builder()
        .label("Import QR…")
        .icon_name("document-open-symbolic")
        .tooltip_text("Import otpauth:// QR code from image file")
        .build();

    let paste_btn = Button::builder()
        .label("Paste URI / QR")
        .icon_name("edit-paste-symbolic")
        .tooltip_text("Import otpauth:// text or QR image from clipboard")
        .build();

    toolbar.append(&search_entry);
    toolbar.append(&add_toggle);
    toolbar.append(&import_qr_btn);
    toolbar.append(&paste_btn);

    // --- Inline Add Panel (Revealer) ---
    let add_revealer = Revealer::builder()
        .reveal_child(false)
        .build();

    let add_panel = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(10)
        .margin_start(12)
        .margin_end(12)
        .css_classes(["panel-card"])
        .build();

    let uri_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();
    let uri_entry = Entry::builder()
        .placeholder_text("Paste otpauth://totp/... or otpauth://hotp/... URI")
        .hexpand(true)
        .build();
    let import_uri_btn = Button::builder()
        .label("Import URI")
        .css_classes(["suggested-action"])
        .build();
    uri_row.append(&uri_entry);
    uri_row.append(&import_uri_btn);

    let form_grid = Grid::builder()
        .column_spacing(10)
        .row_spacing(8)
        .column_homogeneous(true)
        .build();

    let issuer_entry = Entry::builder()
        .placeholder_text("Issuer (e.g. GitHub)")
        .build();
    let name_entry = Entry::builder()
        .placeholder_text("Account name (e.g. alice@example.com)")
        .build();
    let secret_entry = Entry::builder()
        .placeholder_text("Base32 Secret (e.g. JBSWY3DPEHPK3PXP)")
        .build();

    let kind_dd = DropDown::from_strings(&["TOTP", "HOTP"]);
    let algo_dd = DropDown::from_strings(&["SHA1", "SHA256", "SHA512"]);
    let digits_dd = DropDown::from_strings(&["6 digits", "7 digits", "8 digits"]);
    let period_dd = DropDown::from_strings(&["30s", "60s", "15s"]);

    form_grid.attach(&issuer_entry, 0, 0, 1, 1);
    form_grid.attach(&name_entry, 1, 0, 1, 1);
    form_grid.attach(&secret_entry, 0, 1, 2, 1);

    let opts_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();
    opts_row.append(&kind_dd);
    opts_row.append(&algo_dd);
    opts_row.append(&digits_dd);
    opts_row.append(&period_dd);

    let spacer = GtkBox::builder().hexpand(true).build();
    let cancel_add_btn = Button::builder().label("Cancel").build();
    let save_add_btn = Button::builder()
        .label("Add Account")
        .css_classes(["suggested-action"])
        .build();
    opts_row.append(&spacer);
    opts_row.append(&cancel_add_btn);
    opts_row.append(&save_add_btn);

    add_panel.append(&uri_row);
    add_panel.append(&form_grid);
    add_panel.append(&opts_row);
    add_revealer.set_child(Some(&add_panel));

    // --- Accounts List ---
    let accounts_box = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .hexpand(true)
        .build();

    let scroller = ScrolledWindow::builder()
        .vexpand(true)
        .hexpand(true)
        .child(&accounts_box)
        .build();

    // --- Status Bar ---
    let status_bar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .css_classes(["status-bar"])
        .build();
    let status_lbl = Label::builder()
        .label("Drop a QR image or otpauth:// URI to add an account")
        .xalign(0.0)
        .hexpand(true)
        .ellipsize(pango::EllipsizeMode::End)
        .css_classes(["dim-label"])
        .build();
    status_bar.append(&status_lbl);

    root.append(&toolbar);
    root.append(&add_revealer);
    root.append(&scroller);
    root.append(&status_bar);

    let row_handles: Rc<RefCell<Vec<RowHandle>>> = Rc::new(RefCell::new(Vec::new()));

    // Toggle inline panel
    {
        let rev = add_revealer.clone();
        add_toggle.connect_toggled(move |btn| rev.set_reveal_child(btn.is_active()));
    }
    {
        let toggle = add_toggle.clone();
        cancel_add_btn.connect_clicked(move |_| toggle.set_active(false));
    }

    // Import URI from inline entry
    {
        let store = auth_store.clone();
        let uri_entry = uri_entry.clone();
        let toggle = add_toggle.clone();
        let status = status_lbl.clone();
        import_uri_btn.connect_clicked(move |_| {
            let txt = uri_entry.text().to_string();
            match store.add_from_uri(&txt) {
                Ok(acc) => {
                    uri_entry.set_text("");
                    toggle.set_active(false);
                    status.set_label(&format!("Added {} ({})", acc.issuer, acc.account_name));
                }
                Err(e) => status.set_label(&format!("Error: {e}")),
            }
        });
    }

    // Add manual account
    {
        let store = auth_store.clone();
        let issuer_e = issuer_entry.clone();
        let name_e = name_entry.clone();
        let secret_e = secret_entry.clone();
        let kind_d = kind_dd.clone();
        let algo_d = algo_dd.clone();
        let digits_d = digits_dd.clone();
        let period_d = period_dd.clone();
        let toggle = add_toggle.clone();
        let status = status_lbl.clone();

        save_add_btn.connect_clicked(move |_| {
            let kind = if kind_d.selected() == 1 {
                OtpKind::Hotp
            } else {
                OtpKind::Totp
            };
            let algorithm = match algo_d.selected() {
                1 => OtpAlgorithm::Sha256,
                2 => OtpAlgorithm::Sha512,
                _ => OtpAlgorithm::Sha1,
            };
            let digits = match digits_d.selected() {
                1 => 7,
                2 => 8,
                _ => 6,
            };
            let period = match period_d.selected() {
                1 => 60,
                2 => 15,
                _ => 30,
            };
            let account = OtpAccount {
                id: 0,
                issuer: issuer_e.text().trim().to_string(),
                account_name: name_e.text().trim().to_string(),
                secret: secret_e.text().to_string(),
                kind,
                algorithm,
                digits,
                period,
                counter: 0,
            };

            match store.add_account(account) {
                Ok(saved) => {
                    issuer_e.set_text("");
                    name_e.set_text("");
                    secret_e.set_text("");
                    toggle.set_active(false);
                    let label = if saved.issuer.is_empty() {
                        saved.account_name
                    } else {
                        format!("{} ({})", saved.issuer, saved.account_name)
                    };
                    status.set_label(&format!("Added {label}"));
                }
                Err(e) => status.set_label(&format!("Error: {e}")),
            }
        });
    }

    // Helper: import from QR image path or bytes
    let import_qr_results = {
        let store = auth_store.clone();
        let status = status_lbl.clone();
        move |res: Result<Vec<String>, String>| match res {
            Ok(items) => {
                let mut added = 0usize;
                let mut last_err = None;
                for item in items {
                    if item.starts_with("otpauth://") {
                        match store.add_from_uri(&item) {
                            Ok(_) => added += 1,
                            Err(e) => last_err = Some(e),
                        }
                    }
                }
                if added > 0 {
                    status.set_label(&format!("Imported {added} account(s) from QR"));
                } else if let Some(err) = last_err {
                    status.set_label(&format!("QR import failed: {err}"));
                } else {
                    status.set_label("QR code did not contain an otpauth:// URI");
                }
            }
            Err(e) => status.set_label(&e),
        }
    };

    // Import QR button
    {
        let window = window.clone();
        let importer = import_qr_results.clone();
        let status = status_lbl.clone();
        import_qr_btn.connect_clicked(move |_| {
            let imp = importer.clone();
            let st = status.clone();
            open_file_dialog(
                &window,
                "Import Authenticator QR Image",
                "Image Files",
                &["*.png", "*.jpg", "*.jpeg", "*.webp", "*.bmp", "*.gif"],
                move |path| {
                    st.set_label("Decoding QR image...");
                    let imp_done = imp.clone();
                    bg::run_task(move || decode_qr_from_path(&path), imp_done);
                },
            );
        });
    }

    // Paste URI or QR image from clipboard
    {
        let store = auth_store.clone();
        let importer = import_qr_results.clone();
        let status = status_lbl.clone();

        paste_btn.connect_clicked(move |_| {
            let Some(display) = gdk::Display::default() else {
                status.set_label("Clipboard unavailable");
                return;
            };
            let clipboard = display.clipboard();
            let store = store.clone();
            let imp = importer.clone();
            let st = status.clone();

            clipboard.read_text_async(gio::Cancellable::NONE, move |res| {
                if let Ok(Some(text)) = res
                    && text.trim().starts_with("otpauth://")
                {
                    match store.add_from_uri(text.trim()) {
                        Ok(acc) => st.set_label(&format!(
                            "Imported {} ({})",
                            acc.issuer, acc.account_name
                        )),
                        Err(e) => st.set_label(&format!("Import error: {e}")),
                    }
                    return;
                }

                let imp2 = imp.clone();
                let st2 = st.clone();
                if let Some(display2) = gdk::Display::default() {
                    display2
                        .clipboard()
                        .read_texture_async(gio::Cancellable::NONE, move |tex_res| {
                            match tex_res {
                                Ok(Some(tex)) => {
                                    st2.set_label("Decoding QR image...");
                                    let bytes = tex.save_to_png_bytes().as_ref().to_vec();
                                    let imp_done = imp2.clone();
                                    bg::run_task(move || decode_qr_from_bytes(&bytes), imp_done);
                                }
                                _ => st2.set_label(
                                    "Clipboard has no otpauth:// URI or QR image",
                                ),
                            }
                        });
                }
            });
        });
    }

    // Drag-and-drop QR image or otpauth:// text
    let drop_target = DropTarget::new(glib::Type::INVALID, gdk::DragAction::COPY);
    drop_target.set_propagation_phase(PropagationPhase::Capture);
    drop_target.set_types(&[
        gdk::FileList::static_type(),
        gio::File::static_type(),
        String::static_type(),
    ]);

    {
        let root_weak = root.downgrade();
        drop_target.connect_enter(move |_, _, _| {
            if let Some(r) = root_weak.upgrade() {
                r.add_css_class("drop-active");
            }
            gdk::DragAction::COPY
        });
    }
    {
        let root_weak = root.downgrade();
        drop_target.connect_leave(move |_| {
            if let Some(r) = root_weak.upgrade() {
                r.remove_css_class("drop-active");
            }
        });
    }
    {
        let root_weak = root.downgrade();
        let store = auth_store.clone();
        let status = status_lbl.clone();
        let importer = import_qr_results;
        drop_target.connect_drop(move |_, value, _, _| {
            if let Some(r) = root_weak.upgrade() {
                r.remove_css_class("drop-active");
            }
            if let Ok(list) = value.get::<gdk::FileList>() {
                if let Some(path) = list.files().into_iter().next().and_then(|f| f.path()) {
                    status.set_label("Decoding QR image...");
                    let imp_done = importer.clone();
                    bg::run_task(move || decode_qr_from_path(&path), imp_done);
                    return true;
                }
                return false;
            }
            if let Ok(file) = value.get::<gio::File>() {
                if let Some(path) = file.path() {
                    status.set_label("Decoding QR image...");
                    let imp_done = importer.clone();
                    bg::run_task(move || decode_qr_from_path(&path), imp_done);
                    return true;
                }
                return false;
            }
            if let Ok(txt) = value.get::<String>() {
                match store.add_from_uri(txt.trim()) {
                    Ok(acc) => {
                        status.set_label(&format!("Added {} ({})", acc.issuer, acc.account_name));
                        return true;
                    }
                    Err(e) => {
                        status.set_label(&format!("Drop failed: {e}"));
                        return false;
                    }
                }
            }
            false
        });
    }
    root.add_controller(drop_target);

    // Refresh helper (updates codes & smooth progress bars in-place)
    let refresh_fn: Rc<dyn Fn()> = {
        let row_handles = row_handles.clone();
        Rc::new(move || {
            let now_secs = current_unix_secs();
            let now_f64 = current_unix_secs_f64();

            for row in row_handles.borrow().iter() {
                if let Ok((code, remaining_opt)) = generate_code_at(&row.account, now_secs) {
                    row.code_label.set_label(&format_otp_code(&code));
                    if let Some(rem) = remaining_opt {
                        if let Some(lbl) = &row.timer_label {
                            lbl.set_label(&format!("{rem}s"));
                        }
                        if let (Some(pct), Some(urg), Some(bar)) =
                            (&row.progress_pct, &row.urgency, &row.progress_bar)
                        {
                            let period = (row.account.period.max(1)) as f64;
                            let frac = (period - (now_f64 % period)) / period;
                            pct.set(frac.clamp(0.0, 1.0));
                            urg.set(if rem <= 4 {
                                2
                            } else if rem <= 7 {
                                1
                            } else {
                                0
                            });
                            bar.queue_draw();
                        }
                    }
                }
            }
        })
    };

    // Rebuild rows list on store change or filter change
    let rebuild_rows = {
        let store = auth_store.clone();
        let accounts_box = accounts_box.clone();
        let search_entry = search_entry.clone();
        let row_handles = row_handles;
        let window = window.clone();
        let status_lbl = status_lbl;
        let refresh_after = refresh_fn.clone();

        move || {
            while let Some(child) = accounts_box.first_child() {
                accounts_box.remove(&child);
            }
            row_handles.borrow_mut().clear();

            let query = search_entry.text().trim().to_ascii_lowercase();
            let all = store.accounts();
            let filtered: Vec<OtpAccount> = all
                .into_iter()
                .filter(|a| {
                    query.is_empty()
                        || a.issuer.to_ascii_lowercase().contains(&query)
                        || a.account_name.to_ascii_lowercase().contains(&query)
                })
                .collect();

            if filtered.is_empty() {
                let empty = Label::builder()
                    .label("No accounts yet. Click '+ Add Account', 'Import QR…', or drop a QR image / otpauth:// URI.")
                    .margin_top(32)
                    .wrap(true)
                    .justify(gtk4::Justification::Center)
                    .css_classes(["dim-label"])
                    .build();
                accounts_box.append(&empty);
                return;
            }

            let now_secs = current_unix_secs();

            for acc in filtered {
                let card = GtkBox::builder()
                    .orientation(Orientation::Horizontal)
                    .spacing(14)
                    .css_classes(["panel-card"])
                    .build();

                // Left info column
                let info_col = GtkBox::builder()
                    .orientation(Orientation::Vertical)
                    .spacing(4)
                    .hexpand(true)
                    .valign(Align::Center)
                    .build();

                let top_line = GtkBox::builder()
                    .orientation(Orientation::Horizontal)
                    .spacing(8)
                    .build();

                let title_txt = if acc.issuer.is_empty() {
                    acc.account_name.clone()
                } else {
                    acc.issuer.clone()
                };
                let issuer_lbl = Label::builder()
                    .label(title_txt)
                    .xalign(0.0)
                    .css_classes(["heading"])
                    .build();

                let badge_lbl = Label::builder()
                    .label(format!(
                        "{} · {} · {}d",
                        acc.kind.as_str(),
                        acc.algorithm.as_str(),
                        acc.digits
                    ))
                    .css_classes(["badge-pill", "dim-label"])
                    .build();

                top_line.append(&issuer_lbl);
                top_line.append(&badge_lbl);

                let account_lbl = Label::builder()
                    .label(&acc.account_name)
                    .xalign(0.0)
                    .ellipsize(pango::EllipsizeMode::End)
                    .css_classes(["dim-label"])
                    .build();

                info_col.append(&top_line);
                if !acc.issuer.is_empty() {
                    info_col.append(&account_lbl);
                }

                // Middle OTP code + countdown / HOTP counter column
                let code_col = GtkBox::builder()
                    .orientation(Orientation::Vertical)
                    .spacing(4)
                    .valign(Align::Center)
                    .build();

                let init_code = generate_code_at(&acc, now_secs)
                    .map(|(c, _)| format_otp_code(&c))
                    .unwrap_or_else(|_| "ERR".to_string());
                let code_label = Label::builder()
                    .label(init_code)
                    .xalign(1.0)
                    .css_classes(["otp-code"])
                    .build();

                code_col.append(&code_label);

                let (timer_label, progress_pct, urgency, progress_bar) = match acc.kind {
                    OtpKind::Totp => {
                        let timer_row = GtkBox::builder()
                            .orientation(Orientation::Horizontal)
                            .spacing(8)
                            .build();
                        let pct = Rc::new(Cell::new(1.0_f64));
                        let urg = Rc::new(Cell::new(0_u8));
                        let bar = DrawingArea::builder()
                            .height_request(6)
                            .width_request(110)
                            .valign(Align::Center)
                            .css_classes(["canvas-frame"])
                            .build();

                        {
                            let pct_c = pct.clone();
                            let urg_c = urg.clone();
                            bar.set_draw_func(move |_, cr, w, h| {
                                let wf = w as f64;
                                let hf = h as f64;
                                cr.set_source_rgb(0.08, 0.10, 0.13);
                                let _ = cr.paint();

                                match urg_c.get() {
                                    2 => cr.set_source_rgb(0.97, 0.32, 0.29),
                                    1 => cr.set_source_rgb(0.82, 0.60, 0.13),
                                    _ => cr.set_source_rgb(0.22, 0.74, 0.97),
                                }
                                cr.rectangle(0.0, 0.0, wf * pct_c.get().clamp(0.0, 1.0), hf);
                                let _ = cr.fill();
                            });
                        }

                        let t_lbl = Label::builder()
                            .label(format!("{}s", acc.period))
                            .width_chars(4)
                            .xalign(1.0)
                            .css_classes(["mono-value", "dim-label"])
                            .build();

                        timer_row.append(&bar);
                        timer_row.append(&t_lbl);
                        code_col.append(&timer_row);
                        (Some(t_lbl), Some(pct), Some(urg), Some(bar))
                    }
                    OtpKind::Hotp => {
                        let hotp_row = GtkBox::builder()
                            .orientation(Orientation::Horizontal)
                            .spacing(6)
                            .halign(Align::End)
                            .build();
                        let cnt_lbl = Label::builder()
                            .label(format!("Counter: {}", acc.counter))
                            .css_classes(["mono-value", "dim-label"])
                            .build();
                        let next_btn = Button::builder()
                            .icon_name("view-refresh-symbolic")
                            .label("Next")
                            .tooltip_text("Generate next HOTP code")
                            .build();
                        let store_h = store.clone();
                        let acc_id = acc.id;
                        next_btn.connect_clicked(move |_| {
                            let _ = store_h.increment_hotp(acc_id);
                        });
                        hotp_row.append(&cnt_lbl);
                        hotp_row.append(&next_btn);
                        code_col.append(&hotp_row);
                        (None, None, None, None)
                    }
                };

                // Right buttons column
                let actions_col = GtkBox::builder()
                    .orientation(Orientation::Horizontal)
                    .spacing(6)
                    .valign(Align::Center)
                    .build();

                let copy_btn = Button::builder()
                    .icon_name("edit-copy-symbolic")
                    .tooltip_text("Copy code to clipboard")
                    .build();
                let qr_btn = Button::builder()
                    .icon_name("view-grid-symbolic")
                    .tooltip_text("Show backup QR code")
                    .build();
                let del_btn = Button::builder()
                    .icon_name("user-trash-symbolic")
                    .css_classes(["destructive-action"])
                    .tooltip_text("Delete account")
                    .build();

                actions_col.append(&copy_btn);
                actions_col.append(&qr_btn);
                actions_col.append(&del_btn);

                card.append(&info_col);
                card.append(&code_col);
                card.append(&actions_col);
                accounts_box.append(&card);

                // Actions
                {
                    let acc_c = acc.clone();
                    let status = status_lbl.clone();
                    copy_btn.connect_clicked(move |_| {
                        if let Ok((code, _)) = generate_code_at(&acc_c, current_unix_secs())
                            && let Some(display) = gdk::Display::default()
                        {
                            display.clipboard().set_text(&code);
                            let name = if acc_c.issuer.is_empty() {
                                &acc_c.account_name
                            } else {
                                &acc_c.issuer
                            };
                            status.set_label(&format!("Copied code for {name}"));
                        }
                    });
                }
                {
                    let acc_q = acc.clone();
                    let win = window.clone();
                    qr_btn.connect_clicked(move |_| show_backup_qr_modal(&win, &acc_q));
                }
                {
                    let store_d = store.clone();
                    let acc_id = acc.id;
                    let status = status_lbl.clone();
                    del_btn.connect_clicked(move |_| {
                        if let Err(e) = store_d.delete_account(acc_id) {
                            status.set_label(&format!("Delete failed: {e}"));
                        } else {
                            status.set_label("Deleted account");
                        }
                    });
                }

                row_handles.borrow_mut().push(RowHandle {
                    account: acc,
                    code_label,
                    timer_label,
                    progress_pct,
                    urgency,
                    progress_bar,
                });
            }

            refresh_after();
        }
    };

    rebuild_rows();

    {
        let rebuild = rebuild_rows.clone();
        auth_store.subscribe(rebuild);
    }
    {
        let rebuild = rebuild_rows;
        search_entry.connect_changed(move |_| rebuild());
    }

    AuthenticatorViewHandle {
        widget: root,
        refresh_fn,
    }
}

fn show_backup_qr_modal(parent: &ApplicationWindow, account: &OtpAccount) {
    let uri = build_otpauth_uri(account);

    let title = if account.issuer.is_empty() {
        format!("Backup QR — {}", account.account_name)
    } else {
        format!("Backup QR — {} ({})", account.issuer, account.account_name)
    };

    let dialog = Window::builder()
        .title(&title)
        .transient_for(parent)
        .modal(true)
        .default_width(340)
        .default_height(400)
        .build();

    let vbox = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(14)
        .margin_bottom(14)
        .margin_start(14)
        .margin_end(14)
        .build();

    let matrix_state: Rc<RefCell<Option<QrMatrix>>> = Rc::new(RefCell::new(None));
    let area = DrawingArea::builder()
        .hexpand(true)
        .vexpand(true)
        .content_width(280)
        .content_height(280)
        .css_classes(["qr-canvas-frame"])
        .build();
    {
        let m_ref = matrix_state.clone();
        area.set_draw_func(move |_, cr, w, h| {
            draw_qr_matrix(cr, w, h, m_ref.borrow().as_ref(), 4);
        });
    }

    let modal_status = Label::builder()
        .label("Generating QR...")
        .xalign(0.0)
        .css_classes(["dim-label"])
        .build();

    {
        let uri_bg = uri.clone();
        let m_ref = matrix_state;
        let area_c = area.clone();
        let st = modal_status.clone();
        bg::run_task(
            move || encode_qr_matrix(&uri_bg, EcLevelChoice::Medium),
            move |res| match res {
                Ok(m) => {
                    *m_ref.borrow_mut() = Some(m);
                    st.set_label("Scan with any authenticator app");
                    area_c.queue_draw();
                }
                Err(e) => st.set_label(&e),
            },
        );
    }

    let btn_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .halign(Align::End)
        .build();

    let copy_uri_btn = Button::builder()
        .label("Copy otpauth:// URI")
        .icon_name("edit-copy-symbolic")
        .build();
    let close_btn = Button::builder()
        .label("Close")
        .css_classes(["suggested-action"])
        .build();

    {
        let uri_c = uri;
        copy_uri_btn.connect_clicked(move |_| {
            if let Some(display) = gdk::Display::default() {
                display.clipboard().set_text(&uri_c);
            }
        });
    }
    {
        let dlg = dialog.clone();
        close_btn.connect_clicked(move |_| dlg.close());
    }

    btn_row.append(&copy_uri_btn);
    btn_row.append(&close_btn);

    vbox.append(&area);
    vbox.append(&modal_status);
    vbox.append(&btn_row);
    dialog.set_child(Some(&vbox));
    dialog.present();
}
