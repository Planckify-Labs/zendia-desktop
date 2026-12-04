// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Pure, zero-I/O dynamic byte-range segment planner over `[0, total_bytes)`.
//!
//! Tracks unclaimed, active, and completed segments together with committed on-disk intervals so workers can:
//! 1. Claim the largest unclaimed byte range when free;
//! 2. Split the largest remaining active segment at a 4 KiB-aligned midpoint when all unclaimed ranges are taken;
//! 3. Return unreceived tails to the unclaimed pool if a worker stalls, drops, or is replaced for low throughput;
//! 4. Determine the exact number of already-written preceding bytes (`<= 64`) available for overlap verification.

use zendia_download_protocol::SegmentSnapshot;

/// Default minimum segment remainder (`256 KiB`) required on each side of a dynamic split.
pub const DEFAULT_MIN_SPLIT_SIZE: u64 = 256 * 1024;

/// Preferred alignment boundary (`4 KiB`) when splitting an in-progress segment.
pub const SPLIT_ALIGNMENT: u64 = 4096;

/// Default overlap prefix length (`64` bytes) verified when opening a ranged request adjacent to written bytes.
pub const DEFAULT_OVERLAP_BYTES: u64 = 64;

/// Internal state of one contiguous half-open byte range `[start, end)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SegmentEntry {
    pub id: u32,
    pub start: u64,
    /// Exclusive upper bound (`start <= end <= total_bytes`).
    pub end: u64,
    /// Number of bytes already committed within `[start, end)`.
    pub received: u64,
    /// Worker currently downloading `[start + received, end)`, if active.
    pub owner: Option<u32>,
}

impl SegmentEntry {
    #[inline]
    pub fn len(&self) -> u64 {
        self.end.saturating_sub(self.start)
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn cursor(&self) -> u64 {
        self.start.saturating_add(self.received).min(self.end)
    }

    #[inline]
    pub fn remaining(&self) -> u64 {
        self.end.saturating_sub(self.cursor())
    }

    #[inline]
    pub fn is_complete(&self) -> bool {
        self.remaining() == 0
    }
}

/// Assignment returned when a free worker acquires work from [`SegmentPlanner`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkAssignment {
    pub segment_id: u32,
    pub worker_id: u32,
    /// First byte the worker still needs to write (`[write_start, end)`).
    pub write_start: u64,
    /// Exclusive end byte of the segment (`write_start < end` unless `total_bytes == 0`).
    pub end: u64,
    /// Number of already-committed bytes immediately preceding `write_start` (`<= max_overlap`) that must be
    /// re-requested and verified against the `.zdl.part` file before writing `write_start..end`.
    pub overlap_bytes: u64,
    /// If this assignment was created by splitting an active segment, records `(parent_segment_id, split_offset)`.
    pub split_from: Option<(u32, u64)>,
}

impl WorkAssignment {
    /// Inclusive HTTP `Range` start byte (`write_start - overlap_bytes`).
    #[inline]
    pub fn http_range_start(&self) -> u64 {
        self.write_start - self.overlap_bytes
    }

    /// Inclusive HTTP `Range` end byte (`end - 1`).
    #[inline]
    pub fn http_range_end_inclusive(&self) -> u64 {
        self.end.saturating_sub(1)
    }
}

/// Pure segment table over `[0, total_bytes)`.
#[derive(Clone, Debug)]
pub struct SegmentPlanner {
    total_bytes: u64,
    requested_connections: u32,
    host_limit: u32,
    min_split_size: u64,
    max_overlap_bytes: u64,
    next_segment_id: u32,
    segments: Vec<SegmentEntry>,
    /// Coalesced half-open `[start, end)` intervals already flushed/written into `.zdl.part`.
    present_ranges: Vec<(u64, u64)>,
}

impl SegmentPlanner {
    /// Creates a fresh planner over `[0, total_bytes)`.
    pub fn new(total_bytes: u64, requested_connections: u32, host_limit: u32, min_split_size: u64) -> Self {
        let mut segments = Vec::new();
        let mut next_segment_id = 0;
        if total_bytes > 0 {
            segments.push(SegmentEntry {
                id: 0,
                start: 0,
                end: total_bytes,
                received: 0,
                owner: None,
            });
            next_segment_id = 1;
        }
        Self {
            total_bytes,
            requested_connections: requested_connections.max(1),
            host_limit: host_limit.max(1),
            min_split_size: min_split_size.max(1),
            max_overlap_bytes: DEFAULT_OVERLAP_BYTES,
            next_segment_id,
            segments,
            present_ranges: Vec::new(),
        }
    }

    /// Reconstructs a planner from persisted [`SegmentSnapshot`] records and optional `present_ranges`.
    pub fn from_snapshots(
        total_bytes: u64,
        requested_connections: u32,
        host_limit: u32,
        min_split_size: u64,
        snapshots: &[SegmentSnapshot],
        saved_present_ranges: &[(u64, u64)],
    ) -> Option<Self> {
        if total_bytes == 0 {
            return Some(Self::new(0, requested_connections, host_limit, min_split_size));
        }
        if snapshots.is_empty() {
            return None;
        }

        let mut sorted = snapshots.to_vec();
        sorted.sort_by_key(|s| s.start);

        let mut entries = Vec::with_capacity(sorted.len());
        let mut cursor = 0u64;
        let mut max_id = 0u32;
        let mut present = Vec::new();

        for snap in &sorted {
            if snap.start != cursor {
                return None;
            }
            let excl_end = match snap.end {
                Some(incl) => incl.checked_add(1)?,
                None => total_bytes,
            };
            if excl_end <= snap.start || excl_end > total_bytes {
                return None;
            }
            let clamped_received = snap.received.min(excl_end - snap.start);
            if clamped_received > 0 {
                insert_present_interval(&mut present, snap.start, snap.start + clamped_received);
            }
            max_id = max_id.max(snap.index);
            entries.push(SegmentEntry {
                id: snap.index,
                start: snap.start,
                end: excl_end,
                received: clamped_received,
                owner: None,
            });
            cursor = excl_end;
        }

        if cursor < total_bytes {
            max_id = max_id.saturating_add(1);
            entries.push(SegmentEntry {
                id: max_id,
                start: cursor,
                end: total_bytes,
                received: 0,
                owner: None,
            });
        }

        for &(a, b) in saved_present_ranges {
            if a < b && b <= total_bytes {
                insert_present_interval(&mut present, a, b);
            }
        }

        Some(Self {
            total_bytes,
            requested_connections: requested_connections.max(1),
            host_limit: host_limit.max(1),
            min_split_size: min_split_size.max(1),
            max_overlap_bytes: DEFAULT_OVERLAP_BYTES,
            next_segment_id: max_id.saturating_add(1),
            segments: entries,
            present_ranges: present,
        })
    }

    pub fn with_max_overlap_bytes(mut self, overlap: u64) -> Self {
        self.max_overlap_bytes = overlap;
        self
    }

    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    pub fn requested_connections(&self) -> u32 {
        self.requested_connections
    }

    pub fn host_limit(&self) -> u32 {
        self.host_limit
    }

    pub fn effective_connection_limit(&self) -> u32 {
        self.requested_connections.min(self.host_limit).max(1)
    }

    pub fn set_requested_connections(&mut self, requested: u32) {
        self.requested_connections = requested.max(1);
    }

    pub fn set_host_limit(&mut self, host_limit: u32) {
        self.host_limit = host_limit.max(1);
    }

    pub fn active_worker_count(&self) -> u32 {
        self.segments.iter().filter(|s| s.owner.is_some()).count() as u32
    }

    pub fn total_received(&self) -> u64 {
        self.segments.iter().map(|s| s.received).sum()
    }

    pub fn is_complete(&self) -> bool {
        self.total_received() >= self.total_bytes
    }

    pub fn has_unclaimed_work(&self) -> bool {
        self.segments.iter().any(|s| s.owner.is_none() && s.remaining() > 0)
    }

    pub fn segments(&self) -> &[SegmentEntry] {
        &self.segments
    }

    pub fn present_ranges(&self) -> &[(u64, u64)] {
        &self.present_ranges
    }

    /// Returns the current exclusive `end` of `segment_id` (which may have shrunk if split by another worker).
    pub fn segment_end(&self, segment_id: u32) -> Option<u64> {
        self.segments.iter().find(|s| s.id == segment_id).map(|s| s.end)
    }

    /// Returns the remaining bytes on `segment_id`.
    pub fn segment_remaining(&self, segment_id: u32) -> u64 {
        self.segments
            .iter()
            .find(|s| s.id == segment_id)
            .map(SegmentEntry::remaining)
            .unwrap_or(0)
    }

    /// Returns how many contiguous bytes immediately before `offset` (`<= max_overlap_bytes`) are already present on disk.
    pub fn preceding_present_bytes(&self, offset: u64) -> u64 {
        if offset == 0 || self.max_overlap_bytes == 0 {
            return 0;
        }
        for &(start, end) in &self.present_ranges {
            if start < offset && offset <= end {
                return (offset - start).min(self.max_overlap_bytes);
            }
        }
        0
    }

    /// Claims the next unit of work for `worker_id` if within `min(requested_connections, host_limit)`.
    pub fn claim_work(&mut self, worker_id: u32) -> Option<WorkAssignment> {
        if self.total_bytes == 0 || self.is_complete() {
            return None;
        }

        // Release any stale ownership if the same worker_id somehow still held a completed/abandoned entry.
        self.release_worker(worker_id);

        if self.active_worker_count() >= self.effective_connection_limit() {
            return None;
        }

        // 1) Claim the largest unclaimed segment `[start, end)` with remaining bytes > 0.
        let best_unclaimed = self
            .segments
            .iter()
            .enumerate()
            .filter(|(_, s)| s.owner.is_none() && s.remaining() > 0)
            .max_by(|(_, a), (_, b)| a.remaining().cmp(&b.remaining()).then_with(|| b.start.cmp(&a.start)))
            .map(|(idx, _)| idx);

        if let Some(idx) = best_unclaimed {
            let write_start = self.segments[idx].cursor();
            let end = self.segments[idx].end;
            let seg_id = self.segments[idx].id;
            let overlap = self.preceding_present_bytes(write_start);
            self.segments[idx].owner = Some(worker_id);
            return Some(WorkAssignment {
                segment_id: seg_id,
                worker_id,
                write_start,
                end,
                overlap_bytes: overlap,
                split_from: None,
            });
        }

        // 2) Otherwise find the active segment with the largest remaining tail and split at a 4 KiB-aligned midpoint.
        let min_split = self.min_split_size;
        let best_active = self
            .segments
            .iter()
            .enumerate()
            .filter(|(_, s)| s.owner.is_some() && s.remaining() >= min_split.saturating_mul(2))
            .max_by(|(_, a), (_, b)| a.remaining().cmp(&b.remaining()).then_with(|| b.start.cmp(&a.start)))
            .map(|(idx, _)| idx)?;

        let parent_cursor = self.segments[best_active].cursor();
        let parent_end = self.segments[best_active].end;
        let parent_id = self.segments[best_active].id;
        let split_at = choose_aligned_midpoint(parent_cursor, parent_end, min_split)?;

        let new_id = self.next_segment_id;
        self.next_segment_id = self.next_segment_id.saturating_add(1);

        self.segments[best_active].end = split_at;
        let overlap = self.preceding_present_bytes(split_at);
        let new_seg = SegmentEntry {
            id: new_id,
            start: split_at,
            end: parent_end,
            received: 0,
            owner: Some(worker_id),
        };
        self.segments.insert(best_active + 1, new_seg);

        Some(WorkAssignment {
            segment_id: new_id,
            worker_id,
            write_start: split_at,
            end: parent_end,
            overlap_bytes: overlap,
            split_from: Some((parent_id, split_at)),
        })
    }

    /// Advances `segment_id` by up to `bytes`, clamping to the segment's current exclusive `end` (in case a concurrent
    /// split shortened the segment while the worker was reading). Returns the actual number of non-redundant bytes
    /// accepted and whether the segment is now complete.
    pub fn record_progress(&mut self, segment_id: u32, worker_id: u32, bytes: u64) -> (u64, bool) {
        let Some(seg) = self.segments.iter_mut().find(|s| s.id == segment_id) else {
            return (0, true);
        };
        if seg.owner != Some(worker_id) {
            return (0, seg.is_complete());
        }
        let write_from = seg.cursor();
        let accepted = bytes.min(seg.remaining());
        seg.received += accepted;
        let done = seg.is_complete();
        if done {
            seg.owner = None;
        }
        if accepted > 0 {
            insert_present_interval(&mut self.present_ranges, write_from, write_from + accepted);
        }
        (accepted, done)
    }

    /// Releases any segment currently owned by `worker_id` (e.g. on network drop, stall, slow-worker abort, or pause),
    /// leaving its unreceived tail `[start + received, end)` unclaimed so any worker can claim or split it.
    pub fn release_worker(&mut self, worker_id: u32) {
        for seg in &mut self.segments {
            if seg.owner == Some(worker_id) {
                seg.owner = None;
            }
        }
    }

    /// Releases every active worker (used on pause or shutdown before persisting `.zdl.json`).
    pub fn release_all_workers(&mut self) {
        for seg in &mut self.segments {
            seg.owner = None;
        }
    }

    /// Exports protocol [`SegmentSnapshot`] items for UI progress and `.zdl.json` persistence.
    pub fn snapshots(&self) -> Vec<SegmentSnapshot> {
        self.segments
            .iter()
            .map(|s| SegmentSnapshot {
                index: s.id,
                start: s.start,
                end: s.end.checked_sub(1),
                received: s.received,
                active: s.owner.is_some(),
                worker_id: s.owner,
            })
            .collect()
    }
}

fn choose_aligned_midpoint(cursor: u64, end: u64, min_split: u64) -> Option<u64> {
    let rem = end.checked_sub(cursor)?;
    if rem < min_split.saturating_mul(2) {
        return None;
    }
    let lo = cursor + min_split;
    let hi = end - min_split;
    if lo > hi {
        return None;
    }
    let raw_mid = cursor + rem / 2;
    let down = (raw_mid / SPLIT_ALIGNMENT) * SPLIT_ALIGNMENT;
    let up = raw_mid.div_ceil(SPLIT_ALIGNMENT) * SPLIT_ALIGNMENT;

    let down_ok = down >= lo && down <= hi;
    let up_ok = up >= lo && up <= hi;
    match (down_ok, up_ok) {
        (true, true) => {
            if raw_mid - down <= up - raw_mid {
                Some(down)
            } else {
                Some(up)
            }
        }
        (true, false) => Some(down),
        (false, true) => Some(up),
        (false, false) => Some(raw_mid),
    }
}

fn insert_present_interval(ranges: &mut Vec<(u64, u64)>, start: u64, end: u64) {
    if start >= end {
        return;
    }
    ranges.push((start, end));
    ranges.sort_unstable_by_key(|&(a, _)| a);
    let mut out: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
    for &(a, b) in ranges.iter() {
        if let Some(last) = out.last_mut()
            && a <= last.1
        {
            last.1 = last.1.max(b);
        } else {
            out.push((a, b));
        }
    }
    *ranges = out;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic SplitMix64 PRNG so randomized simulation failures are 100% reproducible by seed.
    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            Self(seed.wrapping_add(0x9E37_79B9_7F4A_7C15))
        }

        fn next_u64(&mut self) -> u64 {
            let mut z = self.0;
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        fn range(&mut self, lo_incl: u64, hi_incl: u64) -> u64 {
            if lo_incl >= hi_incl {
                return lo_incl;
            }
            lo_incl + (self.next_u64() % (hi_incl - lo_incl + 1))
        }
    }

    fn assert_planner_invariants(planner: &SegmentPlanner) {
        assert!(planner.active_worker_count() <= planner.effective_connection_limit());
        if planner.total_bytes() == 0 {
            assert!(planner.is_complete());
            return;
        }

        let segs = planner.segments();
        assert!(!segs.is_empty());
        assert_eq!(segs[0].start, 0);
        let mut cursor = 0u64;
        let mut owners = std::collections::HashSet::new();
        for seg in segs {
            assert_eq!(seg.start, cursor, "segments must tile [0, total_bytes) without gaps");
            assert!(seg.end > seg.start, "empty segment detected");
            assert!(seg.received <= seg.len(), "received exceeded segment length");
            if let Some(w) = seg.owner {
                assert!(!seg.is_complete(), "completed segment kept an active owner");
                assert!(owners.insert(w), "worker {w} owned two segments simultaneously");
            }
            cursor = seg.end;
        }
        assert_eq!(cursor, planner.total_bytes());
    }

    #[test]
    fn eight_workers_split_one_gib_into_eight_aligned_segments() {
        let gib = 1024 * 1024 * 1024u64;
        let mut planner = SegmentPlanner::new(gib, 8, 32, DEFAULT_MIN_SPLIT_SIZE);
        for w in 0..8 {
            let job = planner.claim_work(w).expect("each of 8 workers must get a segment");
            assert_eq!(job.overlap_bytes, 0, "no bytes written yet so overlap must be 0");
            assert_eq!(job.write_start % SPLIT_ALIGNMENT, 0);
        }
        assert!(planner.claim_work(8).is_none(), "9th worker capped by requested=8");
        assert_eq!(planner.segments().len(), 8);
        for seg in planner.segments() {
            assert_eq!(seg.len(), gib / 8);
        }
        assert_planner_invariants(&planner);
    }

    #[test]
    fn overlap_bytes_reflect_actual_present_data_on_disk() {
        let mut planner = SegmentPlanner::new(1_048_576, 4, 4, 16 * 1024);
        let w0 = planner.claim_work(0).unwrap();
        assert_eq!(w0.overlap_bytes, 0);

        // Worker 0 writes 100 KiB, then drops.
        let (accepted, done) = planner.record_progress(w0.segment_id, 0, 100 * 1024);
        assert_eq!(accepted, 100 * 1024);
        assert!(!done);
        planner.release_worker(0);

        // Resuming that segment at 100 KiB sees 64 committed bytes right before it!
        let resumed = planner.claim_work(1).unwrap();
        assert_eq!(resumed.write_start, 100 * 1024);
        assert_eq!(resumed.overlap_bytes, 64);
        assert_eq!(resumed.http_range_start(), 100 * 1024 - 64);
    }

    #[test]
    fn snapshot_restore_round_trips_cleanly() {
        let mut planner = SegmentPlanner::new(2 * 1024 * 1024, 4, 4, 64 * 1024);
        let a0 = planner.claim_work(0).unwrap();
        let a1 = planner.claim_work(1).unwrap();
        planner.record_progress(a0.segment_id, 0, 128 * 1024);
        planner.record_progress(a1.segment_id, 1, 64 * 1024);

        let snaps = planner.snapshots();
        let present = planner.present_ranges().to_vec();
        let restored = SegmentPlanner::from_snapshots(2 * 1024 * 1024, 4, 4, 64 * 1024, &snaps, &present).unwrap();
        assert_eq!(restored.total_received(), 192 * 1024);
        assert_eq!(restored.active_worker_count(), 0);
        assert_planner_invariants(&restored);
    }

    #[test]
    fn random_simulation_2500_runs_preserve_exact_coverage_disjointness_and_termination() {
        const RUNS: u64 = 2_500;

        for seed in 0..RUNS {
            let mut rng = Rng::new(seed);
            let total_bytes = match seed % 8 {
                0 => 0,
                1 => 1,
                2 => rng.range(2, 4095),
                3 => rng.range(4096, 128 * 1024),
                4 => rng.range(128 * 1024, 8 * 1024 * 1024),
                5 => rng.range(8 * 1024 * 1024, 256 * 1024 * 1024),
                6 => rng.range(256 * 1024 * 1024, 5 * 1024 * 1024 * 1024), // up to 5 GiB!
                _ => 1_000_003,                                            // prime size
            };

            let requested = rng.range(1, 32) as u32;
            let initial_host_limit = rng.range(1, 32) as u32;
            let min_split = match seed % 4 {
                0 => 16 * 1024,
                1 => 64 * 1024,
                2 => DEFAULT_MIN_SPLIT_SIZE,
                _ => 4096,
            };

            let mut planner = SegmentPlanner::new(total_bytes, requested, initial_host_limit, min_split);
            let mut committed_intervals: Vec<(u64, u64)> = Vec::new();
            let mut active_jobs: Vec<WorkAssignment> = Vec::new();
            let mut steps = 0usize;

            while !planner.is_complete() {
                steps += 1;
                assert!(steps < 200_000, "simulation seed {seed} failed to terminate");

                // Occasionally drop host_limit or adjust requested_connections dynamically.
                if rng.next_u64().is_multiple_of(17) {
                    let new_host_cap = rng.range(1, 32) as u32;
                    planner.set_host_limit(new_host_cap);
                }
                if rng.next_u64().is_multiple_of(23) {
                    let new_req = rng.range(1, 32) as u32;
                    planner.set_requested_connections(new_req);
                }

                // Spawn free workers up to effective limit.
                let limit = planner.effective_connection_limit();
                for wid in 0..32u32 {
                    if (active_jobs.len() as u32) >= limit {
                        break;
                    }
                    if active_jobs.iter().any(|j| j.worker_id == wid) {
                        continue;
                    }
                    if let Some(job) = planner.claim_work(wid) {
                        // Overlap bytes must already be present in committed_intervals!
                        if job.overlap_bytes > 0 {
                            let ov_start = job.write_start - job.overlap_bytes;
                            let covered = committed_intervals
                                .iter()
                                .any(|&(a, b)| a <= ov_start && job.write_start <= b);
                            assert!(
                                covered,
                                "seed {seed}: overlap range [{ov_start}, {}) was not on disk",
                                job.write_start
                            );
                        }
                        active_jobs.push(job);
                    }
                }

                assert!(
                    !active_jobs.is_empty(),
                    "seed {seed}: planner incomplete ({}/{}) with zero active workers",
                    planner.total_received(),
                    total_bytes
                );

                // Pick a random active worker to either advance at random speed or fail/stall mid-segment.
                let pick = (rng.next_u64() as usize) % active_jobs.len();
                let job = active_jobs[pick];

                // Ensure no other active worker's current segment overlaps our current `[cursor, seg_end)`.
                let cur_seg = planner
                    .segments()
                    .iter()
                    .find(|s| s.id == job.segment_id)
                    .expect("active segment must exist");
                let seg_cursor = cur_seg.cursor();
                let seg_end = cur_seg.end;

                if rng.next_u64().is_multiple_of(9) && planner.active_worker_count() >= 1 {
                    // Simulate worker drop / stall / slow replacement!
                    planner.release_worker(job.worker_id);
                    active_jobs.swap_remove(pick);
                } else {
                    // Advance by a random chunk (from 1 byte up to the whole segment + overshoot to test split clamping).
                    let rem = seg_end.saturating_sub(seg_cursor);
                    let chunk = if rem <= 1 {
                        1
                    } else if total_bytes > 64 * 1024 * 1024 {
                        // Scale chunk sizes for multi-GiB runs so each simulation completes in ~50-200 steps.
                        rng.range(1, (rem / 2).max(4 * 1024 * 1024) + 8192)
                    } else {
                        rng.range(1, rem.saturating_add(4096))
                    };

                    let (accepted, done) = planner.record_progress(job.segment_id, job.worker_id, chunk);
                    if accepted > 0 {
                        let write_interval = (seg_cursor, seg_cursor + accepted);
                        // Assert zero overlap with any previously committed non-overlap interval!
                        for &(a, b) in &committed_intervals {
                            assert!(
                                write_interval.1 <= a || write_interval.0 >= b,
                                "seed {seed}: byte range [{}, {}) committed twice (collided with [{a}, {b}))",
                                write_interval.0,
                                write_interval.1
                            );
                        }
                        insert_present_interval(&mut committed_intervals, write_interval.0, write_interval.1);
                    }
                    if done {
                        active_jobs.swap_remove(pick);
                    }
                }

                // Enforce invariant checks periodically and on completion.
                if steps.is_multiple_of(8) || planner.is_complete() {
                    // Note: active_worker_count can temporarily exceed effective_connection_limit right after a dynamic
                    // host_limit drop until excess workers finish or release; check segments tiling & uniqueness!
                    let segs = planner.segments();
                    let mut c = 0u64;
                    let mut owners = std::collections::HashSet::new();
                    for s in segs {
                        assert_eq!(s.start, c);
                        assert!(s.end > s.start);
                        if let Some(w) = s.owner {
                            assert!(owners.insert(w));
                        }
                        c = s.end;
                    }
                    assert_eq!(c, total_bytes);
                }
            }

            if total_bytes == 0 {
                assert!(committed_intervals.is_empty());
            } else {
                assert_eq!(
                    committed_intervals,
                    vec![(0, total_bytes)],
                    "seed {seed}: final committed intervals must equal [0, {total_bytes}) with zero missing bytes"
                );
            }
            assert_eq!(planner.total_received(), total_bytes);
        }
    }
}
