/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What is left of databases that were taken out of memory, on its way to be freed. A site can have millions of keys,
//! which take a second, so that happens a little at a time.
//!
//! Another thread would be no help: The allocator hands the memory of a thread that ended to the main thread as soon as
//! that collects, and what other threads then free waits for the main thread to go through it at once.

use std::collections::{btree_map, btree_set};
use std::time::{Duration, Instant};

use crate::indexed_db::backend::store::{Index, KeysOfRecord, ObjectStore, References, Value};
use crate::indexed_db::key_range::OrderedKey;

enum Leftover {
    Records(btree_map::IntoIter<OrderedKey, Value>),
    References(btree_map::IntoIter<OrderedKey, References>),
    KeysOfRecords(btree_map::IntoIter<OrderedKey, KeysOfRecord>),
    // NB: One index key can reference all records of an object store.
    ReferencesOfKey(btree_set::IntoIter<OrderedKey>),
}

#[derive(Default)]
pub(super) struct Leftovers(Vec<Leftover>);

impl Leftovers {
    pub(super) fn add(&mut self, store: ObjectStore) {
        self.0.push(Leftover::Records(store.records.into_iter()));
        for (records, keys_of_record) in store.indexes.into_iter().map(Index::into_records) {
            self.0.push(Leftover::References(records.into_iter()));
            self.0.push(Leftover::KeysOfRecords(keys_of_record.into_iter()));
        }
    }

    /// Frees for about this long, and returns whether there is more.
    pub(super) fn free(&mut self, time: Duration) -> bool {
        const STEPS_PER_LOOK_AT_THE_TIME: usize = 64;
        let start = Instant::now();
        while !self.0.is_empty() {
            for _ in 0..STEPS_PER_LOOK_AT_THE_TIME {
                self.free_one();
            }
            if start.elapsed() >= time {
                break;
            }
        }
        !self.0.is_empty()
    }

    fn free_one(&mut self) {
        let is_done = match self.0.last_mut() {
            None => return,
            Some(Leftover::Records(records)) => records.next().is_none(),
            Some(Leftover::KeysOfRecords(records)) => records.next().is_none(),
            Some(Leftover::ReferencesOfKey(keys)) => keys.next().is_none(),
            Some(Leftover::References(records)) => match records.next() {
                None => true,
                Some((_, References::One(_))) => false,
                Some((_, References::Many(keys))) => {
                    self.0.push(Leftover::ReferencesOfKey(keys.into_iter()));
                    false
                }
            },
        };
        if is_done {
            self.0.pop();
        }
    }
}
