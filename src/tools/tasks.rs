use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::Local;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TaskPriority {
    Low,
    #[default]
    Normal,
    High,
    Urgent,
}

impl TaskPriority {
    pub const ALL: [Self; 4] = [Self::Low, Self::Normal, Self::High, Self::Urgent];

    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Normal => "Normal",
            Self::High => "High",
            Self::Urgent => "Urgent",
        }
    }

    pub fn css_class(self) -> &'static str {
        match self {
            Self::Low => "task-prio-low",
            Self::Normal => "task-prio-normal",
            Self::High => "task-prio-high",
            Self::Urgent => "task-prio-urgent",
        }
    }

    pub fn rank(self) -> u8 {
        match self {
            Self::Low => 0,
            Self::Normal => 1,
            Self::High => 2,
            Self::Urgent => 3,
        }
    }

    pub fn from_index(idx: u32) -> Self {
        Self::ALL.get(idx as usize).copied().unwrap_or(Self::Normal)
    }

    pub fn index(self) -> u32 {
        Self::ALL
            .iter()
            .position(|p| *p == self)
            .unwrap_or(1) as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TaskStatus {
    #[default]
    Queued,
    InProgress,
    Blocked,
    Done,
}

impl TaskStatus {
    pub const ALL: [Self; 4] = [Self::Queued, Self::InProgress, Self::Blocked, Self::Done];

    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::InProgress => "In Progress",
            Self::Blocked => "Blocked",
            Self::Done => "Done",
        }
    }

    pub fn css_class(self) -> &'static str {
        match self {
            Self::Queued => "task-status-queued",
            Self::InProgress => "task-status-progress",
            Self::Blocked => "task-status-blocked",
            Self::Done => "task-status-done",
        }
    }

    pub fn is_unfinished(self) -> bool {
        self != Self::Done
    }

    pub fn from_index(idx: u32) -> Self {
        Self::ALL.get(idx as usize).copied().unwrap_or(Self::Queued)
    }

    pub fn index(self) -> u32 {
        Self::ALL
            .iter()
            .position(|s| *s == self)
            .unwrap_or(0) as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskFilter {
    Queue,
    InProgress,
    Done,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TaskStats {
    pub queued: usize,
    pub in_progress: usize,
    pub blocked: usize,
    pub done: usize,
    pub urgent_unfinished: usize,
}

impl TaskStats {
    pub fn unfinished(self) -> usize {
        self.queued + self.in_progress + self.blocked
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskItem {
    pub id: u64,
    pub title: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub priority: TaskPriority,
    #[serde(default)]
    pub status: TaskStatus,
    #[serde(default)]
    pub tag: String,
    pub created_at: String,
    #[serde(default)]
    pub completed_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct TaskQueueData {
    #[serde(default)]
    pub tasks: Vec<TaskItem>,
}

pub fn validate_task_title(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Job title cannot be empty".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn normalize_tag(raw: &str) -> String {
    raw.trim().trim_start_matches('#').trim().to_string()
}

pub fn now_timestamp_string() -> String {
    Local::now().format("%Y-%m-%d %H:%M").to_string()
}

fn next_task_id(tasks: &[TaskItem]) -> u64 {
    tasks.iter().map(|t| t.id).max().unwrap_or(0) + 1
}

pub fn enqueue_task(
    data: &mut TaskQueueData,
    title: &str,
    notes: &str,
    priority: TaskPriority,
    tag: &str,
    to_front: bool,
) -> Result<u64, String> {
    let clean_title = validate_task_title(title)?;
    let id = next_task_id(&data.tasks);
    let item = TaskItem {
        id,
        title: clean_title,
        notes: notes.trim().to_string(),
        priority,
        status: TaskStatus::Queued,
        tag: normalize_tag(tag),
        created_at: now_timestamp_string(),
        completed_at: None,
    };

    if to_front {
        data.tasks.insert(0, item);
    } else {
        // Insert right before any trailing block of completed tasks so unfinished jobs stay together
        let trailing_done_start = data
            .tasks
            .iter()
            .rposition(|t| t.status.is_unfinished())
            .map(|idx| idx + 1)
            .unwrap_or(0);
        data.tasks.insert(trailing_done_start, item);
    }

    Ok(id)
}

pub fn update_task(
    data: &mut TaskQueueData,
    id: u64,
    title: &str,
    notes: &str,
    priority: TaskPriority,
    status: TaskStatus,
    tag: &str,
) -> Result<(), String> {
    let clean_title = validate_task_title(title)?;
    let Some(task) = data.tasks.iter_mut().find(|t| t.id == id) else {
        return Err(format!("Job #{id} not found"));
    };

    task.title = clean_title;
    task.notes = notes.trim().to_string();
    task.priority = priority;
    task.tag = normalize_tag(tag);
    if task.status != status {
        task.status = status;
        task.completed_at = if status == TaskStatus::Done {
            Some(now_timestamp_string())
        } else {
            None
        };
    } else if status == TaskStatus::Done && task.completed_at.is_none() {
        task.completed_at = Some(now_timestamp_string());
    }

    Ok(())
}

pub fn set_task_status(data: &mut TaskQueueData, id: u64, status: TaskStatus) -> bool {
    let Some(task) = data.tasks.iter_mut().find(|t| t.id == id) else {
        return false;
    };
    task.status = status;
    task.completed_at = if status == TaskStatus::Done {
        Some(now_timestamp_string())
    } else {
        None
    };
    true
}

pub fn delete_task(data: &mut TaskQueueData, id: u64) -> bool {
    let before = data.tasks.len();
    data.tasks.retain(|t| t.id != id);
    data.tasks.len() != before
}

pub fn move_task_up(data: &mut TaskQueueData, id: u64, only_unfinished: bool) -> bool {
    let Some(curr_idx) = data.tasks.iter().position(|t| t.id == id) else {
        return false;
    };
    let prev_idx = (0..curr_idx)
        .rev()
        .find(|&i| !only_unfinished || data.tasks[i].status.is_unfinished());
    let Some(target) = prev_idx else {
        return false;
    };
    data.tasks.swap(curr_idx, target);
    true
}

pub fn move_task_down(data: &mut TaskQueueData, id: u64, only_unfinished: bool) -> bool {
    let Some(curr_idx) = data.tasks.iter().position(|t| t.id == id) else {
        return false;
    };
    let next_idx = ((curr_idx + 1)..data.tasks.len())
        .find(|&i| !only_unfinished || data.tasks[i].status.is_unfinished());
    let Some(target) = next_idx else {
        return false;
    };
    data.tasks.swap(curr_idx, target);
    true
}

pub fn move_task_to_top(data: &mut TaskQueueData, id: u64) -> bool {
    let Some(curr_idx) = data.tasks.iter().position(|t| t.id == id) else {
        return false;
    };
    if curr_idx == 0 {
        return false;
    }
    let item = data.tasks.remove(curr_idx);
    data.tasks.insert(0, item);
    true
}

pub fn sort_unfinished_by_priority(data: &mut TaskQueueData) {
    let mut unfinished = Vec::with_capacity(data.tasks.len());
    let mut done = Vec::new();
    for task in data.tasks.drain(..) {
        if task.status.is_unfinished() {
            unfinished.push(task);
        } else {
            done.push(task);
        }
    }

    unfinished.sort_by(|a, b| {
        let a_active = a.status == TaskStatus::InProgress;
        let b_active = b.status == TaskStatus::InProgress;
        b_active
            .cmp(&a_active)
            .then_with(|| b.priority.rank().cmp(&a.priority.rank()))
    });

    data.tasks.extend(unfinished);
    data.tasks.extend(done);
}

pub fn clear_completed(data: &mut TaskQueueData) -> usize {
    let before = data.tasks.len();
    data.tasks.retain(|t| t.status.is_unfinished());
    before - data.tasks.len()
}

pub fn filter_tasks<'a>(
    tasks: &'a [TaskItem],
    filter: TaskFilter,
    query: &str,
) -> Vec<(Option<usize>, &'a TaskItem)> {
    let q = query.trim().to_lowercase();
    let tag_q = q.trim_start_matches('#');

    let mut queue_pos = 0usize;
    let mut out = Vec::new();

    for task in tasks {
        let pos = if task.status.is_unfinished() {
            queue_pos += 1;
            Some(queue_pos)
        } else {
            None
        };

        let matches_filter = match filter {
            TaskFilter::Queue => task.status.is_unfinished(),
            TaskFilter::InProgress => task.status == TaskStatus::InProgress,
            TaskFilter::Done => task.status == TaskStatus::Done,
            TaskFilter::All => true,
        };
        if !matches_filter {
            continue;
        }

        if !q.is_empty() {
            let matches_title = task.title.to_lowercase().contains(&q);
            let matches_notes = task.notes.to_lowercase().contains(&q);
            let matches_tag = !tag_q.is_empty() && task.tag.to_lowercase().contains(tag_q);
            if !(matches_title || matches_notes || matches_tag) {
                continue;
            }
        }

        out.push((pos, task));
    }

    out
}

pub fn queue_stats(tasks: &[TaskItem]) -> TaskStats {
    let mut stats = TaskStats::default();
    for t in tasks {
        match t.status {
            TaskStatus::Queued => stats.queued += 1,
            TaskStatus::InProgress => stats.in_progress += 1,
            TaskStatus::Blocked => stats.blocked += 1,
            TaskStatus::Done => stats.done += 1,
        }
        if t.status.is_unfinished() && t.priority == TaskPriority::Urgent {
            stats.urgent_unfinished += 1;
        }
    }
    stats
}

pub fn next_unfinished_task(tasks: &[TaskItem]) -> Option<&TaskItem> {
    tasks
        .iter()
        .find(|t| t.status == TaskStatus::InProgress)
        .or_else(|| tasks.iter().find(|t| t.status.is_unfinished()))
}

fn xdg_config_home() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .or_else(|| std::env::var_os("APPDATA"))
        .or_else(|| std::env::var_os("LOCALAPPDATA"))
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn default_tasks_path() -> PathBuf {
    xdg_config_home().join("aurora-toolbox").join("tasks.json")
}

pub fn load_tasks_data(path: &Path) -> Result<TaskQueueData, String> {
    if !path.exists() {
        return Ok(TaskQueueData::default());
    }
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read tasks file '{}': {e}", path.display()))?;
    if raw.trim().is_empty() {
        return Ok(TaskQueueData::default());
    }
    serde_json::from_str::<TaskQueueData>(&raw)
        .map_err(|e| format!("Failed to parse tasks JSON: {e}"))
}

pub fn save_tasks_data(path: &Path, data: &TaskQueueData) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create tasks directory: {e}"))?;
    }
    let json = serde_json::to_string_pretty(data)
        .map_err(|e| format!("Failed to serialize tasks data: {e}"))?;

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = path.with_extension(format!("json.tmp.{}.{}", std::process::id(), stamp));

    fs::write(&tmp_path, json.as_bytes())
        .map_err(|e| format!("Failed to write temporary tasks file: {e}"))?;
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to replace tasks file: {err}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_title_and_normalizes_tag() {
        assert!(validate_task_title("   ").is_err());
        assert_eq!(validate_task_title("  Fix audio buffer ").unwrap(), "Fix audio buffer");
        assert_eq!(normalize_tag("  #release "), "release");
        assert_eq!(normalize_tag("##backend"), "backend");
    }

    #[test]
    fn enqueue_back_keeps_unfinished_before_trailing_done_and_front_prepends() {
        let mut data = TaskQueueData::default();
        let id1 = enqueue_task(&mut data, "First", "", TaskPriority::Normal, "ui", false).unwrap();
        let id2 = enqueue_task(&mut data, "Second", "", TaskPriority::High, "", false).unwrap();
        assert!(set_task_status(&mut data, id2, TaskStatus::Done));
        assert!(data.tasks[1].completed_at.is_some());

        let id3 = enqueue_task(&mut data, "Third", "", TaskPriority::Low, "", false).unwrap();
        let id4 = enqueue_task(&mut data, "Urgent Top", "", TaskPriority::Urgent, "hotfix", true).unwrap();

        let ids: Vec<u64> = data.tasks.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![id4, id1, id3, id2]);
    }

    #[test]
    fn status_update_and_reordering_work() {
        let mut data = TaskQueueData::default();
        let id1 = enqueue_task(&mut data, "One", "", TaskPriority::Normal, "", false).unwrap();
        let id2 = enqueue_task(&mut data, "Two", "", TaskPriority::Normal, "", false).unwrap();
        let id3 = enqueue_task(&mut data, "Three", "", TaskPriority::Normal, "", false).unwrap();

        assert!(set_task_status(&mut data, id2, TaskStatus::Done));
        // Moving id3 up with only_unfinished=true skips done id2
        assert!(move_task_up(&mut data, id3, true));
        assert_eq!(
            data.tasks.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![id3, id2, id1]
        );

        assert!(move_task_down(&mut data, id3, true));
        assert_eq!(
            data.tasks.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![id1, id2, id3]
        );

        assert!(move_task_to_top(&mut data, id3));
        assert_eq!(data.tasks[0].id, id3);

        update_task(
            &mut data,
            id2,
            "Two reopened",
            "needs work",
            TaskPriority::High,
            TaskStatus::InProgress,
            "#ops",
        )
        .unwrap();
        let reopened = data.tasks.iter().find(|t| t.id == id2).unwrap();
        assert_eq!(reopened.title, "Two reopened");
        assert_eq!(reopened.tag, "ops");
        assert_eq!(reopened.status, TaskStatus::InProgress);
        assert!(reopened.completed_at.is_none());
    }

    #[test]
    fn sort_priority_filter_search_and_clear_done_behave_properly() {
        let mut data = TaskQueueData::default();
        let id1 = enqueue_task(&mut data, "Low task", "minor", TaskPriority::Low, "docs", false).unwrap();
        let id2 = enqueue_task(&mut data, "Urgent task", "crash fix", TaskPriority::Urgent, "bug", false).unwrap();
        let id3 = enqueue_task(&mut data, "Active normal", "working", TaskPriority::Normal, "cli", false).unwrap();
        let id4 = enqueue_task(&mut data, "Finished job", "old", TaskPriority::High, "old", false).unwrap();
        set_task_status(&mut data, id3, TaskStatus::InProgress);
        set_task_status(&mut data, id4, TaskStatus::Done);

        sort_unfinished_by_priority(&mut data);
        // Active InProgress comes first, then Urgent, then Low, then Done
        assert_eq!(
            data.tasks.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![id3, id2, id1, id4]
        );

        let queue_only = filter_tasks(&data.tasks, TaskFilter::Queue, "");
        assert_eq!(queue_only.len(), 3);
        assert_eq!(queue_only[0].0, Some(1));
        assert_eq!(queue_only[1].0, Some(2));
        assert_eq!(queue_only[2].0, Some(3));

        let by_tag = filter_tasks(&data.tasks, TaskFilter::Queue, "#bug");
        assert_eq!(by_tag.len(), 1);
        assert_eq!(by_tag[0].1.id, id2);
        assert_eq!(by_tag[0].0, Some(2));

        let stats = queue_stats(&data.tasks);
        assert_eq!(stats.queued, 2);
        assert_eq!(stats.in_progress, 1);
        assert_eq!(stats.done, 1);
        assert_eq!(stats.urgent_unfinished, 1);
        assert_eq!(next_unfinished_task(&data.tasks).unwrap().id, id3);

        assert_eq!(clear_completed(&mut data), 1);
        assert_eq!(data.tasks.len(), 3);
    }

    #[test]
    fn atomic_save_and_load_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("aurora_tasks_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let path = tmp.join("tasks.json");

        let mut data = TaskQueueData::default();
        enqueue_task(
            &mut data,
            "Build release pipeline",
            "Verify dpkg package",
            TaskPriority::High,
            "ci",
            false,
        )
        .unwrap();

        save_tasks_data(&path, &data).unwrap();
        let loaded = load_tasks_data(&path).unwrap();
        assert_eq!(loaded, data);

        let _ = fs::remove_dir_all(&tmp);
    }
}
