use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{
    Align, ApplicationWindow, Box as GtkBox, Button, CheckButton, DropDown, Entry, Grid, Label,
    ListBox, ListBoxRow, Orientation, Paned, ScrolledWindow, SelectionMode, TextView, ToggleButton,
    WrapMode, pango,
};

use crate::bg;
use crate::tools::tasks::{
    TaskFilter, TaskItem, TaskPriority, TaskQueueData, TaskStatus, clear_completed,
    default_tasks_path, delete_task, enqueue_task, filter_tasks, load_tasks_data, move_task_down,
    move_task_to_top, move_task_up, next_unfinished_task, queue_stats, save_tasks_data,
    set_task_status, sort_unfinished_by_priority, update_task,
};

struct TasksUi {
    filter_mode: Rc<Cell<TaskFilter>>,
    search_query: Rc<RefCell<String>>,
    editing_id: Rc<Cell<Option<u64>>>,
    data: Rc<RefCell<TaskQueueData>>,
    kpi_unfinished_val: Label,
    kpi_progress_val: Label,
    kpi_blocked_val: Label,
    kpi_done_val: Label,
    up_next_title: Label,
    up_next_meta: Label,
    up_next_action_btn: Button,
    up_next_done_btn: Button,
    up_next_id: Rc<Cell<Option<u64>>>,
    quick_title_entry: Entry,
    quick_tag_entry: Entry,
    quick_prio_dd: DropDown,
    quick_front_check: CheckButton,
    queue_list: ListBox,
    editor_heading: Label,
    cancel_edit_btn: Button,
    edit_title_entry: Entry,
    edit_tag_entry: Entry,
    edit_status_dd: DropDown,
    edit_prio_dd: DropDown,
    edit_notes_view: TextView,
    edit_meta_label: Label,
    status_label: Label,
}

fn clear_list_box(list: &ListBox) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
}

fn persist_tasks_async(ui: &Rc<TasksUi>, message: &str) {
    let snapshot = ui.data.borrow().clone();
    let path = default_tasks_path();
    let msg = message.to_string();
    let ui_weak = Rc::downgrade(ui);
    ui.status_label.set_label("Saving job queue...");
    bg::run_task(
        move || save_tasks_data(&path, &snapshot),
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

fn reset_editor(ui: &TasksUi) {
    ui.editing_id.set(None);
    ui.editor_heading.set_label("Add Detailed Job");
    ui.cancel_edit_btn.set_visible(false);
    ui.edit_title_entry.set_text("");
    ui.edit_tag_entry.set_text("");
    ui.edit_status_dd.set_selected(TaskStatus::Queued.index());
    ui.edit_prio_dd.set_selected(TaskPriority::Normal.index());
    ui.edit_notes_view.buffer().set_text("");
    ui.edit_meta_label
        .set_label("New job will be appended to the unfinished queue");
}

fn load_task_into_editor(ui: &TasksUi, task: &TaskItem) {
    ui.editing_id.set(Some(task.id));
    ui.editor_heading.set_label(&format!("Editing Job #{}", task.id));
    ui.cancel_edit_btn.set_visible(true);
    ui.edit_title_entry.set_text(&task.title);
    ui.edit_tag_entry.set_text(&task.tag);
    ui.edit_status_dd.set_selected(task.status.index());
    ui.edit_prio_dd.set_selected(task.priority.index());
    ui.edit_notes_view.buffer().set_text(&task.notes);
    let meta = match &task.completed_at {
        Some(done_at) => format!("Created: {} · Completed: {done_at}", task.created_at),
        None => format!("Created: {}", task.created_at),
    };
    ui.edit_meta_label.set_label(&meta);
}

fn refresh_summary_and_up_next(ui: &TasksUi) {
    let data = ui.data.borrow();
    let stats = queue_stats(&data.tasks);
    ui.kpi_unfinished_val
        .set_label(&stats.unfinished().to_string());
    ui.kpi_progress_val
        .set_label(&stats.in_progress.to_string());
    ui.kpi_blocked_val.set_label(&stats.blocked.to_string());
    ui.kpi_done_val.set_label(&stats.done.to_string());

    if let Some(next_job) = next_unfinished_task(&data.tasks) {
        ui.up_next_id.set(Some(next_job.id));
        ui.up_next_title.set_label(&next_job.title);
        let tag_suffix = if next_job.tag.is_empty() {
            String::new()
        } else {
            format!(" · #{}", next_job.tag)
        };
        ui.up_next_meta.set_label(&format!(
            "{} · {}{}",
            next_job.status.label(),
            next_job.priority.label(),
            tag_suffix
        ));
        ui.up_next_action_btn.set_sensitive(true);
        ui.up_next_done_btn.set_sensitive(true);
        if next_job.status == TaskStatus::InProgress {
            ui.up_next_action_btn.set_label("Pause");
            ui.up_next_action_btn
                .set_tooltip_text(Some("Move active job back to Queued"));
        } else {
            ui.up_next_action_btn.set_label("Start");
            ui.up_next_action_btn
                .set_tooltip_text(Some("Mark top job In Progress"));
        }
    } else {
        ui.up_next_id.set(None);
        ui.up_next_title.set_label("Queue clear");
        ui.up_next_meta.set_label("No unfinished jobs waiting");
        ui.up_next_action_btn.set_label("Start");
        ui.up_next_action_btn.set_sensitive(false);
        ui.up_next_done_btn.set_sensitive(false);
    }
}

fn refresh_queue(ui: &Rc<TasksUi>) {
    refresh_summary_and_up_next(ui);
    clear_list_box(&ui.queue_list);

    let filter = ui.filter_mode.get();
    let query = ui.search_query.borrow().clone();
    let rows: Vec<(Option<usize>, TaskItem)> = {
        let data = ui.data.borrow();
        filter_tasks(&data.tasks, filter, &query)
            .into_iter()
            .map(|(pos, t)| (pos, t.clone()))
            .collect()
    };

    if rows.is_empty() {
        let msg = if query.trim().is_empty() {
            match filter {
                TaskFilter::Queue => "No unfinished jobs in queue. Enqueue one above!",
                TaskFilter::InProgress => "No jobs currently In Progress.",
                TaskFilter::Done => "No completed jobs yet.",
                TaskFilter::All => "Your task queue is empty.",
            }
        } else {
            "No jobs match your search filter."
        };
        let empty = Label::builder()
            .label(msg)
            .css_classes(["dim-label"])
            .margin_top(28)
            .margin_bottom(28)
            .build();
        let row = ListBoxRow::builder()
            .child(&empty)
            .selectable(false)
            .activatable(false)
            .build();
        ui.queue_list.append(&row);
        return;
    }

    let only_unfinished_moves = filter == TaskFilter::Queue;

    for (queue_pos, task) in rows {
        let task_id = task.id;
        let row_box = GtkBox::builder()
            .orientation(Orientation::Horizontal)
            .spacing(8)
            .margin_top(5)
            .margin_bottom(5)
            .margin_start(8)
            .margin_end(8)
            .css_classes(["panel-card"])
            .build();

        let pos_text = match queue_pos {
            Some(n) => format!("#{n}"),
            None => "✓".to_string(),
        };
        let pos_lbl = Label::builder()
            .label(pos_text)
            .xalign(0.5)
            .width_chars(3)
            .valign(Align::Center)
            .css_classes(["mono-value", "badge-pill"])
            .build();
        row_box.append(&pos_lbl);

        let done_check = CheckButton::builder()
            .active(task.status == TaskStatus::Done)
            .valign(Align::Center)
            .tooltip_text("Toggle completed")
            .build();
        {
            let ui_weak = Rc::downgrade(ui);
            done_check.connect_toggled(move |chk| {
                let Some(ui) = ui_weak.upgrade() else {
                    return;
                };
                let next_status = if chk.is_active() {
                    TaskStatus::Done
                } else {
                    TaskStatus::Queued
                };
                {
                    let mut data = ui.data.borrow_mut();
                    set_task_status(&mut data, task_id, next_status);
                }
                refresh_queue(&ui);
                persist_tasks_async(
                    &ui,
                    if next_status == TaskStatus::Done {
                        "Completed job"
                    } else {
                        "Re-queued job"
                    },
                );
            });
        }
        row_box.append(&done_check);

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
            .label(&task.title)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        if task.status == TaskStatus::Done {
            title_lbl.add_css_class("task-done-title");
        }
        top_line.append(&title_lbl);

        let status_lbl = Label::builder()
            .label(task.status.label())
            .css_classes(["badge-pill", task.status.css_class()])
            .build();
        top_line.append(&status_lbl);

        let prio_lbl = Label::builder()
            .label(task.priority.label())
            .css_classes(["badge-pill", task.priority.css_class()])
            .build();
        top_line.append(&prio_lbl);

        if !task.tag.is_empty() {
            let tag_lbl = Label::builder()
                .label(format!("#{}", task.tag))
                .css_classes(["badge-pill", "dim-label"])
                .build();
            top_line.append(&tag_lbl);
        }

        mid_box.append(&top_line);

        let first_note_line = task.notes.lines().next().unwrap_or("").trim();
        if !first_note_line.is_empty() {
            let note_lbl = Label::builder()
                .label(first_note_line)
                .xalign(0.0)
                .ellipsize(pango::EllipsizeMode::End)
                .css_classes(["dim-label"])
                .build();
            mid_box.append(&note_lbl);
        }

        row_box.append(&mid_box);

        if task.status != TaskStatus::Done {
            let is_active = task.status == TaskStatus::InProgress;
            let state_btn = Button::builder()
                .icon_name(if is_active {
                    "media-playback-pause-symbolic"
                } else {
                    "media-playback-start-symbolic"
                })
                .tooltip_text(if is_active {
                    "Pause (back to Queued)"
                } else {
                    "Start (In Progress)"
                })
                .valign(Align::Center)
                .build();
            {
                let ui_weak = Rc::downgrade(ui);
                state_btn.connect_clicked(move |_| {
                    let Some(ui) = ui_weak.upgrade() else {
                        return;
                    };
                    let target = if is_active {
                        TaskStatus::Queued
                    } else {
                        TaskStatus::InProgress
                    };
                    {
                        let mut data = ui.data.borrow_mut();
                        set_task_status(&mut data, task_id, target);
                    }
                    refresh_queue(&ui);
                    persist_tasks_async(
                        &ui,
                        if is_active {
                            "Paused job back to queue"
                        } else {
                            "Started job"
                        },
                    );
                });
            }
            row_box.append(&state_btn);
        }

        let top_btn = Button::builder()
            .icon_name("go-top-symbolic")
            .tooltip_text("Move to top of queue")
            .valign(Align::Center)
            .build();
        {
            let ui_weak = Rc::downgrade(ui);
            top_btn.connect_clicked(move |_| {
                let Some(ui) = ui_weak.upgrade() else {
                    return;
                };
                let moved = move_task_to_top(&mut ui.data.borrow_mut(), task_id);
                if moved {
                    refresh_queue(&ui);
                    persist_tasks_async(&ui, "Moved job to top of queue");
                }
            });
        }

        let up_btn = Button::builder()
            .icon_name("go-up-symbolic")
            .tooltip_text("Move up")
            .valign(Align::Center)
            .build();
        {
            let ui_weak = Rc::downgrade(ui);
            up_btn.connect_clicked(move |_| {
                let Some(ui) = ui_weak.upgrade() else {
                    return;
                };
                let moved = move_task_up(&mut ui.data.borrow_mut(), task_id, only_unfinished_moves);
                if moved {
                    refresh_queue(&ui);
                    persist_tasks_async(&ui, "Moved job up");
                }
            });
        }

        let down_btn = Button::builder()
            .icon_name("go-down-symbolic")
            .tooltip_text("Move down")
            .valign(Align::Center)
            .build();
        {
            let ui_weak = Rc::downgrade(ui);
            down_btn.connect_clicked(move |_| {
                let Some(ui) = ui_weak.upgrade() else {
                    return;
                };
                let moved =
                    move_task_down(&mut ui.data.borrow_mut(), task_id, only_unfinished_moves);
                if moved {
                    refresh_queue(&ui);
                    persist_tasks_async(&ui, "Moved job down");
                }
            });
        }

        let edit_btn = Button::builder()
            .icon_name("document-edit-symbolic")
            .tooltip_text("Edit job details")
            .valign(Align::Center)
            .build();
        {
            let ui_weak = Rc::downgrade(ui);
            let task_clone = task.clone();
            edit_btn.connect_clicked(move |_| {
                if let Some(ui) = ui_weak.upgrade() {
                    load_task_into_editor(&ui, &task_clone);
                    ui.edit_title_entry.grab_focus();
                }
            });
        }

        let delete_btn = Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Delete job")
            .css_classes(["destructive-action"])
            .valign(Align::Center)
            .build();
        {
            let ui_weak = Rc::downgrade(ui);
            delete_btn.connect_clicked(move |_| {
                let Some(ui) = ui_weak.upgrade() else {
                    return;
                };
                let removed = delete_task(&mut ui.data.borrow_mut(), task_id);
                if removed {
                    if ui.editing_id.get() == Some(task_id) {
                        reset_editor(&ui);
                    }
                    refresh_queue(&ui);
                    persist_tasks_async(&ui, "Deleted job from queue");
                }
            });
        }

        row_box.append(&top_btn);
        row_box.append(&up_btn);
        row_box.append(&down_btn);
        row_box.append(&edit_btn);
        row_box.append(&delete_btn);

        let row = ListBoxRow::builder()
            .child(&row_box)
            .selectable(false)
            .activatable(false)
            .build();
        ui.queue_list.append(&row);
    }
}

fn make_kpi_card(caption: &str) -> (GtkBox, Label) {
    let card = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(2)
        .css_classes(["kpi-card"])
        .build();
    let title = Label::builder()
        .label(caption)
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    let value = Label::builder()
        .label("0")
        .xalign(0.0)
        .css_classes(["kpi-value"])
        .build();
    card.append(&title);
    card.append(&value);
    (card, value)
}

fn handle_quick_enqueue(ui: &Rc<TasksUi>) {
    let title = ui.quick_title_entry.text();
    let tag = ui.quick_tag_entry.text();
    let prio = TaskPriority::from_index(ui.quick_prio_dd.selected());
    let to_front = ui.quick_front_check.is_active();

    let res = {
        let mut data = ui.data.borrow_mut();
        enqueue_task(&mut data, title.as_str(), "", prio, tag.as_str(), to_front)
    };
    match res {
        Ok(id) => {
            ui.quick_title_entry.set_text("");
            ui.quick_tag_entry.set_text("");
            refresh_queue(ui);
            persist_tasks_async(
                ui,
                &if to_front {
                    format!("Queued job #{id} at front")
                } else {
                    format!("Added job #{id} to queue")
                },
            );
        }
        Err(err) => ui.status_label.set_label(&err),
    }
}

pub fn build_tasks_view(window: &ApplicationWindow) -> GtkBox {
    let root = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .hexpand(true)
        .vexpand(true)
        .build();

    // --- Top Toolbar ---
    let toolbar = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .css_classes(["toolbar-bar"])
        .build();

    let filter_box = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .css_classes(["linked"])
        .build();
    let filter_queue_btn = ToggleButton::builder().label("Queue").active(true).build();
    let filter_prog_btn = ToggleButton::builder()
        .label("In Progress")
        .group(&filter_queue_btn)
        .build();
    let filter_done_btn = ToggleButton::builder()
        .label("Completed")
        .group(&filter_queue_btn)
        .build();
    let filter_all_btn = ToggleButton::builder()
        .label("All")
        .group(&filter_queue_btn)
        .build();
    filter_box.append(&filter_queue_btn);
    filter_box.append(&filter_prog_btn);
    filter_box.append(&filter_done_btn);
    filter_box.append(&filter_all_btn);

    let search_entry = Entry::builder()
        .placeholder_text("Search queue or #tag...")
        .hexpand(true)
        .build();

    let sort_btn = Button::builder()
        .label("Sort Priority")
        .icon_name("view-sort-descending-symbolic")
        .tooltip_text("Move In Progress and highest-priority unfinished jobs to top")
        .build();

    let clear_done_btn = Button::builder()
        .label("Clear Done")
        .icon_name("edit-clear-all-symbolic")
        .tooltip_text("Remove all completed jobs from storage")
        .build();

    toolbar.append(&filter_box);
    toolbar.append(&search_entry);
    toolbar.append(&sort_btn);
    toolbar.append(&clear_done_btn);

    // --- Summary & Up Next Strip ---
    let summary_row = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .margin_top(10)
        .margin_start(12)
        .margin_end(12)
        .build();

    let (kpi_unfinished_card, kpi_unfinished_val) = make_kpi_card("Unfinished");
    let (kpi_progress_card, kpi_progress_val) = make_kpi_card("In Progress");
    let (kpi_blocked_card, kpi_blocked_val) = make_kpi_card("Blocked");
    let (kpi_done_card, kpi_done_val) = make_kpi_card("Done");

    let up_next_card = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(10)
        .hexpand(true)
        .css_classes(["kpi-card"])
        .build();
    let up_next_text = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(2)
        .hexpand(true)
        .valign(Align::Center)
        .build();
    let up_next_caption = Label::builder()
        .label("UP NEXT")
        .xalign(0.0)
        .css_classes(["dim-label", "caption-heading"])
        .build();
    let up_next_title = Label::builder()
        .label("Loading queue...")
        .xalign(0.0)
        .ellipsize(pango::EllipsizeMode::End)
        .css_classes(["heading"])
        .build();
    let up_next_meta = Label::builder()
        .label("Reading ~/.config/aurora-toolbox/tasks.json")
        .xalign(0.0)
        .ellipsize(pango::EllipsizeMode::End)
        .css_classes(["dim-label"])
        .build();
    up_next_text.append(&up_next_caption);
    up_next_text.append(&up_next_title);
    up_next_text.append(&up_next_meta);

    let up_next_action_btn = Button::builder()
        .label("Start")
        .valign(Align::Center)
        .sensitive(false)
        .build();
    let up_next_done_btn = Button::builder()
        .label("Complete")
        .css_classes(["suggested-action"])
        .valign(Align::Center)
        .sensitive(false)
        .build();

    up_next_card.append(&up_next_text);
    up_next_card.append(&up_next_action_btn);
    up_next_card.append(&up_next_done_btn);

    summary_row.append(&kpi_unfinished_card);
    summary_row.append(&kpi_progress_card);
    summary_row.append(&kpi_blocked_card);
    summary_row.append(&kpi_done_card);
    summary_row.append(&up_next_card);

    // --- Quick-Enqueue Strip ---
    let quick_card = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .margin_top(8)
        .margin_start(12)
        .margin_end(12)
        .css_classes(["panel-card"])
        .build();

    let quick_title_entry = Entry::builder()
        .placeholder_text("Quick add unfinished job (press Enter to enqueue)...")
        .hexpand(true)
        .build();
    let quick_tag_entry = Entry::builder()
        .placeholder_text("#tag")
        .width_chars(12)
        .build();
    let prio_labels: Vec<&str> = TaskPriority::ALL.iter().map(|p| p.label()).collect();
    let quick_prio_dd = DropDown::from_strings(&prio_labels);
    quick_prio_dd.set_selected(TaskPriority::Normal.index());
    let quick_front_check = CheckButton::builder()
        .label("To Top")
        .tooltip_text("Insert at the front of the queue")
        .valign(Align::Center)
        .build();
    let enqueue_btn = Button::builder()
        .label("+ Enqueue")
        .css_classes(["suggested-action"])
        .build();

    quick_card.append(&quick_title_entry);
    quick_card.append(&quick_tag_entry);
    quick_card.append(&quick_prio_dd);
    quick_card.append(&quick_front_check);
    quick_card.append(&enqueue_btn);

    // --- Main Paned: Queue List (left) + Editor Panel (right) ---
    let queue_list = ListBox::builder()
        .selection_mode(SelectionMode::None)
        .build();
    let queue_scroller = ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .min_content_width(420)
        .child(&queue_list)
        .build();

    let editor_wrap = GtkBox::builder()
        .orientation(Orientation::Vertical)
        .spacing(10)
        .margin_start(8)
        .width_request(340)
        .css_classes(["panel-card"])
        .build();

    let editor_header = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .build();
    let editor_heading = Label::builder()
        .label("Add Detailed Job")
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["heading"])
        .build();
    let cancel_edit_btn = Button::builder()
        .label("Cancel Edit")
        .visible(false)
        .build();
    editor_header.append(&editor_heading);
    editor_header.append(&cancel_edit_btn);

    let editor_grid = Grid::builder()
        .column_spacing(8)
        .row_spacing(8)
        .build();

    let edit_title_entry = Entry::builder()
        .placeholder_text("Job title")
        .hexpand(true)
        .build();
    let edit_tag_entry = Entry::builder()
        .placeholder_text("Optional tag (e.g. audio, ci)")
        .hexpand(true)
        .build();
    let status_labels: Vec<&str> = TaskStatus::ALL.iter().map(|s| s.label()).collect();
    let edit_status_dd = DropDown::from_strings(&status_labels);
    edit_status_dd.set_selected(TaskStatus::Queued.index());
    let edit_prio_dd = DropDown::from_strings(&prio_labels);
    edit_prio_dd.set_selected(TaskPriority::Normal.index());

    let edit_notes_view = TextView::builder()
        .wrap_mode(WrapMode::WordChar)
        .top_margin(6)
        .bottom_margin(6)
        .left_margin(8)
        .right_margin(8)
        .build();
    let edit_notes_scroll = ScrolledWindow::builder()
        .min_content_height(140)
        .vexpand(true)
        .hexpand(true)
        .child(&edit_notes_view)
        .build();

    editor_grid.attach(&Label::builder().label("Title:").xalign(0.0).build(), 0, 0, 1, 1);
    editor_grid.attach(&edit_title_entry, 1, 0, 1, 1);
    editor_grid.attach(&Label::builder().label("Tag:").xalign(0.0).build(), 0, 1, 1, 1);
    editor_grid.attach(&edit_tag_entry, 1, 1, 1, 1);
    editor_grid.attach(&Label::builder().label("Status:").xalign(0.0).build(), 0, 2, 1, 1);
    editor_grid.attach(&edit_status_dd, 1, 2, 1, 1);
    editor_grid.attach(&Label::builder().label("Priority:").xalign(0.0).build(), 0, 3, 1, 1);
    editor_grid.attach(&edit_prio_dd, 1, 3, 1, 1);

    let edit_meta_label = Label::builder()
        .label("New job will be appended to the unfinished queue")
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label", "caption"])
        .build();

    let editor_actions = GtkBox::builder()
        .orientation(Orientation::Horizontal)
        .spacing(8)
        .halign(Align::End)
        .build();
    let reset_btn = Button::builder().label("Reset").build();
    let save_btn = Button::builder()
        .label("Save")
        .css_classes(["suggested-action"])
        .build();
    editor_actions.append(&reset_btn);
    editor_actions.append(&save_btn);

    editor_wrap.append(&editor_header);
    editor_wrap.append(&editor_grid);
    editor_wrap.append(&Label::builder().label("Notes:").xalign(0.0).build());
    editor_wrap.append(&edit_notes_scroll);
    editor_wrap.append(&edit_meta_label);
    editor_wrap.append(&editor_actions);

    let paned = Paned::builder()
        .orientation(Orientation::Horizontal)
        .start_child(&queue_scroller)
        .end_child(&editor_wrap)
        .margin_top(10)
        .margin_bottom(10)
        .margin_start(12)
        .margin_end(12)
        .position(620)
        .resize_start_child(true)
        .shrink_start_child(false)
        .resize_end_child(false)
        .shrink_end_child(false)
        .hexpand(true)
        .vexpand(true)
        .build();

    // --- Status Bar ---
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
    root.append(&summary_row);
    root.append(&quick_card);
    root.append(&paned);
    root.append(&status_bar);

    let ui = Rc::new(TasksUi {
        filter_mode: Rc::new(Cell::new(TaskFilter::Queue)),
        search_query: Rc::new(RefCell::new(String::new())),
        editing_id: Rc::new(Cell::new(None)),
        data: Rc::new(RefCell::new(TaskQueueData::default())),
        kpi_unfinished_val,
        kpi_progress_val,
        kpi_blocked_val,
        kpi_done_val,
        up_next_title,
        up_next_meta,
        up_next_action_btn,
        up_next_done_btn,
        up_next_id: Rc::new(Cell::new(None)),
        quick_title_entry,
        quick_tag_entry,
        quick_prio_dd,
        quick_front_check,
        queue_list,
        editor_heading,
        cancel_edit_btn,
        edit_title_entry,
        edit_tag_entry,
        edit_status_dd,
        edit_prio_dd,
        edit_notes_view,
        edit_meta_label,
        status_label,
    });

    // Filters
    {
        let ui_weak = Rc::downgrade(&ui);
        filter_queue_btn.connect_toggled(move |btn| {
            if btn.is_active()
                && let Some(ui) = ui_weak.upgrade()
            {
                ui.filter_mode.set(TaskFilter::Queue);
                refresh_queue(&ui);
            }
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        filter_prog_btn.connect_toggled(move |btn| {
            if btn.is_active()
                && let Some(ui) = ui_weak.upgrade()
            {
                ui.filter_mode.set(TaskFilter::InProgress);
                refresh_queue(&ui);
            }
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        filter_done_btn.connect_toggled(move |btn| {
            if btn.is_active()
                && let Some(ui) = ui_weak.upgrade()
            {
                ui.filter_mode.set(TaskFilter::Done);
                refresh_queue(&ui);
            }
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        filter_all_btn.connect_toggled(move |btn| {
            if btn.is_active()
                && let Some(ui) = ui_weak.upgrade()
            {
                ui.filter_mode.set(TaskFilter::All);
                refresh_queue(&ui);
            }
        });
    }

    // Search
    {
        let ui_weak = Rc::downgrade(&ui);
        search_entry.connect_changed(move |entry| {
            if let Some(ui) = ui_weak.upgrade() {
                *ui.search_query.borrow_mut() = entry.text().to_string();
                refresh_queue(&ui);
            }
        });
    }

    // Sort Priority & Clear Done
    {
        let ui_weak = Rc::downgrade(&ui);
        sort_btn.connect_clicked(move |_| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            sort_unfinished_by_priority(&mut ui.data.borrow_mut());
            refresh_queue(&ui);
            persist_tasks_async(&ui, "Sorted unfinished queue by priority");
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        clear_done_btn.connect_clicked(move |_| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let removed = clear_completed(&mut ui.data.borrow_mut());
            if removed > 0 {
                if let Some(editing) = ui.editing_id.get()
                    && !ui.data.borrow().tasks.iter().any(|t| t.id == editing)
                {
                    reset_editor(&ui);
                }
                refresh_queue(&ui);
                persist_tasks_async(&ui, &format!("Cleared {removed} completed job(s)"));
            } else {
                ui.status_label.set_label("No completed jobs to clear");
            }
        });
    }

    // Up Next quick actions
    {
        let ui_weak = Rc::downgrade(&ui);
        ui.up_next_action_btn.connect_clicked(move |_| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let Some(id) = ui.up_next_id.get() else {
                return;
            };
            let next_status = {
                let mut data = ui.data.borrow_mut();
                let current = data
                    .tasks
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.status)
                    .unwrap_or(TaskStatus::Queued);
                let target = if current == TaskStatus::InProgress {
                    TaskStatus::Queued
                } else {
                    TaskStatus::InProgress
                };
                set_task_status(&mut data, id, target);
                target
            };
            refresh_queue(&ui);
            persist_tasks_async(
                &ui,
                if next_status == TaskStatus::InProgress {
                    "Started top job"
                } else {
                    "Paused top job"
                },
            );
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        ui.up_next_done_btn.connect_clicked(move |_| {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let Some(id) = ui.up_next_id.get() else {
                return;
            };
            set_task_status(&mut ui.data.borrow_mut(), id, TaskStatus::Done);
            refresh_queue(&ui);
            persist_tasks_async(&ui, "Completed top job");
        });
    }

    // Quick-Enqueue
    {
        let ui_weak = Rc::downgrade(&ui);
        enqueue_btn.connect_clicked(move |_| {
            if let Some(ui) = ui_weak.upgrade() {
                handle_quick_enqueue(&ui);
            }
        });
    }
    {
        let ui_weak = Rc::downgrade(&ui);
        ui.quick_title_entry.connect_activate(move |_| {
            if let Some(ui) = ui_weak.upgrade() {
                handle_quick_enqueue(&ui);
            }
        });
    }

    // Detail Editor Reset / Cancel / Save
    {
        let ui_weak = Rc::downgrade(&ui);
        reset_btn.connect_clicked(move |_| {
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
            let title = ui.edit_title_entry.text();
            let tag = ui.edit_tag_entry.text();
            let status = TaskStatus::from_index(ui.edit_status_dd.selected());
            let prio = TaskPriority::from_index(ui.edit_prio_dd.selected());
            let buf = ui.edit_notes_view.buffer();
            let (start_it, end_it) = buf.bounds();
            let notes = buf.text(&start_it, &end_it, false).to_string();

            let msg = if let Some(edit_id) = ui.editing_id.get() {
                let res = update_task(
                    &mut ui.data.borrow_mut(),
                    edit_id,
                    title.as_str(),
                    &notes,
                    prio,
                    status,
                    tag.as_str(),
                );
                match res {
                    Ok(()) => format!("Updated job #{edit_id}"),
                    Err(err) => {
                        ui.status_label.set_label(&err);
                        return;
                    }
                }
            } else {
                let mut data = ui.data.borrow_mut();
                let id = match enqueue_task(
                    &mut data,
                    title.as_str(),
                    &notes,
                    prio,
                    tag.as_str(),
                    false,
                ) {
                    Ok(id) => id,
                    Err(err) => {
                        ui.status_label.set_label(&err);
                        return;
                    }
                };
                if status != TaskStatus::Queued {
                    set_task_status(&mut data, id, status);
                }
                format!("Added job #{id} to queue")
            };

            reset_editor(&ui);
            refresh_queue(&ui);
            persist_tasks_async(&ui, &msg);
        });
    }

    // Initial background load
    {
        let ui_weak = Rc::downgrade(&ui);
        let path = default_tasks_path();
        ui.status_label.set_label("Loading job queue...");
        bg::run_task(
            move || load_tasks_data(&path),
            move |res| {
                let Some(ui) = ui_weak.upgrade() else {
                    return;
                };
                match res {
                    Ok(loaded) => {
                        let unfinished = queue_stats(&loaded.tasks).unfinished();
                        *ui.data.borrow_mut() = loaded;
                        refresh_queue(&ui);
                        ui.status_label
                            .set_label(&format!("Ready · {unfinished} unfinished job(s) in queue"));
                    }
                    Err(err) => {
                        ui.status_label
                            .set_label(&format!("Failed to load tasks: {err}"));
                    }
                }
            },
        );
    }

    let ui_keep = RefCell::new(Some(ui));
    window.connect_destroy(move |_| {
        ui_keep.borrow_mut().take();
    });

    root
}
