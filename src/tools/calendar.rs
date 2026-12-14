use std::collections::{BTreeSet, HashMap};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{Datelike, Duration as ChronoDuration, Local, NaiveDate, NaiveDateTime, NaiveTime};
use serde::{Deserialize, Serialize};

#[cfg(not(target_os = "windows"))]
pub const SERVICE_NAME: &str = "aurora-toolbox-reminders.service";
#[cfg(not(target_os = "windows"))]
const SYSTEM_SERVICE_PATH: &str = "/usr/lib/systemd/user/aurora-toolbox-reminders.service";
#[cfg_attr(target_os = "windows", allow(dead_code))]
const SYSTEM_ICON_PATH: &str = "/usr/share/icons/hicolor/512x512/apps/com.auroratoolbox.app.png";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum EventCategory {
    #[default]
    General,
    Work,
    Personal,
    Meeting,
    Deadline,
}

impl EventCategory {
    pub const ALL: [Self; 5] = [
        Self::General,
        Self::Work,
        Self::Personal,
        Self::Meeting,
        Self::Deadline,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Work => "Work",
            Self::Personal => "Personal",
            Self::Meeting => "Meeting",
            Self::Deadline => "Deadline",
        }
    }

    pub fn css_class(self) -> &'static str {
        match self {
            Self::General => "cal-cat-general",
            Self::Work => "cal-cat-work",
            Self::Personal => "cal-cat-personal",
            Self::Meeting => "cal-cat-meeting",
            Self::Deadline => "cal-cat-deadline",
        }
    }

    pub fn from_index(idx: u32) -> Self {
        Self::ALL.get(idx as usize).copied().unwrap_or(Self::General)
    }

    pub fn index(self) -> u32 {
        Self::ALL
            .iter()
            .position(|c| *c == self)
            .unwrap_or(0) as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Recurrence {
    #[default]
    None,
    Daily,
    Weekly,
    Monthly,
}

impl Recurrence {
    pub const ALL: [Self; 4] = [Self::None, Self::Daily, Self::Weekly, Self::Monthly];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Once",
            Self::Daily => "Daily",
            Self::Weekly => "Weekly",
            Self::Monthly => "Monthly",
        }
    }

    pub fn from_index(idx: u32) -> Self {
        Self::ALL.get(idx as usize).copied().unwrap_or(Self::None)
    }

    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|r| *r == self).unwrap_or(0) as u32
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarEvent {
    pub id: u64,
    pub title: String,
    pub date: String,
    pub all_day: bool,
    pub start_time: String,
    #[serde(default)]
    pub end_time: Option<String>,
    #[serde(default)]
    pub category: EventCategory,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub remind_before_mins: Option<u32>,
    #[serde(default)]
    pub recurrence: Recurrence,
    #[serde(default)]
    pub completed: bool,
    #[serde(default)]
    pub last_notified_date: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarData {
    #[serde(default = "default_true")]
    pub auto_start_daemon: bool,
    #[serde(default)]
    pub events: Vec<CalendarEvent>,
}

impl Default for CalendarData {
    fn default() -> Self {
        Self {
            auto_start_daemon: true,
            events: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DueReminder {
    pub event_id: u64,
    pub title: String,
    pub occurrence_date: String,
    pub start_time: String,
    pub all_day: bool,
    pub category: EventCategory,
    pub notes: String,
    pub remind_before_mins: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootDaemonStatus {
    pub available: bool,
    pub enabled: bool,
    pub active: bool,
    pub method: String,
    pub detail: String,
}

pub fn parse_date(s: &str) -> Result<NaiveDate, String> {
    NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
        .map_err(|_| "Date must be in YYYY-MM-DD format (e.g. 2026-12-11)".to_string())
}

pub fn parse_time(s: &str) -> Result<NaiveTime, String> {
    NaiveTime::parse_from_str(s.trim(), "%H:%M")
        .map_err(|_| "Time must be in HH:MM 24-hour format (e.g. 09:30)".to_string())
}

pub fn validate_event_fields(
    title: &str,
    date: &str,
    all_day: bool,
    start_time: &str,
    end_time: Option<&str>,
) -> Result<(String, String, String, Option<String>), String> {
    let clean_title = title.trim().to_string();
    if clean_title.is_empty() {
        return Err("Event title cannot be empty".to_string());
    }

    let parsed_date = parse_date(date)?;
    let clean_date = parsed_date.format("%Y-%m-%d").to_string();

    if all_day {
        return Ok((clean_title, clean_date, "09:00".to_string(), None));
    }

    let start = parse_time(start_time)?;
    let clean_start = start.format("%H:%M").to_string();

    let clean_end = if let Some(raw_end) = end_time.map(str::trim).filter(|s| !s.is_empty()) {
        let end = parse_time(raw_end)?;
        if end <= start {
            return Err("End time must be after start time".to_string());
        }
        Some(end.format("%H:%M").to_string())
    } else {
        None
    };

    Ok((clean_title, clean_date, clean_start, clean_end))
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    if !(1..=12).contains(&month) {
        return 30;
    }
    let (next_y, next_m) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let next_first = NaiveDate::from_ymd_opt(next_y, next_m, 1)
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(year, month, 1).expect("valid date"));
    next_first
        .pred_opt()
        .map(|d| d.day())
        .unwrap_or(30)
}

pub fn occurs_on(event: &CalendarEvent, date: NaiveDate) -> bool {
    let Ok(base) = parse_date(&event.date) else {
        return false;
    };
    if date < base {
        return false;
    }
    match event.recurrence {
        Recurrence::None => date == base,
        Recurrence::Daily => true,
        Recurrence::Weekly => (date - base).num_days() % 7 == 0,
        Recurrence::Monthly => {
            let max_day = days_in_month(date.year(), date.month());
            let target_day = base.day().min(max_day);
            date.day() == target_day
        }
    }
}

pub fn next_occurrence_from(event: &CalendarEvent, from: NaiveDate) -> Option<NaiveDate> {
    let base = parse_date(&event.date).ok()?;
    if from <= base {
        return Some(base);
    }
    match event.recurrence {
        Recurrence::None => None,
        Recurrence::Daily => Some(from),
        Recurrence::Weekly => {
            let diff = (from - base).num_days();
            let rem = diff % 7;
            if rem == 0 {
                Some(from)
            } else {
                from.checked_add_signed(ChronoDuration::days(7 - rem))
            }
        }
        Recurrence::Monthly => {
            let mut year = from.year();
            let mut month = from.month();
            for _ in 0..24 {
                let target_day = base.day().min(days_in_month(year, month));
                if let Some(candidate) = NaiveDate::from_ymd_opt(year, month, target_day)
                    && candidate >= from
                {
                    return Some(candidate);
                }
                if month == 12 {
                    year += 1;
                    month = 1;
                } else {
                    month += 1;
                }
            }
            None
        }
    }
}

pub fn marked_days_for_month(events: &[CalendarEvent], year: i32, month: u32) -> Vec<u32> {
    let max_day = days_in_month(year, month);
    let mut marked = BTreeSet::new();
    for day in 1..=max_day {
        if let Some(date) = NaiveDate::from_ymd_opt(year, month, day)
            && events.iter().any(|ev| occurs_on(ev, date))
        {
            marked.insert(day);
        }
    }
    marked.into_iter().collect()
}

fn sort_events_slice(events: &mut [CalendarEvent]) {
    events.sort_by(|a, b| {
        b.all_day
            .cmp(&a.all_day)
            .then_with(|| a.start_time.cmp(&b.start_time))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
}

pub fn events_for_date(events: &[CalendarEvent], date: NaiveDate) -> Vec<CalendarEvent> {
    let mut list: Vec<CalendarEvent> = events
        .iter()
        .filter(|ev| occurs_on(ev, date))
        .cloned()
        .collect();
    sort_events_slice(&mut list);
    list
}

pub fn upcoming_occurrences(
    events: &[CalendarEvent],
    from: NaiveDate,
    days: i64,
) -> Vec<(NaiveDate, CalendarEvent)> {
    let mut out = Vec::new();
    let span = days.max(1);
    for offset in 0..span {
        let Some(date) = from.checked_add_signed(ChronoDuration::days(offset)) else {
            break;
        };
        let day_events = events_for_date(events, date);
        for ev in day_events {
            out.push((date, ev));
        }
    }
    out
}

pub fn check_due_reminders_at(
    events: &mut [CalendarEvent],
    now: NaiveDateTime,
) -> Vec<DueReminder> {
    let today = now.date();
    let candidate_dates = [
        Some(today),
        today.checked_add_signed(ChronoDuration::days(1)),
    ];
    let mut due = Vec::new();

    for ev in events.iter_mut() {
        if ev.completed {
            continue;
        }
        let Some(lead_mins) = ev.remind_before_mins else {
            continue;
        };

        let event_time = if ev.all_day {
            NaiveTime::from_hms_opt(9, 0, 0).expect("valid time")
        } else {
            match parse_time(&ev.start_time) {
                Ok(t) => t,
                Err(_) => continue,
            }
        };

        for occ_date in candidate_dates.into_iter().flatten() {
            if !occurs_on(ev, occ_date) {
                continue;
            }
            let occ_str = occ_date.format("%Y-%m-%d").to_string();
            if ev.last_notified_date.as_deref() == Some(occ_str.as_str()) {
                continue;
            }

            let event_dt = occ_date.and_time(event_time);
            let trigger_dt = event_dt - ChronoDuration::minutes(i64::from(lead_mins));
            let grace_end = event_dt + ChronoDuration::minutes(15);

            if now >= trigger_dt && now <= grace_end {
                ev.last_notified_date = Some(occ_str.clone());
                due.push(DueReminder {
                    event_id: ev.id,
                    title: ev.title.clone(),
                    occurrence_date: occ_str,
                    start_time: ev.start_time.clone(),
                    all_day: ev.all_day,
                    category: ev.category,
                    notes: ev.notes.clone(),
                    remind_before_mins: lead_mins,
                });
                break;
            }
        }
    }

    due
}

fn xdg_config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .or_else(|| std::env::var_os("APPDATA"))
        .or_else(|| std::env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
fn xdg_data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .or_else(|| std::env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share")))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn app_config_dir() -> PathBuf {
    xdg_config_home().join("aurora-toolbox")
}

pub fn default_calendar_path() -> PathBuf {
    app_config_dir().join("calendar.json")
}

fn lock_path_for(calendar_path: &Path) -> PathBuf {
    calendar_path.with_extension("lock")
}

pub struct FileLockGuard {
    lock_path: PathBuf,
}

impl Drop for FileLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock_path);
    }
}

pub fn acquire_lock(calendar_path: &Path) -> Result<FileLockGuard, String> {
    if let Some(parent) = calendar_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create config directory: {e}"))?;
    }
    let lock_path = lock_path_for(calendar_path);

    for _ in 0..40 {
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(mut file) => {
                let _ = writeln!(file, "{}", std::process::id());
                return Ok(FileLockGuard { lock_path });
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                if let Ok(meta) = fs::metadata(&lock_path)
                    && let Ok(modified) = meta.modified()
                    && let Ok(age) = SystemTime::now().duration_since(modified)
                    && age > Duration::from_secs(15)
                {
                    let _ = fs::remove_file(&lock_path);
                    continue;
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(err) => {
                return Err(format!("Failed to acquire calendar lock: {err}"));
            }
        }
    }

    Err("Timed out waiting for calendar lock".to_string())
}

pub fn load_calendar_data(path: &Path) -> Result<CalendarData, String> {
    if !path.exists() {
        return Ok(CalendarData::default());
    }
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read calendar file '{}': {e}", path.display()))?;
    if raw.trim().is_empty() {
        return Ok(CalendarData::default());
    }
    serde_json::from_str::<CalendarData>(&raw)
        .map_err(|e| format!("Failed to parse calendar JSON: {e}"))
}

pub fn save_calendar_data(path: &Path, data: &CalendarData) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create calendar directory: {e}"))?;
    }
    let json = serde_json::to_string_pretty(data)
        .map_err(|e| format!("Failed to serialize calendar data: {e}"))?;

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = path.with_extension(format!("json.tmp.{}.{}", std::process::id(), stamp));

    fs::write(&tmp_path, json.as_bytes())
        .map_err(|e| format!("Failed to write temporary calendar file: {e}"))?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to replace calendar file: {err}"));
    }
    Ok(())
}

fn event_schedule_key(ev: &CalendarEvent) -> (&str, bool, &str, Recurrence, Option<u32>, bool) {
    (
        ev.date.as_str(),
        ev.all_day,
        ev.start_time.as_str(),
        ev.recurrence,
        ev.remind_before_mins,
        ev.completed,
    )
}

/// Saves GUI calendar edits under a file lock while preserving `last_notified_date`
/// written by the background daemon if an event's schedule was not modified.
pub fn save_calendar_preserving_notified(path: &Path, data: &CalendarData) -> Result<(), String> {
    let _guard = acquire_lock(path)?;
    let mut merged = data.clone();
    if let Ok(existing) = load_calendar_data(path) {
        let existing_by_id: HashMap<u64, CalendarEvent> =
            existing.events.into_iter().map(|e| (e.id, e)).collect();
        for ev in &mut merged.events {
            if ev.last_notified_date.is_none()
                && let Some(disk_ev) = existing_by_id.get(&ev.id)
                && disk_ev.last_notified_date.is_some()
                && event_schedule_key(ev) == event_schedule_key(disk_ev)
            {
                ev.last_notified_date = disk_ev.last_notified_date.clone();
            }
        }
    }
    save_calendar_data(path, &merged)
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn ensure_notification_icon() -> Option<PathBuf> {
    let system_icon = Path::new(SYSTEM_ICON_PATH);
    if system_icon.exists() {
        return Some(system_icon.to_path_buf());
    }
    let user_icon = xdg_data_home()
        .join("icons")
        .join("hicolor")
        .join("256x256")
        .join("apps")
        .join("com.auroratoolbox.app.png");
    if !user_icon.exists()
        && let Some(parent) = user_icon.parent()
        && fs::create_dir_all(parent).is_ok()
    {
        let _ = fs::write(&user_icon, crate::APP_LOGO_PNG);
    }
    if user_icon.exists() {
        Some(user_icon)
    } else {
        None
    }
}

pub fn send_desktop_notification(reminder: &DueReminder) -> Result<(), String> {
    let when_label = if reminder.all_day {
        format!("{} (All day)", reminder.occurrence_date)
    } else {
        format!("{} at {}", reminder.occurrence_date, reminder.start_time)
    };
    let lead_note = if reminder.remind_before_mins == 0 {
        "Starting now".to_string()
    } else {
        format!("In {} min", reminder.remind_before_mins)
    };
    let mut body = format!("{} · {} · {}", reminder.category.label(), when_label, lead_note);
    let trimmed_notes = reminder.notes.trim();
    if !trimmed_notes.is_empty() {
        body.push('\n');
        body.push_str(trimmed_notes);
    }

    let summary = format!("AuroraToolbox: {}", reminder.title);

    #[cfg(not(target_os = "windows"))]
    {
        let mut cmd = Command::new("notify-send");
        cmd.args(["-a", "AuroraToolbox", "-u", "normal", "-c", "x-office.calendar"]);
        if let Some(icon_path) = ensure_notification_icon() {
            cmd.arg("-i").arg(icon_path);
        } else {
            cmd.args(["-i", "x-office-calendar-symbolic"]);
        }
        cmd.arg(summary).arg(body);

        let output = cmd
            .output()
            .map_err(|e| format!("Failed to invoke notify-send: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("notify-send failed: {}", stderr.trim()));
        }
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        let ps_title = summary.replace('\'', "''");
        let ps_body = body.replace('\r', "").replace('\n', " - ").replace('\'', "''");
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms; \
             $n = New-Object System.Windows.Forms.NotifyIcon; \
             $n.Icon = [System.Drawing.SystemIcons]::Information; \
             $n.BalloonTipTitle = '{ps_title}'; \
             $n.BalloonTipText = '{ps_body}'; \
             $n.Visible = $true; \
             $n.ShowBalloonTip(7000); \
             Start-Sleep -Milliseconds 1500; \
             $n.Dispose()"
        );
        let output = Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
            .output()
            .map_err(|e| format!("Failed to invoke PowerShell notification: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("Notification failed: {}", stderr.trim()));
        }
        Ok(())
    }
}

pub fn send_test_notification() -> Result<(), String> {
    let now = Local::now();
    let sample = DueReminder {
        event_id: 0,
        title: "Calendar Planner Reminder Check".to_string(),
        occurrence_date: now.format("%Y-%m-%d").to_string(),
        start_time: now.format("%H:%M").to_string(),
        all_day: false,
        category: EventCategory::General,
        notes: "Desktop reminder notifications are working.".to_string(),
        remind_before_mins: 0,
    };
    send_desktop_notification(&sample)
}

pub fn check_and_notify_at_path(path: &Path) -> Result<Vec<DueReminder>, String> {
    let due = {
        let _guard = acquire_lock(path)?;
        let mut data = load_calendar_data(path)?;
        let now = Local::now().naive_local();
        let due = check_due_reminders_at(&mut data.events, now);
        if !due.is_empty() {
            save_calendar_data(path, &data)?;
        }
        due
    };

    for reminder in &due {
        send_desktop_notification(reminder)?;
    }

    Ok(due)
}

pub fn check_and_notify_default() -> Result<Vec<DueReminder>, String> {
    let path = default_calendar_path();
    check_and_notify_at_path(&path)
}

fn pid_file_path() -> PathBuf {
    app_config_dir().join("reminder-daemon.pid")
}

fn pid_is_running_daemon(pid: u32) -> bool {
    if pid == 0 || pid == std::process::id() {
        return false;
    }
    #[cfg(not(target_os = "windows"))]
    {
        let cmdline_path = PathBuf::from(format!("/proc/{pid}/cmdline"));
        let Ok(raw) = fs::read(&cmdline_path) else {
            return false;
        };
        let text = String::from_utf8_lossy(&raw);
        text.contains("--reminder-daemon")
    }
    #[cfg(target_os = "windows")]
    {
        let filter = format!("PID eq {pid}");
        Command::new("tasklist")
            .args(["/FI", &filter, "/NH"])
            .output()
            .is_ok_and(|o| {
                let txt = String::from_utf8_lossy(&o.stdout);
                txt.contains("aurora-toolbox")
            })
    }
}

struct PidFileGuard {
    path: PathBuf,
}

impl Drop for PidFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn run_reminder_daemon() -> Result<(), String> {
    let cfg_dir = app_config_dir();
    fs::create_dir_all(&cfg_dir)
        .map_err(|e| format!("Failed to create config directory: {e}"))?;

    let pid_path = pid_file_path();
    if let Ok(raw_pid) = fs::read_to_string(&pid_path)
        && let Ok(existing_pid) = raw_pid.trim().parse::<u32>()
        && pid_is_running_daemon(existing_pid)
    {
        return Ok(());
    }

    fs::write(&pid_path, format!("{}\n", std::process::id()))
        .map_err(|e| format!("Failed to write reminder daemon PID file: {e}"))?;
    let _pid_guard = PidFileGuard { path: pid_path };

    loop {
        if let Err(err) = check_and_notify_default() {
            eprintln!("aurora-toolbox reminder check error: {err}");
        }
        thread::sleep(Duration::from_secs(20));
    }
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn render_systemd_unit(exec_path: &str) -> String {
    format!(
        "[Unit]\n\
Description=AuroraToolbox Calendar Reminder Daemon\n\
After=graphical-session.target\n\
PartOf=graphical-session.target\n\
\n\
[Service]\n\
Type=simple\n\
ExecStart={exec_path} --reminder-daemon\n\
Restart=on-failure\n\
RestartSec=10\n\
\n\
[Install]\n\
WantedBy=default.target\n"
    )
}

#[cfg(not(target_os = "windows"))]
fn user_systemd_unit_path() -> PathBuf {
    xdg_config_home()
        .join("systemd")
        .join("user")
        .join(SERVICE_NAME)
}

#[cfg(not(target_os = "windows"))]
fn autostart_desktop_path() -> PathBuf {
    xdg_config_home()
        .join("autostart")
        .join("aurora-toolbox-reminders.desktop")
}

#[cfg(not(target_os = "windows"))]
fn systemd_user_available() -> bool {
    Command::new("systemctl")
        .args(["--user", "show-environment"])
        .output()
        .is_ok_and(|o| o.status.success())
}

#[cfg(not(target_os = "windows"))]
fn systemctl_user(args: &[&str]) -> Result<String, String> {
    let output = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .map_err(|e| format!("Failed to run systemctl --user: {e}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if output.status.success() {
        Ok(stdout)
    } else if stderr.is_empty() {
        Err(stdout)
    } else {
        Err(stderr)
    }
}

fn current_daemon_exec_path() -> Result<String, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("Failed to locate current executable: {e}"))?;
    Ok(exe.to_string_lossy().to_string())
}

#[cfg(not(target_os = "windows"))]
pub fn query_boot_daemon_status() -> BootDaemonStatus {
    let autostart_exists = autostart_desktop_path().exists();

    if systemd_user_available() {
        let enabled_out = Command::new("systemctl")
            .args(["--user", "is-enabled", SERVICE_NAME])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let active_out = Command::new("systemctl")
            .args(["--user", "is-active", SERVICE_NAME])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();

        let systemd_enabled = matches!(
            enabled_out.as_str(),
            "enabled" | "enabled-runtime" | "static"
        );
        let systemd_active = active_out == "active";

        if systemd_enabled || systemd_active || !autostart_exists {
            let detail = match (systemd_enabled, systemd_active) {
                (true, true) => "systemd --user active & enabled at boot".to_string(),
                (true, false) => format!("systemd --user enabled (state: {active_out})"),
                (false, true) => "systemd --user running (not enabled on boot)".to_string(),
                (false, false) => "systemd --user service disabled".to_string(),
            };
            return BootDaemonStatus {
                available: true,
                enabled: systemd_enabled,
                active: systemd_active,
                method: "systemd --user".to_string(),
                detail,
            };
        }
    }

    if autostart_exists {
        return BootDaemonStatus {
            available: true,
            enabled: true,
            active: false,
            method: "XDG autostart".to_string(),
            detail: "Enabled via ~/.config/autostart desktop entry".to_string(),
        };
    }

    BootDaemonStatus {
        available: false,
        enabled: false,
        active: false,
        method: "None".to_string(),
        detail: "systemctl --user unavailable".to_string(),
    }
}

#[cfg(not(target_os = "windows"))]
pub fn enable_boot_daemon() -> Result<BootDaemonStatus, String> {
    if systemd_user_available() {
        let system_unit = Path::new(SYSTEM_SERVICE_PATH);
        let installed_bin = Path::new("/usr/bin/aurora-toolbox");
        if !(system_unit.exists() && installed_bin.exists()) {
            let exec_path = current_daemon_exec_path()?;
            let user_unit = user_systemd_unit_path();
            if let Some(parent) = user_unit.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create systemd user dir: {e}"))?;
            }
            fs::write(&user_unit, render_systemd_unit(&exec_path))
                .map_err(|e| format!("Failed to write user systemd unit: {e}"))?;
            systemctl_user(&["daemon-reload"])?;
        }

        if systemctl_user(&["enable", "--now", SERVICE_NAME]).is_ok() {
            return Ok(query_boot_daemon_status());
        }
    }

    // Fallback to XDG autostart desktop entry if systemd --user is unavailable
    let exec_path = current_daemon_exec_path()?;
    let desktop_path = autostart_desktop_path();
    if let Some(parent) = desktop_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create autostart directory: {e}"))?;
    }
    let desktop = format!(
        "[Desktop Entry]\n\
Type=Application\n\
Name=AuroraToolbox Reminder Daemon\n\
Comment=Checks AuroraToolbox Calendar Planner reminders in the background\n\
Exec=\"{exec_path}\" --reminder-daemon\n\
Terminal=false\n\
X-GNOME-Autostart-enabled=true\n"
    );
    fs::write(&desktop_path, desktop)
        .map_err(|e| format!("Failed to write autostart entry: {e}"))?;

    // Spawn daemon right away for current session if not running
    let _ = Command::new(&exec_path).arg("--reminder-daemon").spawn();

    Ok(query_boot_daemon_status())
}

#[cfg(not(target_os = "windows"))]
pub fn disable_boot_daemon() -> Result<BootDaemonStatus, String> {
    if systemd_user_available() {
        let _ = systemctl_user(&["disable", "--now", SERVICE_NAME]);
    }
    let desktop_path = autostart_desktop_path();
    if desktop_path.exists() {
        fs::remove_file(&desktop_path)
            .map_err(|e| format!("Failed to remove autostart entry: {e}"))?;
    }
    Ok(query_boot_daemon_status())
}

#[cfg(target_os = "windows")]
const WIN_RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(target_os = "windows")]
const WIN_RUN_VALUE: &str = "AuroraToolboxReminders";

#[cfg(target_os = "windows")]
fn win_daemon_running() -> bool {
    let Ok(raw_pid) = fs::read_to_string(pid_file_path()) else {
        return false;
    };
    raw_pid
        .trim()
        .parse::<u32>()
        .is_ok_and(pid_is_running_daemon)
}

#[cfg(target_os = "windows")]
pub fn query_boot_daemon_status() -> BootDaemonStatus {
    let reg_enabled = Command::new("reg")
        .args(["query", WIN_RUN_KEY, "/v", WIN_RUN_VALUE])
        .output()
        .is_ok_and(|o| o.status.success());
    let active = win_daemon_running();
    let detail = match (reg_enabled, active) {
        (true, true) => "Windows Startup active & running".to_string(),
        (true, false) => "Windows Startup enabled (starts on sign-in)".to_string(),
        (false, true) => "Reminder daemon running (startup disabled)".to_string(),
        (false, false) => "Windows Startup disabled".to_string(),
    };
    BootDaemonStatus {
        available: true,
        enabled: reg_enabled,
        active,
        method: "Windows Run key".to_string(),
        detail,
    }
}

#[cfg(target_os = "windows")]
pub fn enable_boot_daemon() -> Result<BootDaemonStatus, String> {
    let exec_path = current_daemon_exec_path()?;
    let cmd_val = format!("\"{exec_path}\" --reminder-daemon");
    let output = Command::new("reg")
        .args([
            "add",
            WIN_RUN_KEY,
            "/v",
            WIN_RUN_VALUE,
            "/t",
            "REG_SZ",
            "/d",
            &cmd_val,
            "/f",
        ])
        .output()
        .map_err(|e| format!("Failed to update Windows Startup registry: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("reg add failed: {}", stderr.trim()));
    }
    if !win_daemon_running() {
        let _ = Command::new(&exec_path).arg("--reminder-daemon").spawn();
    }
    Ok(query_boot_daemon_status())
}

#[cfg(target_os = "windows")]
pub fn disable_boot_daemon() -> Result<BootDaemonStatus, String> {
    let _ = Command::new("reg")
        .args(["delete", WIN_RUN_KEY, "/v", WIN_RUN_VALUE, "/f"])
        .output();
    Ok(query_boot_daemon_status())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_event(id: u64, date: &str, start_time: &str, recurrence: Recurrence) -> CalendarEvent {
        CalendarEvent {
            id,
            title: format!("Event {id}"),
            date: date.to_string(),
            all_day: false,
            start_time: start_time.to_string(),
            end_time: None,
            category: EventCategory::Work,
            notes: String::new(),
            remind_before_mins: Some(15),
            recurrence,
            completed: false,
            last_notified_date: None,
        }
    }

    #[test]
    fn validates_event_fields_properly() {
        assert!(validate_event_fields("  ", "2026-12-11", false, "09:00", None).is_err());
        assert!(validate_event_fields("Standup", "2026-13-40", false, "09:00", None).is_err());
        assert!(validate_event_fields("Standup", "2026-12-11", false, "25:00", None).is_err());
        assert!(
            validate_event_fields("Standup", "2026-12-11", false, "10:00", Some("09:30")).is_err()
        );

        let ok = validate_event_fields("  Standup ", "2026-12-11", false, "09:00", Some("09:30"))
            .expect("valid event");
        assert_eq!(
            ok,
            (
                "Standup".to_string(),
                "2026-12-11".to_string(),
                "09:00".to_string(),
                Some("09:30".to_string())
            )
        );
    }

    #[test]
    fn recurrence_handles_daily_weekly_monthly_and_month_end() {
        let monthly = sample_event(1, "2026-01-31", "10:00", Recurrence::Monthly);
        assert!(occurs_on(&monthly, NaiveDate::from_ymd_opt(2026, 1, 31).unwrap()));
        assert!(!occurs_on(&monthly, NaiveDate::from_ymd_opt(2025, 12, 31).unwrap()));
        // Feb 2026 has 28 days -> clamped to Feb 28
        assert!(occurs_on(&monthly, NaiveDate::from_ymd_opt(2026, 2, 28).unwrap()));
        // Leap Feb 2028 has 29 days -> clamped to Feb 29
        assert!(occurs_on(&monthly, NaiveDate::from_ymd_opt(2028, 2, 29).unwrap()));
        // April has 30 days -> clamped to Apr 30
        assert!(occurs_on(&monthly, NaiveDate::from_ymd_opt(2026, 4, 30).unwrap()));

        let weekly = sample_event(2, "2026-12-11", "08:00", Recurrence::Weekly);
        assert!(occurs_on(&weekly, NaiveDate::from_ymd_opt(2026, 12, 18).unwrap()));
        assert!(!occurs_on(&weekly, NaiveDate::from_ymd_opt(2026, 12, 19).unwrap()));

        let daily = sample_event(3, "2026-12-10", "07:00", Recurrence::Daily);
        assert!(occurs_on(&daily, NaiveDate::from_ymd_opt(2026, 12, 15).unwrap()));
    }

    #[test]
    fn reminder_window_fires_once_and_handles_midnight_crossing() {
        let mut events = vec![
            sample_event(1, "2026-12-12", "00:10", Recurrence::None),
            sample_event(2, "2026-12-11", "14:00", Recurrence::Daily),
        ];
        // At 2026-12-11 23:57, event 1 (00:10 on Dec 12, 15m lead -> triggers at 23:55) should trigger
        let now1 = NaiveDate::from_ymd_opt(2026, 12, 11)
            .unwrap()
            .and_hms_opt(23, 57, 0)
            .unwrap();
        let due1 = check_due_reminders_at(&mut events, now1);
        assert_eq!(due1.len(), 1);
        assert_eq!(due1[0].event_id, 1);
        assert_eq!(due1[0].occurrence_date, "2026-12-12");

        // Running again at 23:58 must NOT duplicate notification for Dec 12
        let now2 = NaiveDate::from_ymd_opt(2026, 12, 11)
            .unwrap()
            .and_hms_opt(23, 58, 0)
            .unwrap();
        let due2 = check_due_reminders_at(&mut events, now2);
        assert!(due2.is_empty());

        // Event 2 is daily at 14:00 with 15m lead; at 13:50 on Dec 12 it triggers
        let now3 = NaiveDate::from_ymd_opt(2026, 12, 12)
            .unwrap()
            .and_hms_opt(13, 50, 0)
            .unwrap();
        let due3 = check_due_reminders_at(&mut events, now3);
        assert_eq!(due3.len(), 1);
        assert_eq!(due3[0].event_id, 2);
        assert_eq!(due3[0].occurrence_date, "2026-12-12");
    }

    #[test]
    fn completed_or_no_reminder_events_do_not_fire() {
        let mut completed_ev = sample_event(1, "2026-12-11", "10:00", Recurrence::None);
        completed_ev.completed = true;
        let mut silent_ev = sample_event(2, "2026-12-11", "10:00", Recurrence::None);
        silent_ev.remind_before_mins = None;

        let mut events = vec![completed_ev, silent_ev];
        let now = NaiveDate::from_ymd_opt(2026, 12, 11)
            .unwrap()
            .and_hms_opt(9, 55, 0)
            .unwrap();
        assert!(check_due_reminders_at(&mut events, now).is_empty());
    }

    #[test]
    fn atomic_save_load_and_preserve_notified_work() {
        let tmp = std::env::temp_dir().join(format!("aurora_cal_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let cal_path = tmp.join("calendar.json");

        let mut ev = sample_event(7, "2026-12-11", "15:00", Recurrence::None);
        ev.last_notified_date = Some("2026-12-11".to_string());
        let data = CalendarData {
            auto_start_daemon: true,
            events: vec![ev],
        };
        save_calendar_data(&cal_path, &data).unwrap();
        let loaded = load_calendar_data(&cal_path).unwrap();
        assert_eq!(loaded, data);

        // Save from GUI without last_notified_date while schedule is unchanged -> preserves disk flag
        let mut gui_ev = sample_event(7, "2026-12-11", "15:00", Recurrence::None);
        gui_ev.title = "Renamed Event".to_string();
        gui_ev.last_notified_date = None;
        save_calendar_preserving_notified(
            &cal_path,
            &CalendarData {
                auto_start_daemon: true,
                events: vec![gui_ev],
            },
        )
        .unwrap();

        let merged = load_calendar_data(&cal_path).unwrap();
        assert_eq!(merged.events[0].title, "Renamed Event");
        assert_eq!(
            merged.events[0].last_notified_date.as_deref(),
            Some("2026-12-11")
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn marked_days_and_unit_render_correctly() {
        let events = vec![
            sample_event(1, "2026-12-05", "09:00", Recurrence::Weekly),
            sample_event(2, "2026-12-25", "12:00", Recurrence::None),
        ];
        let days = marked_days_for_month(&events, 2026, 12);
        assert_eq!(days, vec![5, 12, 19, 25, 26]);

        let unit = render_systemd_unit("/usr/bin/aurora-toolbox");
        assert!(unit.contains("ExecStart=/usr/bin/aurora-toolbox --reminder-daemon"));
        assert!(unit.contains("WantedBy=default.target"));
    }
}
