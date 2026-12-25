use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use chrono::{Datelike, Local, NaiveDate, Timelike};
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::{
    Align, ApplicationWindow, Box as GtkBox, Button, Calendar, CheckButton, DropDown, Entry,
    Grid, Label, ListBox, ListBoxRow, Orientation, Paned, ScrolledWindow, SelectionMode,
    SpinButton, Switch, TextView, ToggleButton, WrapMode, pango,
};

use crate::bg;
use crate::tools::calendar::{
    BootDaemonStatus, CalendarData, CalendarEvent, EventCategory, Recurrence,
    check_and_notify_default, default_calendar_path, disable_boot_daemon, enable_boot_daemon,
    events_for_date, load_calendar_data, marked_days_for_month, next_occurrence_from, parse_date,
    parse_time, query_boot_daemon_status, save_calendar_preserving_notified,
    send_test_notification, upcoming_occurrences, validate_event_fields,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AgendaFilter {
    SelectedDay,
    Upcoming7Days,
    All,
}

const REMINDER_OPTIONS: [&str; 6] = [
    "No reminder",
    "At event time",
    "5 min before",
    "15 min before",
    "30 min before",
    "1 hour before",
];

fn reminder_index_to_mins(idx: u32) -> Option<u32> {
    match idx {
        1 => Some(0),
        2 => Some(5),
        3 => Some(15),
        4 => Some(30),
        5 => Some(60),
        _ => None,
    }
}

fn reminder_mins_to_index(mins: Option<u32>) -> u32 {
    match mins {
        None => 0,
        Some(0) => 1,
        Some(1..=7) => 2,
        Some(8..=22) => 3,
        Some(23..=45) => 4,
        Some(_) => 5,
    }
}

fn reminder_short_label(mins: Option<u32>) -> Option<String> {
    mins.map(|m| {
        if m == 0 {
            "Notify at start".to_string()
        } else if m == 60 {
            "Notify 1h early".to_string()
        } else {
            format!("Notify {m}m early")
        }
    })
}

struct PlannerUi {
    calendar: Calendar,
    selected_date: Rc<Cell<NaiveDate>>,
    suppress_cal_signal: Rc<Cell<bool>>,
    filter_mode: Rc<Cell<AgendaFilter>>,
    editing_id: Rc<Cell<Option<u64>>>,
    data: Rc<RefCell<CalendarData>>,
    summary_date_label: Label,
    summary_counts_label: Label,
    summary_next_label: Label,
    agenda_heading: Label,
    agenda_list: ListBox,
    title_entry: Entry,
    date_entry: Entry,
    all_day_check: CheckButton,
    start_hour: SpinButton,
    start_min: SpinButton,
    has_end_check: CheckButton,
    end_hour: SpinButton,
    end_min: SpinButton,
    category_dd: DropDown,
    reminder_dd: DropDown,
    recurrence_dd: DropDown,
    notes_view: TextView,
    editor_title_label: Label,
    cancel_edit_btn: Button,
    boot_switch: Switch,
    suppress_switch_signal: Rc<Cell<bool>>,
    daemon_pill: Label,
    status_label: Label,
}

fn format_two_digit_spin(spin: &SpinButton) {
    spin.set_width_chars(2);
    spin.set_numeric(true);
    spin.connect_output(|s| {
        let val = s.value() as i32;
        s.set_text(&format!("{val:02}"));
        glib::Propagation::Stop
    });
}

fn clear_list_box(list: &ListBox) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
}

fn set_calendar_date(ui: &PlannerUi, date: NaiveDate) {
    ui.selected_date.set(date);
    if let Ok(dt) = glib::DateTime::from_local(
        date.year(),
        date.month() as i32,
        date.day() as i32,
        12,
        0,
        0.0,
    ) {
        ui.suppress_cal_signal.set(true);
        ui.calendar.select_day(&dt);
        ui.suppress_cal_signal.set(false);
    }
}

fn apply_daemon_status_ui(ui: &PlannerUi, status: &BootDaemonStatus) {
    ui.suppress_switch_signal.set(true);
    ui.boot_switch.set_active(status.enabled);
    ui.boot_switch.set_state(status.enabled);
    ui.suppress_switch_signal.set(false);

    ui.daemon_pill.remove_css_class("cal-daemon-on");
    ui.daemon_pill.remove_css_class("cal-daemon-off");
    if status.active && status.enabled {
        ui.daemon_pill.set_label("Daemon: Active (Boot)");
        ui.daemon_pill.add_css_class("cal-daemon-on");
    } else if status.enabled {
        ui.daemon_pill.set_label("Daemon: Boot Enabled");
        ui.daemon_pill.add_css_class("cal-daemon-on");
    } else {
        ui.daemon_pill.set_label("Daemon: Off");
        ui.daemon_pill.add_css_class("cal-daemon-off");
    }
    ui.daemon_pill.set_tooltip_text(Some(&status.detail));
}

fn persist_data_async(ui: &Rc<PlannerUi>, message: &str) {
    let snapshot = ui.data.borrow().clone();
    let path = default_calendar_path();
    let msg = message.to_string();
    let ui_weak = Rc::downgrade(ui);
    ui.status_label.set_label("Saving calendar...");
    bg::run_task(
        move || save_calendar_preserving_notified(&path, &snapshot),
        move |res| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            match res {
                Ok(()) => ui.status_label.set_label(&msg),
                Err(err) => ui.status_label.set_label(&format!("Save failed: {err}")),
            }
        },
    );
}

fn load_event_into_editor(ui: &PlannerUi, ev: &CalendarEvent) {
    ui.editing_id.set(Some(ev.id));
    ui.editor_title_label.set_label(&format!("Editing Event #{}", ev.id));
    ui.cancel_edit_btn.set_visible(true);
    ui.title_entry.set_text(&ev.title);
    ui.date_entry.set_text(&ev.date);
    ui.all_day_check.set_active(ev.all_day);

    if let Ok(t) = parse_time(&ev.start_time) {
        ui.start_hour.set_value(f64::from(t.hour()));
        ui.start_min.set_value(f64::from(t.minute()));
    } else {
        ui.start_hour.set_value(9.0);
        ui.start_min.set_value(0.0);
    }

    if let Some(end_str) = &ev.end_time
        && let Ok(end_t) = parse_time(end_str)
    {
        ui.has_end_check.set_active(true);
        ui.end_hour.set_value(f64::from(end_t.hour()));
        ui.end_min.set_value(f64::from(end_t.minute()));
    } else {
        ui.has_end_check.set_active(false);
        ui.end_hour.set_value(10.0);
        ui.end_min.set_value(0.0);
    }

    ui.category_dd.set_selected(ev.category.index());
    ui.reminder_dd
        .set_selected(reminder_mins_to_index(ev.remind_before_mins));
    ui.recurrence_dd.set_selected(ev.recurrence.index());
    ui.notes_view.buffer().set_text(&ev.notes);
}

fn reset_editor(ui: &PlannerUi) {
    ui.editing_id.set(None);
    ui.editor_title_label.set_label("New Planned Event");
    ui.cancel_edit_btn.set_visible(false);
    ui.title_entry.set_text("");
    ui.date_entry
        .set_text(&ui.selected_date.get().format("%Y-%m-%d").to_string());
    ui.all_day_check.set_active(false);
    ui.start_hour.set_value(9.0);
    ui.start_min.set_value(0.0);
    ui.has_end_check.set_active(false);
    ui.end_hour.set_value(10.0);
    ui.end_min.set_value(0.0);
    ui.category_dd.set_selected(0);
    ui.reminder_dd.set_selected(3); // 15 min before by default
    ui.recurrence_dd.set_selected(0);
    ui.notes_view.buffer().set_text("");
}

fn refresh_marks_and_summary(ui: &PlannerUi) {
    let dt = ui.calendar.date();
    let cal_year = dt.year();
    let cal_month = dt.month().clamp(1, 12) as u32;

    let data = ui.data.borrow();
    ui.calendar.clear_marks();
    for day in marked_days_for_month(&data.events, cal_year, cal_month) {
        ui.calendar.mark_day(day);
    }

    let sel = ui.selected_date.get();
    ui.summary_date_label
        .set_label(&sel.format("%A, %b %-d, %Y").to_string());

    let today = Local::now().date_naive();
    let day_count = events_for_date(&data.events, sel).len();
    let upcoming_count = upcoming_occurrences(&data.events, today, 7).len();
    let total_active = data.events.iter().filter(|e| !e.completed).count();

    ui.summary_counts_label.set_label(&format!(
        "Selected day: {day_count} · Next 7 days: {upcoming_count} · Active total: {total_active}"
    ));

    let next_item = data
        .events
        .iter()
        .filter(|e| !e.completed && e.remind_before_mins.is_some())
        .filter_map(|e| next_occurrence_from(e, today).map(|d| (d, e)))
        .min_by(|(da, ea), (db, eb)| {
            da.cmp(db).then_with(|| ea.start_time.cmp(&eb.start_time))
        });

    match next_item {
        Some((date, ev)) => {
            let time_part = if ev.all_day {
                "All day".to_string()
            } else {
                ev.start_time.clone()
            };
            ui.summary_next_label.set_label(&format!(
                "Next reminder: {} ({} {})",
                ev.title,
                date.format("%b %-d"),
                time_part
            ));
        }
        None => {
            ui.summary_next_label
                .set_label("Next reminder: None scheduled");
        }
    }
}

fn refresh_agenda(ui: &Rc<PlannerUi>) {
    refresh_marks_and_summary(ui);
    clear_list_box(&ui.agenda_list);

    let sel = ui.selected_date.get();
    let today = Local::now().date_naive();
    let filter = ui.filter_mode.get();

    let rows: Vec<(Option<NaiveDate>, CalendarEvent)> = {
        let data = ui.data.borrow();
        match filter {
            AgendaFilter::SelectedDay => {
                ui.agenda_heading
                    .set_label(&format!("Agenda for {}", sel.format("%A, %Y-%m-%d")));
                events_for_date(&data.events, sel)
                    .into_iter()
                    .map(|e| (None, e))
                    .collect()
            }
            AgendaFilter::Upcoming7Days => {
                ui.agenda_heading.set_label("Upcoming Events (Next 7 Days)");
                upcoming_occurrences(&data.events, today, 7)
                    .into_iter()
                    .map(|(d, e)| (Some(d), e))
                    .collect()
            }
            AgendaFilter::All => {
                ui.agenda_heading.set_label("All Planned Events");
                let mut all = data.events.clone();
                all.sort_by(|a, b| {
                    a.date
                        .cmp(&b.date)
                        .then_with(|| b.all_day.cmp(&a.all_day))
                        .then_with(|| a.start_time.cmp(&b.start_time))
                });
                all.into_iter().map(|e| (None, e)).collect()
            }
        }
    };

    if rows.is_empty() {
        let empty = Label::builder()
            .label("No planned events for this view. Add one below!")
            .css_classes(["dim-label"])
            .margin_top(24)
            .margin_bottom(24)
            .build();
        let row = ListBoxRow::builder()
            .child(&empty)
            .selectable(false)
            .activatable(false)
            .build();
        ui.agenda_list.append(&row);
        return;
    }

    for (occ_date, ev) in rows {
        let row_box = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(10)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(10)
            .margin_end(10)
            .css_classes(["panel-card"])
            .build();

        let done_check = CheckButton::builder()
            .active(ev.completed)
            .valign(Align::Center)
            .tooltip_text("Mark completed")
            .build();
        let event_id = ev.id;
        {
            let ui_weak = Rc::downgrade(ui);
            done_check.connect_toggled(move |chk| {
                let Some(ui) = ui_weak.upgrade() else {
                    return;
                };
                let is_done = chk.is_active();
                {
                    let mut data = ui.data.borrow_mut();
                    if let Some(target) = data.events.iter_mut().find(|e| e.id == event_id) {
                        target.completed = is_done;
                        if !is_done {
                            target.last_notified_date = None;
                        }
                    }
                }
                refresh_agenda(&ui);
                persist_data_async(
                    &ui,
                    if is_done {
                        "Marked event completed"
                    } else {
                        "Marked event active"
                    },
                );
            });
        }
        row_box.append(&done_check);

        let time_str = if ev.all_day {
            "All day".to_string()
        } else if let Some(end) = &ev.end_time {
            format!("{}–{}", ev.start_time, end)
        } else {
            ev.start_time.clone()
        };
        let when_text = match filter {
            AgendaFilter::SelectedDay => time_str,
            AgendaFilter::Upcoming7Days => {
                let d = occ_date
                    .map(|d| d.format("%m-%d").to_string())
                    .unwrap_or_else(|| ev.date.clone());
                format!("{d}  {time_str}")
            }
            AgendaFilter::All => format!("{}  {time_str}", ev.date),
        };
        let time_lbl = Label::builder()
            .label(&when_text)
            .xalign(0.0)
            .valign(Align::Center)
            .css_classes(["mono-value", "time-readout"])
            .build();
        row_box.append(&time_lbl);

        let mid_box = GtkBox::builder()
            .orientation(Orientation::Vertical)
            .spacing(3)
            .hexpand(true)
            .valign(Align::Center)
            .build();

        let top_line = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(6)
            .build();

        let title_lbl = Label::builder()
            .label(&ev.title)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        if ev.completed {
            title_lbl.add_css_class("cal-event-done");
        }
        top_line.append(&title_lbl);

        let cat_lbl = Label::builder()
            .label(ev.category.label())
            .css_classes(["badge-pill", ev.category.css_class()])
            .build();
        top_line.append(&cat_lbl);

        if ev.recurrence != Recurrence::None {
            let rec_lbl = Label::builder()
                .label(ev.recurrence.label())
                .css_classes(["badge-pill"])
                .build();
            top_line.append(&rec_lbl);
        }

        if let Some(rem) = reminder_short_label(ev.remind_before_mins) {
            let rem_lbl = Label::builder()
                .label(&rem)
                .css_classes(["badge-pill", "dim-label"])
                .build();
            top_line.append(&rem_lbl);
        }

        mid_box.append(&top_line);

        let trimmed_notes = ev.notes.trim();
        if !trimmed_notes.is_empty() {
            let notes_lbl = Label::builder()
                .label(trimmed_notes)
                .xalign(0.0)
                .ellipsize(pango::EllipsizeMode::End)
                .css_classes(["dim-label"])
                .build();
            mid_box.append(&notes_lbl);
        }

        row_box.append(&mid_box);

        let edit_btn = Button::builder()
            .icon_name("document-edit-symbolic")
            .tooltip_text("Edit event")
            .valign(Align::Center)
            .build();
        {
            let ui_weak = Rc::downgrade(ui);
            let ev_clone = ev.clone();
            edit_btn.connect_clicked(move |_| {
                if let Some(ui) = ui_weak.upgrade() {
                    load_event_into_editor(&ui, &ev_clone);
                    ui.title_entry.grab_focus();
                }
            });
        }

        let delete_btn = Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Delete event")
            .css_classes(["destructive-action"])
            .valign(Align::Center)
            .build();
        {
            let ui_weak = Rc::downgrade(ui);
            delete_btn.connect_clicked(move |_| {
                let Some(ui) = ui_weak.upgrade() else {
                    return;
                };
                {
                    let mut data = ui.data.borrow_mut();
                    data.events.retain(|e| e.id != event_id);
                }
                if ui.editing_id.get() == Some(event_id) {
                    reset_editor(&ui);
                }
                refresh_agenda(&ui);
                persist_data_async(&ui, "Deleted planned event");
            });
        }

        row_box.append(&edit_btn);
        row_box.append(&delete_btn);

        let row = ListBoxRow::builder()
            .child(&row_box)
            .selectable(false)
            .activatable(false)
            .build();
        ui.agenda_list.append(&row);
    }
}

pub fn build_calendar_view(window: &ApplicationWindow) -> GtkBox {
    let today = Local::now().date_naive();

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

    let today_btn = Button::builder()
        .label("Today")
        .icon_name("go-home-symbolic")
        .tooltip_text("Jump to today")
        .build();

    let new_btn = Button::builder()
        .label("+ New Event")
        .css_classes(["suggested-action"])
        .build();

    let filter_box = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .css_classes(["linked"])
        .build();
    let filter_day_btn = ToggleButton::builder().label("Selected Day").active(true).build();
    let filter_week_btn = ToggleButton::builder()
        .label("Upcoming (7d)")
        .group(&filter_day_btn)
        .build();
    let filter_all_btn = ToggleButton::builder()
        .label("All")
        .group(&filter_day_btn)
        .build();
    filter_box.append(&filter_day_btn);
    filter_box.append(&filter_week_btn);
    filter_box.append(&filter_all_btn);

    let spacer = GtkBox::builder().hexpand(true).build();

    let test_notify_btn = Button::builder()
        .label("Test Notify")
        .icon_name("preferences-system-notifications-symbolic")
        .tooltip_text("Send a test desktop reminder notification")
        .build();

    let boot_label = Label::builder()
        .label("Start on Boot:")
        .valign(Align::Center)
        .css_classes(["dim-label"])
        .build();
    let boot_switch = Switch::builder()
        .valign(Align::Center)
        .tooltip_text("Run lightweight background reminder checker automatically at system boot")
        .build();

    let daemon_pill = Label::builder()
        .label("Daemon: Checking...")
        .css_classes(["badge-pill"])
        .valign(Align::Center)
        .build();

    toolbar.append(&today_btn);
    toolbar.append(&new_btn);
    toolbar.append(&filter_box);
    toolbar.append(&spacer);
    toolbar.append(&test_notify_btn);
    toolbar.append(&boot_label);
    toolbar.append(&boot_switch);
    toolbar.append(&daemon_pill);

    // --- Left Pane: Calendar + Summary ---
    let left_pane = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(8)
        .width_request(330)
        .build();

    let calendar = Calendar::new();
    calendar.set_show_day_names(true);
    calendar.set_show_heading(true);
    calendar.set_show_week_numbers(true);

    let summary_card = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(6)
        .css_classes(["panel-card"])
        .build();
    let summary_date_label = Label::builder()
        .label(today.format("%A, %b %-d, %Y").to_string())
        .xalign(0.0)
        .css_classes(["title"])
        .build();
    let summary_counts_label = Label::builder()
        .label("Loading events...")
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    let summary_next_label = Label::builder()
        .label("Next reminder: None scheduled")
        .xalign(0.0)
        .wrap(true)
        .build();
    let storage_note = Label::builder()
        .label("Local planner + boot background reminder runner (~/.config/aurora-toolbox/calendar.json)")
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label", "caption"])
        .build();

    summary_card.append(&summary_date_label);
    summary_card.append(&summary_counts_label);
    summary_card.append(&summary_next_label);
    summary_card.append(&storage_note);

    left_pane.append(&calendar);
    left_pane.append(&summary_card);

    // --- Right Pane: Agenda List + Event Editor ---
    let right_pane = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(8)
        .margin_end(12)
        .hexpand(true)
        .vexpand(true)
        .build();

    let agenda_heading = Label::builder()
        .label(format!("Agenda for {}", today.format("%A, %Y-%m-%d")))
        .xalign(0.0)
        .css_classes(["title"])
        .build();

    let agenda_list = ListBox::builder()
        .selection_mode(SelectionMode::None)
        .build();

    let agenda_scroller = ScrolledWindow::builder()
        .vexpand(true)
        .hexpand(true)
        .min_content_height(220)
        .child(&agenda_list)
        .build();

    // Event Editor Card
    let editor_card = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(8)
        .css_classes(["panel-card"])
        .build();

    let editor_header = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();
    let editor_title_label = Label::builder()
        .label("New Planned Event")
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["heading"])
        .build();
    let cancel_edit_btn = Button::builder()
        .label("Cancel Edit")
        .visible(false)
        .build();
    editor_header.append(&editor_title_label);
    editor_header.append(&cancel_edit_btn);

    let grid = Grid::builder()
        .column_spacing(10)
        .row_spacing(8)
        .build();

    let title_entry = Entry::builder()
        .placeholder_text("Event title (e.g. Weekly Release Review)")
        .hexpand(true)
        .build();

    let date_entry = Entry::builder()
        .text(today.format("%Y-%m-%d").to_string())
        .placeholder_text("YYYY-MM-DD")
        .width_chars(12)
        .build();

    let all_day_check = CheckButton::builder()
        .label("All-day")
        .valign(Align::Center)
        .build();

    let start_hour = SpinButton::with_range(0.0, 23.0, 1.0);
    start_hour.set_value(9.0);
    format_two_digit_spin(&start_hour);
    let start_min = SpinButton::with_range(0.0, 59.0, 5.0);
    start_min.set_value(0.0);
    format_two_digit_spin(&start_min);

    let has_end_check = CheckButton::builder()
        .label("End:")
        .valign(Align::Center)
        .build();
    let end_hour = SpinButton::with_range(0.0, 23.0, 1.0);
    end_hour.set_value(10.0);
    format_two_digit_spin(&end_hour);
    let end_min = SpinButton::with_range(0.0, 59.0, 5.0);
    end_min.set_value(0.0);
    format_two_digit_spin(&end_min);

    let time_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(6)
        .build();
    time_row.append(&all_day_check);
    time_row.append(&Label::new(Some("Start:")));
    time_row.append(&start_hour);
    time_row.append(&Label::new(Some(":")));
    time_row.append(&start_min);
    time_row.append(&has_end_check);
    time_row.append(&end_hour);
    time_row.append(&Label::new(Some(":")));
    time_row.append(&end_min);

    let cat_labels: Vec<&str> = EventCategory::ALL.iter().map(|c| c.label()).collect();
    let category_dd = DropDown::from_strings(&cat_labels);
    let reminder_dd = DropDown::from_strings(&REMINDER_OPTIONS);
    reminder_dd.set_selected(3);
    let rec_labels: Vec<&str> = Recurrence::ALL.iter().map(|r| r.label()).collect();
    let recurrence_dd = DropDown::from_strings(&rec_labels);

    let opts_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();
    opts_row.append(&Label::new(Some("Category:")));
    opts_row.append(&category_dd);
    opts_row.append(&Label::new(Some("Remind:")));
    opts_row.append(&reminder_dd);
    opts_row.append(&Label::new(Some("Repeat:")));
    opts_row.append(&recurrence_dd);

    let notes_view = TextView::builder()
        .wrap_mode(WrapMode::WordChar)
        .top_margin(6)
        .bottom_margin(6)
        .left_margin(8)
        .right_margin(8)
        .build();
    let notes_scroll = ScrolledWindow::builder()
        .min_content_height(64)
        .max_content_height(96)
        .hexpand(true)
        .child(&notes_view)
        .build();

    let save_btn = Button::builder()
        .label("Save Event")
        .css_classes(["suggested-action"])
        .build();
    let clear_btn = Button::builder().label("Clear").build();

    let action_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .halign(Align::End)
        .build();
    action_row.append(&clear_btn);
    action_row.append(&save_btn);

    grid.attach(&Label::builder().label("Title:").xalign(0.0).build(), 0, 0, 1, 1);
    grid.attach(&title_entry, 1, 0, 1, 1);
    grid.attach(&date_entry, 2, 0, 1, 1);

    grid.attach(&Label::builder().label("Time:").xalign(0.0).build(), 0, 1, 1, 1);
    grid.attach(&time_row, 1, 1, 2, 1);

    grid.attach(&Label::builder().label("Options:").xalign(0.0).build(), 0, 2, 1, 1);
    grid.attach(&opts_row, 1, 2, 2, 1);

    grid.attach(&Label::builder().label("Notes:").xalign(0.0).valign(Align::Start).build(), 0, 3, 1, 1);
    grid.attach(&notes_scroll, 1, 3, 2, 1);

    editor_card.append(&editor_header);
    editor_card.append(&grid);
    editor_card.append(&action_row);

    right_pane.append(&agenda_heading);
    right_pane.append(&agenda_scroller);
    right_pane.append(&editor_card);

    let paned = Paned::builder()
        .orientation(Orientation::Horizontal)
        .start_child(&left_pane)
        .end_child(&right_pane)
        .position(340)
        .resize_start_child(false)
        .shrink_start_child(false)
        .resize_end_child(true)
        .shrink_end_child(false)
        .hexpand(true)
        .vexpand(true)
        .build();

    let status_bar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .css_classes(["status-bar"])
        .build();
    let status_label = Label::builder()
        .label("Ready")
        .xalign(0.0)
        .hexpand(true)
        .build();
    status_bar.append(&status_label);

    root.append(&toolbar);
    root.append(&paned);
    root.append(&status_bar);

    let ui = Rc::new(PlannerUi {
        calendar,
        selected_date: Rc::new(Cell::new(today)),
        suppress_cal_signal: Rc::new(Cell::new(false)),
        filter_mode: Rc::new(Cell::new(AgendaFilter::SelectedDay)),
        editing_id: Rc::new(Cell::new(None)),
        data: Rc::new(RefCell::new(CalendarData::default())),
        summary_date_label,
        summary_counts_label,
        summary_next_label,
        agenda_heading,
        agenda_list,
        title_entry,
        date_entry,
        all_day_check,
        start_hour,
        start_min,
        has_end_check,
        end_hour,
        end_min,
        category_dd,
        reminder_dd,
        recurrence_dd,
        notes_view,
        editor_title_label,
        cancel_edit_btn,
        boot_switch,
        suppress_switch_signal: Rc::new(Cell::new(false)),
        daemon_pill,
        status_label,
    });

    // Sync time spin sensitivity with all-day / end-time checkboxes
    {
        let ui_weak = Rc::downgrade(&ui);
        let update_time_sensitivity = move || {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let all_day = ui.all_day_check.is_active();
            let has_end = ui.has_end_check.is_active();
            ui.start_hour.set_sensitive(!all_day);
            ui.start_min.set_sensitive(!all_day);
            ui.has_end_check.set_sensitive(!all_day);
            ui.end_hour.set_sensitive(!all_day && has_end);
            ui.end_min.set_sensitive(!all_day && has_end);
        };
        let updater1 = update_time_sensitivity.clone();
        ui.all_day_check.connect_toggled(move |_| updater1());
        let updater2 = update_time_sensitivity.clone();
        ui.has_end_check.connect_toggled(move |_| updater2());
        update_time_sensitivity();
    }

    // Calendar date selection & month navigation
    {
        let ui_weak = Rc::downgrade(&ui);
        ui.calendar.connect_day_selected(move |cal| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            if ui.suppress_cal_signal.get() {
                return;
            }
            let dt = cal.date();
            if let Some(d) = NaiveDate::from_ymd_opt(
                dt.year(),
                dt.month().clamp(1, 12) as u32,
                dt.day_of_month().clamp(1, 31) as u32,
            ) {
                ui.selected_date.set(d);
                if ui.editing_id.get().is_none() {
                    ui.date_entry.set_text(&d.format("%Y-%m-%d").to_string());
                }
                refresh_agenda(&ui);
            }
        });
    }
    macro_rules! connect_cal_nav {
        ($method:ident) => {{
            let ui_weak = Rc::downgrade(&ui);
            ui.calendar.$method(move |_| {
                if let Some(ui) = ui_weak.upgrade() {
                    refresh_marks_and_summary(&ui);
                }
            });
        }};
    }
    connect_cal_nav!(connect_next_month);
    connect_cal_nav!(connect_prev_month);
    connect_cal_nav!(connect_next_year);
    connect_cal_nav!(connect_prev_year);

    // Today & + New Event buttons
    {
        let ui_weak = Rc::downgrade(&ui);
        today_btn.connect_clicked(move |_| {
            if let Some(ui) = ui_weak.upgrade() {
                let now_date = Local::now().date_naive();
                set_calendar_date(&ui, now_date);
                if ui.editing_id.get().is_none() {
                    ui.date_entry
                        .set_text(&now_date.format("%Y-%m-%d").to_string());
                }
                refresh_agenda(&ui);
            }
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        new_btn.connect_clicked(move |_| {
            if let Some(ui) = ui_weak.upgrade() {
                reset_editor(&ui);
                ui.title_entry.grab_focus();
            }
        });
    }

    // Filter buttons
    {
        let ui_weak = Rc::downgrade(&ui);
        filter_day_btn.connect_toggled(move |btn| {
            if btn.is_active()
                && let Some(ui) = ui_weak.upgrade()
            {
                ui.filter_mode.set(AgendaFilter::SelectedDay);
                refresh_agenda(&ui);
            }
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        filter_week_btn.connect_toggled(move |btn| {
            if btn.is_active()
                && let Some(ui) = ui_weak.upgrade()
            {
                ui.filter_mode.set(AgendaFilter::Upcoming7Days);
                refresh_agenda(&ui);
            }
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        filter_all_btn.connect_toggled(move |btn| {
            if btn.is_active()
                && let Some(ui) = ui_weak.upgrade()
            {
                ui.filter_mode.set(AgendaFilter::All);
                refresh_agenda(&ui);
            }
        });
    }

    // Test Notification button
    {
        let ui_weak = Rc::downgrade(&ui);
        test_notify_btn.connect_clicked(move |_| {
            if let Some(ui) = ui_weak.upgrade() {
                ui.status_label.set_label("Sending test notification...");
            }
            let ui_weak2 = ui_weak.clone();
            bg::run_task(send_test_notification, move |res| {
                let Some(ui) = ui_weak2.upgrade() else {
                    return;
                };
                match res {
                    Ok(()) => ui.status_label.set_label("Test notification sent"),
                    Err(err) => ui.status_label.set_label(&format!("Notify failed: {err}")),
                }
            });
        });
    }

    // Start on Boot switch
    {
        let ui_weak = Rc::downgrade(&ui);
        ui.boot_switch.connect_state_set(move |_, enabled| {
            let Some(ui) = ui_weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if ui.suppress_switch_signal.get() {
                return glib::Propagation::Proceed;
            }
            ui.data.borrow_mut().auto_start_daemon = enabled;
            ui.status_label.set_label(if enabled {
                "Enabling boot reminder daemon..."
            } else {
                "Disabling boot reminder daemon..."
            });
            let snapshot = ui.data.borrow().clone();
            let path = default_calendar_path();
            let ui_weak2 = Rc::downgrade(&ui);
            bg::run_task(
                move || {
                    save_calendar_preserving_notified(&path, &snapshot)?;
                    if enabled {
                        enable_boot_daemon()
                    } else {
                        disable_boot_daemon()
                    }
                },
                move |res| {
                    let Some(ui) = ui_weak2.upgrade() else {
                        return;
                    };
                    match res {
                        Ok(status) => {
                            apply_daemon_status_ui(&ui, &status);
                            ui.status_label.set_label(&status.detail);
                        }
                        Err(err) => {
                            ui.status_label
                                .set_label(&format!("Boot daemon update failed: {err}"));
                        }
                    }
                },
            );
            glib::Propagation::Proceed
        });
    }

    // Editor Clear / Cancel / Save buttons
    {
        let ui_weak = Rc::downgrade(&ui);
        clear_btn.connect_clicked(move |_| {
            if let Some(ui) = ui_weak.upgrade() {
                reset_editor(&ui);
            }
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        ui.cancel_edit_btn.connect_clicked(move |_| {
            if let Some(ui) = ui_weak.upgrade() {
                reset_editor(&ui);
            }
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        save_btn.connect_clicked(move |_| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let title_raw = ui.title_entry.text();
            let date_raw = ui.date_entry.text();
            let all_day = ui.all_day_check.is_active();
            let start_str = format!(
                "{:02}:{:02}",
                ui.start_hour.value() as u32,
                ui.start_min.value() as u32
            );
            let end_opt = if !all_day && ui.has_end_check.is_active() {
                Some(format!(
                    "{:02}:{:02}",
                    ui.end_hour.value() as u32,
                    ui.end_min.value() as u32
                ))
            } else {
                None
            };

            let (title, date, start_time, end_time) = match validate_event_fields(
                title_raw.as_str(),
                date_raw.as_str(),
                all_day,
                &start_str,
                end_opt.as_deref(),
            ) {
                Ok(v) => v,
                Err(err) => {
                    ui.status_label.set_label(&err);
                    return;
                }
            };

            let buf = ui.notes_view.buffer();
            let (s_it, e_it) = buf.bounds();
            let notes = buf.text(&s_it, &e_it, false).to_string();

            let category = EventCategory::from_index(ui.category_dd.selected());
            let remind_before_mins = reminder_index_to_mins(ui.reminder_dd.selected());
            let recurrence = Recurrence::from_index(ui.recurrence_dd.selected());

            let status_msg = {
                let mut data = ui.data.borrow_mut();
                if let Some(edit_id) = ui.editing_id.get() {
                    if let Some(existing) = data.events.iter_mut().find(|e| e.id == edit_id) {
                        existing.title = title;
                        existing.date = date.clone();
                        existing.all_day = all_day;
                        existing.start_time = start_time;
                        existing.end_time = end_time;
                        existing.category = category;
                        existing.notes = notes;
                        existing.remind_before_mins = remind_before_mins;
                        existing.recurrence = recurrence;
                        existing.last_notified_date = None;
                    }
                    "Updated planned event".to_string()
                } else {
                    let next_id = data.events.iter().map(|e| e.id).max().unwrap_or(0) + 1;
                    data.events.push(CalendarEvent {
                        id: next_id,
                        title,
                        date: date.clone(),
                        all_day,
                        start_time,
                        end_time,
                        category,
                        notes,
                        remind_before_mins,
                        recurrence,
                        completed: false,
                        last_notified_date: None,
                    });
                    "Saved planned event".to_string()
                }
            };

            if let Ok(parsed) = parse_date(&date) {
                set_calendar_date(&ui, parsed);
            }
            reset_editor(&ui);
            refresh_agenda(&ui);
            persist_data_async(&ui, &status_msg);
        });
    }

    // Initial background load + auto-enable boot daemon if configured
    {
        let ui_weak = Rc::downgrade(&ui);
        let path = default_calendar_path();
        ui.status_label
            .set_label("Loading calendar & checking boot reminder service...");
        bg::run_task(
            move || {
                let data = load_calendar_data(&path)?;
                let mut status = query_boot_daemon_status();
                if data.auto_start_daemon && (!status.enabled || !status.active)
                    && let Ok(updated) = enable_boot_daemon()
                {
                    status = updated;
                }
                Ok((data, status))
            },
            move |res| {
                let Some(ui) = ui_weak.upgrade() else {
                    return;
                };
                match res {
                    Ok((loaded, status)) => {
                        *ui.data.borrow_mut() = loaded;
                        apply_daemon_status_ui(&ui, &status);
                        refresh_agenda(&ui);
                        ui.status_label.set_label(&format!("Ready · {}", status.detail));
                    }
                    Err(err) => {
                        ui.status_label
                            .set_label(&format!("Calendar load error: {err}"));
                    }
                }
            },
        );
    }

    // In-app fallback reminder check every 20s (synchronized via calendar.lock so daemon & GUI never double-notify)
    {
        let ui_weak = Rc::downgrade(&ui);
        glib::timeout_add_local(Duration::from_secs(20), move || {
            let Some(_ui) = ui_weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let ui_weak_done = ui_weak.clone();
            bg::run_task(
                move || {
                    let due = check_and_notify_default()?;
                    if due.is_empty() {
                        Ok(None)
                    } else {
                        let reloaded = load_calendar_data(&default_calendar_path())?;
                        Ok(Some((due.len(), reloaded)))
                    }
                },
                move |res| {
                    let Some(ui) = ui_weak_done.upgrade() else {
                        return;
                    };
                    if let Ok(Some((count, reloaded))) = res {
                        *ui.data.borrow_mut() = reloaded;
                        refresh_agenda(&ui);
                        ui.status_label.set_label(&format!(
                            "Delivered {count} reminder notification(s)"
                        ));
                    }
                },
            );
            glib::ControlFlow::Continue
        });
    }

    let ui_keep = RefCell::new(Some(ui));
    window.connect_destroy(move |_| {
        ui_keep.borrow_mut().take();
    });

    root
}
