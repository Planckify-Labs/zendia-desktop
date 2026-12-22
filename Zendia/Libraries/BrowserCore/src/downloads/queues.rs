// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Queues: lists of downloads that start a few at a time, in order, when the queue runs. Each may have a schedule,
//! a data quota (no more than N bytes every H hours), retries for failed downloads, and something to do when it is
//! done. Everything here is pure: the stub backend asks which downloads to start and records what was transferred.

use super::scheduler::{Schedule, WhenDone};
use crate::model::{Download, DownloadId, DownloadKind, DownloadStatus};
use serde::{Deserialize, Serialize};

/// The queue every download is in unless put elsewhere. It runs whenever Zendia runs.
pub const MAIN_QUEUE: &str = "main";
/// "Download later": it runs only when started (or scheduled).
pub const LATER_QUEUE: &str = "later";

/// No more than `bytes` every `hours` hours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quota {
    pub bytes: u64,
    pub hours: u32,
}

/// How many videos and galleries download at once, whatever the queues allow.
pub const VIDEOS_AT_ONCE: usize = 3;

fn is_heavy(d: &Download) -> bool {
    matches!(d.kind, DownloadKind::Video | DownloadKind::Gallery)
}

impl Quota {
    pub fn window_secs(&self) -> u64 {
        u64::from(self.hours.max(1)) * 3600
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queue {
    pub id: String,
    pub name: String,
    /// Downloads running at once; 0 has no limit.
    #[serde(default = "three")]
    pub max_active: u32,
    /// Download ids in the order they start; rows not listed start after these, oldest first.
    #[serde(default)]
    pub order: Vec<u64>,
    /// Started (by hand or by its schedule) and not stopped.
    #[serde(default)]
    pub running: bool,
    #[serde(default)]
    pub quota: Option<Quota>,
    #[serde(default)]
    pub schedule: Schedule,
    /// Failed downloads are tried again this many times before the queue counts them as done.
    #[serde(default)]
    pub retry_failed: u32,
    #[serde(default)]
    pub when_done: WhenDone,
}

fn three() -> u32 {
    3
}

impl Queue {
    pub fn new(id: &str, name: &str, running: bool, max_active: u32) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            max_active,
            order: Vec::new(),
            running,
            quota: None,
            schedule: Schedule::default(),
            retry_failed: 0,
            when_done: WhenDone::Nothing,
        }
    }

    pub fn is_built_in(&self) -> bool {
        self.id == MAIN_QUEUE || self.id == LATER_QUEUE
    }
}

/// Bytes a queue transferred at a moment, for its quota.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageSample {
    pub at_unix: u64,
    pub bytes: u64,
}

/// Every queue, their usage, and retries spent. Persisted in `<profile>/downloads/queues.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueState {
    pub queues: Vec<Queue>,
    /// Usage per queue id, oldest first, trimmed to the longest quota window.
    #[serde(default)]
    pub usage: Vec<(String, UsageSample)>,
    /// Retries already made per download id.
    #[serde(default)]
    pub retries: Vec<(u64, u32)>,
    /// Queues whose when-done action already ran since they last started.
    #[serde(default)]
    pub done_fired: Vec<String>,
    #[serde(default = "one")]
    pub next_id: u64,
}

fn one() -> u64 {
    1
}

impl Default for QueueState {
    fn default() -> Self {
        Self {
            queues: vec![
                // Without a limit, adding a download starts it at once, as before queues existed.
                Queue::new(MAIN_QUEUE, "Main queue", true, 0),
                Queue::new(LATER_QUEUE, "Download later", false, 2),
            ],
            usage: Vec::new(),
            retries: Vec::new(),
            done_fired: Vec::new(),
            next_id: 1,
        }
    }
}

/// The queue a row is in.
pub fn queue_of(d: &Download) -> &str {
    d.queue_id.as_deref().unwrap_or(MAIN_QUEUE)
}

fn is_running(d: &Download) -> bool {
    matches!(
        d.status,
        DownloadStatus::InProgress
            | DownloadStatus::Probing
            | DownloadStatus::Verifying
            | DownloadStatus::WaitingToRetry { .. }
    )
}

impl QueueState {
    /// The queues' ids and names, in order, for menus.
    pub fn names(&self) -> Vec<(String, String)> {
        self.queues.iter().map(|q| (q.id.clone(), q.name.clone())).collect()
    }

    pub fn queue(&self, id: &str) -> Option<&Queue> {
        self.queues.iter().find(|q| q.id == id)
    }

    pub fn queue_mut(&mut self, id: &str) -> Option<&mut Queue> {
        self.queues.iter_mut().find(|q| q.id == id)
    }

    /// A new queue's id.
    pub fn allocate_id(&mut self) -> String {
        let id = format!("q{}", self.next_id.max(1));
        self.next_id = self.next_id.max(1) + 1;
        id
    }

    /// Bytes the queue transferred within its quota window before `now`.
    pub fn used_in_window(&self, queue_id: &str, now: u64) -> u64 {
        let Some(quota) = self.queue(queue_id).and_then(|q| q.quota) else {
            return 0;
        };
        let since = now.saturating_sub(quota.window_secs());
        self.usage
            .iter()
            .filter(|(q, s)| q == queue_id && s.at_unix > since)
            .map(|(_, s)| s.bytes)
            .sum()
    }

    /// When the quota lets the queue go on again: the moment enough old usage leaves the window. `None` when the
    /// quota is not reached.
    pub fn quota_resumes_at(&self, queue_id: &str, now: u64) -> Option<u64> {
        let quota = self.queue(queue_id)?.quota?;
        let mut used = self.used_in_window(queue_id, now);
        if used < quota.bytes {
            return None;
        }
        let since = now.saturating_sub(quota.window_secs());
        for (_, sample) in self.usage.iter().filter(|(q, s)| q == queue_id && s.at_unix > since) {
            used = used.saturating_sub(sample.bytes);
            if used < quota.bytes {
                return Some(sample.at_unix + quota.window_secs());
            }
        }
        Some(now + quota.window_secs())
    }

    /// Records bytes transferred by a download of `queue_id` and drops samples no quota can still see.
    pub fn record_transfer(&mut self, queue_id: &str, bytes: u64, now: u64) {
        if bytes == 0 || self.queue(queue_id).is_none_or(|q| q.quota.is_none()) {
            return;
        }
        // Samples within the same minute are merged, so the list stays short.
        match self.usage.last_mut() {
            Some((q, s)) if q == queue_id && now.saturating_sub(s.at_unix) < 60 => s.bytes += bytes,
            _ => self
                .usage
                .push((queue_id.to_string(), UsageSample { at_unix: now, bytes })),
        }
        let longest = self
            .queues
            .iter()
            .filter_map(|q| q.quota.map(|x| x.window_secs()))
            .max()
            .unwrap_or(0);
        let keep_after = now.saturating_sub(longest);
        self.usage.retain(|(_, s)| s.at_unix > keep_after);
    }

    /// Downloads of `queue_id` to start now: queued ones, in the queue's order, up to its free slots. None when the
    /// queue is stopped or over its quota.
    pub fn to_start(&self, queue_id: &str, downloads: &[Download], now: u64) -> Vec<DownloadId> {
        let mut picked = self.to_start_by_queue(queue_id, downloads, now);
        // Videos and galleries are heavy (a yt-dlp look-up each, a site that blocks many at once): however free the
        // queue, only a few run at a time, across every queue, and the rest wait their turn.
        let mut heavy = downloads.iter().filter(|d| is_heavy(d) && is_running(d)).count();
        picked.retain(|id| {
            let Some(d) = downloads.iter().find(|d| d.id == *id) else {
                return false;
            };
            if !is_heavy(d) {
                return true;
            }
            heavy += 1;
            heavy <= VIDEOS_AT_ONCE
        });
        picked
    }

    fn to_start_by_queue(&self, queue_id: &str, downloads: &[Download], now: u64) -> Vec<DownloadId> {
        let Some(queue) = self.queue(queue_id) else {
            return Vec::new();
        };
        if !queue.running || self.quota_resumes_at(queue_id, now).is_some() {
            return Vec::new();
        }
        let members: Vec<&Download> = downloads.iter().filter(|d| queue_of(d) == queue_id).collect();
        let active = members.iter().filter(|d| is_running(d)).count() as u32;
        let free = if queue.max_active == 0 {
            usize::MAX
        } else {
            queue.max_active.saturating_sub(active) as usize
        };
        let mut waiting: Vec<&Download> = members
            .into_iter()
            .filter(|d| d.status == DownloadStatus::Queued)
            .collect();
        let rank = |d: &Download| queue.order.iter().position(|id| *id == d.id.0).unwrap_or(usize::MAX);
        waiting.sort_by_key(|d| (rank(d), d.added_at_unix, d.id.0));
        waiting.into_iter().take(free).map(|d| d.id).collect()
    }

    /// Failed downloads of a running queue that may be tried again now (each up to `retry_failed` times).
    pub fn to_retry(&self, queue_id: &str, downloads: &[Download]) -> Vec<DownloadId> {
        let Some(queue) = self.queue(queue_id).filter(|q| q.running && q.retry_failed > 0) else {
            return Vec::new();
        };
        downloads
            .iter()
            .filter(|d| queue_of(d) == queue_id)
            .filter(|d| matches!(d.status, DownloadStatus::Failed { .. }))
            .filter(|d| d.error_info.as_ref().is_none_or(|e| e.retryable))
            .filter(|d| self.retries_of(d.id) < queue.retry_failed)
            .map(|d| d.id)
            .collect()
    }

    pub fn retries_of(&self, id: DownloadId) -> u32 {
        self.retries
            .iter()
            .find(|(d, _)| *d == id.0)
            .map(|(_, n)| *n)
            .unwrap_or(0)
    }

    pub fn note_retry(&mut self, id: DownloadId) {
        match self.retries.iter_mut().find(|(d, _)| *d == id.0) {
            Some((_, n)) => *n += 1,
            None => self.retries.push((id.0, 1)),
        }
    }

    /// Whether a running queue has nothing left: no queued or running members, and no failed one with a retry left.
    pub fn is_done(&self, queue_id: &str, downloads: &[Download]) -> bool {
        let Some(queue) = self.queue(queue_id).filter(|q| q.running) else {
            return false;
        };
        let members: Vec<&Download> = downloads.iter().filter(|d| queue_of(d) == queue_id).collect();
        !members.is_empty()
            && members
                .iter()
                .all(|d| !is_running(d) && d.status != DownloadStatus::Queued)
            && self.to_retry(&queue.id, downloads).is_empty()
    }

    /// Moves a download up (`-1`) or down (`+1`) in its queue's order.
    pub fn move_in_order(&mut self, queue_id: &str, downloads: &[Download], id: DownloadId, delta: i32) {
        let Some(queue) = self.queue_mut(queue_id) else {
            return;
        };
        // Make the order explicit for every member first.
        let mut members: Vec<&Download> = downloads.iter().filter(|d| queue_of(d) == queue_id).collect();
        members.sort_by_key(|d| {
            (
                queue.order.iter().position(|x| *x == d.id.0).unwrap_or(usize::MAX),
                d.added_at_unix,
                d.id.0,
            )
        });
        let mut order: Vec<u64> = members.iter().map(|d| d.id.0).collect();
        if let Some(at) = order.iter().position(|x| *x == id.0) {
            let to = (at as i64 + i64::from(delta)).clamp(0, order.len() as i64 - 1) as usize;
            let item = order.remove(at);
            order.insert(to, item);
        }
        queue.order = order;
    }
}

pub fn queues_path(profile_downloads_dir: &std::path::Path) -> std::path::PathBuf {
    profile_downloads_dir.join("queues.json")
}

pub fn load_queues(path: &std::path::Path) -> Result<QueueState, String> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let mut state: QueueState =
                serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            // The two built-in queues are always there.
            for built_in in QueueState::default().queues {
                if state.queue(&built_in.id).is_none() {
                    state.queues.insert(0, built_in);
                }
            }
            Ok(state)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(QueueState::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

pub fn save_queues(path: &std::path::Path, state: &QueueState) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(state).map_err(std::io::Error::other)?)?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DownloadError;
    use crate::model::DownloadErrorKind;

    fn row(id: u64, queue: &str, status: DownloadStatus, added: u64) -> Download {
        Download {
            id: DownloadId(id),
            queue_id: Some(queue.to_string()),
            status,
            added_at_unix: added,
            ..Download::default()
        }
    }

    /// A playlist of 577 videos in a queue without a limit: three run at a time; plain files are not held back.
    #[test]
    fn only_a_few_videos_run_at_once_even_without_a_limit() {
        let state = QueueState::default();
        let video = |id: u64, status: DownloadStatus| Download {
            kind: DownloadKind::Video,
            ..row(id, MAIN_QUEUE, status, id)
        };
        let mut rows: Vec<Download> = (1..=577).map(|i| video(i, DownloadStatus::Queued)).collect();
        rows.push(row(1000, MAIN_QUEUE, DownloadStatus::Queued, 0));
        rows.push(row(1001, MAIN_QUEUE, DownloadStatus::Queued, 0));
        let picked = state.to_start(MAIN_QUEUE, &rows, 0);
        assert_eq!(
            picked,
            vec![
                DownloadId(1000),
                DownloadId(1001),
                DownloadId(1),
                DownloadId(2),
                DownloadId(3)
            ]
        );
        // One video running: two more may start.
        rows[0].status = DownloadStatus::InProgress;
        let picked = state.to_start(MAIN_QUEUE, &rows, 0);
        assert_eq!(picked.iter().filter(|id| id.0 < 1000).count(), 2);
    }

    #[test]
    fn a_running_queue_fills_its_free_slots_in_order() {
        let mut state = QueueState::default();
        let id = state.allocate_id();
        let mut night = Queue::new(&id, "Night", false, 2);
        night.order = vec![5, 3];
        state.queues.push(night);
        let rows = vec![
            row(3, &id, DownloadStatus::Queued, 10),
            row(4, &id, DownloadStatus::Queued, 5),
            row(5, &id, DownloadStatus::Queued, 20),
            row(6, &id, DownloadStatus::InProgress, 1),
            row(7, MAIN_QUEUE, DownloadStatus::Queued, 1),
        ];
        assert!(state.to_start(&id, &rows, 0).is_empty(), "stopped");
        state.queue_mut(&id).unwrap().running = true;
        assert_eq!(
            state.to_start(&id, &rows, 0),
            vec![DownloadId(5)],
            "one slot left, order first"
        );
        state.queue_mut(&id).unwrap().max_active = 4;
        assert_eq!(
            state.to_start(&id, &rows, 0),
            vec![DownloadId(5), DownloadId(3), DownloadId(4)]
        );
        assert_eq!(state.to_start(MAIN_QUEUE, &rows, 0), vec![DownloadId(7)]);
        assert!(state.to_start(LATER_QUEUE, &rows, 0).is_empty());

        state.move_in_order(&id, &rows, DownloadId(4), -2);
        assert_eq!(state.queue(&id).unwrap().order[..3], [5, 4, 3]);
    }

    #[test]
    fn a_quota_window_stops_and_releases_a_queue() {
        let mut state = QueueState::default();
        state.queue_mut(MAIN_QUEUE).unwrap().quota = Some(Quota { bytes: 1_000, hours: 1 });
        let rows = vec![row(1, MAIN_QUEUE, DownloadStatus::Queued, 0)];
        state.record_transfer(MAIN_QUEUE, 600, 1_000);
        assert_eq!(state.to_start(MAIN_QUEUE, &rows, 1_100), vec![DownloadId(1)]);
        state.record_transfer(MAIN_QUEUE, 500, 2_000);
        assert_eq!(state.used_in_window(MAIN_QUEUE, 2_000), 1_100);
        assert!(state.to_start(MAIN_QUEUE, &rows, 2_000).is_empty(), "over quota");
        // Once the first sample leaves the hour, 500 bytes remain in the window: under the quota again.
        assert_eq!(state.quota_resumes_at(MAIN_QUEUE, 2_000), Some(1_000 + 3_600));
        assert_eq!(state.to_start(MAIN_QUEUE, &rows, 4_601), vec![DownloadId(1)]);
        // Samples within a minute merge.
        state.record_transfer(MAIN_QUEUE, 1, 2_030);
        assert_eq!(state.usage.len(), 2);
    }

    #[test]
    fn retries_and_done() {
        let mut state = QueueState::default();
        state.queue_mut(MAIN_QUEUE).unwrap().retry_failed = 2;
        let mut failed = row(1, MAIN_QUEUE, DownloadStatus::Failed { reason: "x".into() }, 0);
        failed.error_info = Some(DownloadError {
            kind: DownloadErrorKind::Timeout,
            message: "x".into(),
            retryable: true,
        });
        let rows = vec![failed, row(2, MAIN_QUEUE, DownloadStatus::Completed, 0)];
        assert_eq!(state.to_retry(MAIN_QUEUE, &rows), vec![DownloadId(1)]);
        assert!(!state.is_done(MAIN_QUEUE, &rows), "a retry is left");
        state.note_retry(DownloadId(1));
        state.note_retry(DownloadId(1));
        assert!(state.to_retry(MAIN_QUEUE, &rows).is_empty());
        assert!(state.is_done(MAIN_QUEUE, &rows));
        assert!(!state.is_done(LATER_QUEUE, &rows), "a stopped queue is never done");
    }

    #[test]
    fn saved_queues_keep_the_built_in_ones() {
        let dir = std::env::temp_dir().join(format!("zendia-queues-{}", std::process::id()));
        let path = queues_path(&dir);
        let mut state = QueueState::default();
        state.queues.retain(|q| q.id != LATER_QUEUE);
        save_queues(&path, &state).unwrap();
        let loaded = load_queues(&path).unwrap();
        assert!(loaded.queue(LATER_QUEUE).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
