/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Builds an object store from all of its rows at once. A messenger's index of words has millions of records, which take
//! many times as long to insert one after the other as to sort, and most of their keys are the same few words, each of
//! which this decodes once.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use super::row_format::{Row, decode, read_length, take_key};
use super::store::{KeysOfRecord, ObjectStore, References, Value};
use crate::indexed_db::key::Key;
use crate::indexed_db::key_range::OrderedKey;

pub(super) struct BulkLoad {
    records: Vec<(OrderedKey, Value)>,
    indexes: Vec<IndexLoad>,
}

struct IndexLoad {
    id: u64,
    // Every key once, and where it is by its bytes.
    keys: Vec<OrderedKey>,
    positions: HashMap<Box<[u8]>, u32>,
    // The positions of a record and of a key it has in this index. Those of one record follow each other.
    entries: Vec<(u32, u32)>,
}

impl BulkLoad {
    pub fn new(store: &ObjectStore) -> Self {
        Self {
            records: Vec::new(),
            indexes: store
                .indexes
                .iter()
                .map(|index| IndexLoad {
                    id: index.id,
                    keys: Vec::new(),
                    positions: HashMap::new(),
                    entries: Vec::new(),
                })
                .collect(),
        }
    }

    /// Returns none if the row can't be read. What was added is of no use then.
    pub fn add(&mut self, key: &[u8], value: Value, mut index_keys: &[u8]) -> Option<()> {
        let key = OrderedKey(Rc::new(decode::<Key>(key)?));
        let record = u32::try_from(self.records.len()).ok()?;
        self.records.push((key, value));
        for _ in 0..read_length(&mut index_keys, 1)? {
            let id = u64::read(&mut index_keys)?;
            let mut index = self.indexes.iter_mut().find(|index| index.id == id);
            for _ in 0..read_length(&mut index_keys, 1)? {
                let bytes = take_key(&mut index_keys)?;
                // NB: Index keys of an index that no longer exists are dropped.
                if let Some(index) = &mut index {
                    let position = index.position_of(bytes)?;
                    index.entries.push((record, position));
                }
            }
        }
        index_keys.is_empty().then_some(())
    }

    pub fn finish(self, store: &mut ObjectStore) {
        let Self { records, indexes } = self;
        let Some(order) = sorted_positions(records.len(), |position| &records[position].0) else {
            return Self { records, indexes }.insert_one_by_one(store);
        };
        let mut rank_of_record = vec![0u32; records.len()];
        for (rank, &record) in order.iter().enumerate() {
            rank_of_record[record as usize] = rank as u32;
        }
        let mut built = Vec::with_capacity(indexes.len());
        for index in &indexes {
            let Some(parts) = index.build(&records, &order, &rank_of_record) else {
                return Self { records, indexes }.insert_one_by_one(store);
            };
            built.push((index.id, parts));
        }
        for (id, (references, keys_of_record)) in built {
            let index = store.indexes.iter_mut().find(|index| index.id == id);
            index
                .expect("it's an index of the store")
                .set_records(references, keys_of_record);
        }
        store.set_records(order.iter().map(|&record| records[record as usize].clone()).collect());
    }

    /// For rows that Ladybird doesn't write, of which two have equal keys: The later one counts.
    fn insert_one_by_one(self, store: &mut ObjectStore) {
        let mut entries: Vec<_> = self
            .indexes
            .iter()
            .map(|index| index.entries.iter().peekable())
            .collect();
        for (position, (key, value)) in self.records.into_iter().enumerate() {
            let mut index_keys = Vec::new();
            for (index, entries) in self.indexes.iter().zip(&mut entries) {
                let mut keys = Vec::new();
                while let Some((_, key)) = entries.next_if(|(record, _)| *record as usize == position) {
                    keys.push(index.keys[*key as usize].key().as_ref().clone());
                }
                index_keys.push((index.id, keys));
            }
            store.load_record(key.key().as_ref().clone(), value, index_keys);
        }
    }
}

type IndexParts = (Vec<(OrderedKey, References)>, Vec<(OrderedKey, KeysOfRecord)>);

impl IndexLoad {
    fn position_of(&mut self, bytes: &[u8]) -> Option<u32> {
        if let Some(&position) = self.positions.get(bytes) {
            return Some(position);
        }
        let position = u32::try_from(self.keys.len()).ok()?;
        self.keys.push(OrderedKey(Rc::new(decode::<Key>(bytes)?)));
        self.positions.insert(bytes.into(), position);
        Some(position)
    }

    /// What Index::set_records() takes, or none if two keys are equal, or one record has a key twice.
    fn build(&self, records: &[(OrderedKey, Value)], order: &[u32], rank_of_record: &[u32]) -> Option<IndexParts> {
        let order_of_keys = sorted_positions(self.keys.len(), |position| &self.keys[position])?;
        let mut rank_of_key = vec![0u32; self.keys.len()];
        for (rank, &key) in order_of_keys.iter().enumerate() {
            rank_of_key[key as usize] = rank as u32;
        }

        // NB: Sorting numbers takes a small part of the time that sorting the keys themselves would.
        let mut sorted: Vec<u64> = self
            .entries
            .iter()
            .map(|&(record, key)| {
                (u64::from(rank_of_key[key as usize]) << 32) | u64::from(rank_of_record[record as usize])
            })
            .collect();
        sorted.sort_unstable();
        if sorted.array_windows().any(|[a, b]| a == b) {
            return None;
        }
        let primary_key = |entry: &u64| records[order[(*entry & 0xffff_ffff) as usize] as usize].0.clone();
        let references = sorted
            .chunk_by(|a, b| a >> 32 == b >> 32)
            .map(|entries| {
                let key = self.keys[order_of_keys[(entries[0] >> 32) as usize] as usize].clone();
                let references = match entries {
                    [entry] => References::One(primary_key(entry)),
                    entries => References::Many(entries.iter().map(primary_key).collect::<BTreeSet<_>>()),
                };
                (key, references)
            })
            .collect();
        drop(sorted);

        let mut start_of_record = vec![0u32; records.len() + 1];
        for &(record, _) in &self.entries {
            start_of_record[record as usize + 1] += 1;
        }
        for record in 0..records.len() {
            start_of_record[record + 1] += start_of_record[record];
        }
        let keys_of_record = order
            .iter()
            .filter_map(|&record| {
                let range = start_of_record[record as usize] as usize..start_of_record[record as usize + 1] as usize;
                let key = |&(_, key): &(u32, u32)| self.keys[key as usize].clone();
                let keys = match &self.entries[range] {
                    [] => return None,
                    [entry] => KeysOfRecord::One(key(entry)),
                    entries => KeysOfRecord::Many(entries.iter().map(key).collect()),
                };
                Some((records[record as usize].0.clone(), keys))
            })
            .collect();
        Some((references, keys_of_record))
    }
}

/// The positions of keys in the order of the keys, or none if two of them are equal.
fn sorted_positions<'a>(count: usize, key: impl Fn(usize) -> &'a OrderedKey) -> Option<Vec<u32>> {
    let mut order: Vec<u32> = (0..u32::try_from(count).ok()?).collect();
    order.sort_unstable_by(|&a, &b| key(a as usize).cmp(key(b as usize)));
    let has_equal_keys = order.array_windows().any(|&[a, b]| key(a as usize) == key(b as usize));
    (!has_equal_keys).then_some(order)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::indexed_db::Name;
    use crate::indexed_db::backend::row_format::{PersistedIndexKeys, encode};
    use crate::indexed_db::backend::store::{Index, KeyPath};
    use crate::indexed_db::key_range::KeyRange;

    type Rows = Vec<(Vec<u8>, u64, Vec<u8>)>;

    fn row(key: &Key, length: u64, index_keys: Vec<(u64, Vec<Key>)>) -> (Vec<u8>, u64, Vec<u8>) {
        let index_keys: Vec<_> = index_keys
            .into_iter()
            .map(|(index, keys)| PersistedIndexKeys { index, keys })
            .collect();
        (encode(key).unwrap(), length, encode(&index_keys).unwrap())
    }

    fn number(value: f64) -> Key {
        Key::create_number(value).as_ref().clone()
    }

    fn string(value: &str) -> Key {
        Key::create_string(ak::Utf16String::from_utf16(&Name::from(value).0))
            .as_ref()
            .clone()
    }

    fn empty_store() -> ObjectStore {
        let mut store = ObjectStore::new(1, Name::from("store"), None, false);
        for id in [2, 3] {
            let key_path = KeyPath::String(Name::from("path"));
            store
                .indexes
                .push(Index::new(id, Name::from("index"), key_path, false, true));
        }
        store
    }

    fn load(rows: &Rows, one_by_one: bool) -> ObjectStore {
        let mut store = empty_store();
        let mut load = BulkLoad::new(&store);
        for (key, length, index_keys) in rows {
            load.add(key, Value::Row(*length), index_keys).unwrap();
        }
        if one_by_one {
            load.insert_one_by_one(&mut store);
        } else {
            load.finish(&mut store);
        }
        store
    }

    /// Everything that a store tells of its records.
    fn contents(store: &ObjectStore) -> Vec<Vec<u8>> {
        let bytes = |key: &OrderedKey| encode(key.key().as_ref()).unwrap();
        let mut contents = vec![store.bytes().to_le_bytes().to_vec()];
        for (key, value) in &store.records {
            contents.push(bytes(key));
            contents.push(value.length().to_le_bytes().to_vec());
            for (index, keys) in store.index_keys_by_id(key) {
                contents.push(encode(&PersistedIndexKeys { index, keys }).unwrap());
            }
        }
        for index in &store.indexes {
            for (key, primary_key) in index.records_in_range(&KeyRange::unbounded()) {
                contents.push([bytes(key), bytes(primary_key)].concat());
            }
        }
        contents
    }

    fn assert_same(rows: &Rows) {
        let (mut bulk, mut one_by_one) = (load(rows, false), load(rows, true));
        assert!(contents(&bulk) == contents(&one_by_one));
        // NB: What's removed shows whether both know the index keys of each record.
        let range = KeyRange {
            lower: Some(number(20.0)),
            ..KeyRange::unbounded()
        };
        for store in [&mut bulk, &mut one_by_one] {
            store.delete_records(&range, &mut Vec::new());
        }
        assert!(contents(&bulk) == contents(&one_by_one));
        for store in [&mut bulk, &mut one_by_one] {
            store.clear(&mut Vec::new());
            assert_eq!(store.bytes(), empty_store().bytes());
            assert!(store.indexes.iter().all(Index::is_empty));
        }
    }

    #[test]
    fn a_bulk_load_builds_what_inserting_each_record_does() {
        let mut state = 1u64;
        let mut random = |below: u64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) % below
        };
        let mut rows = Rows::new();
        for position in 0..500u64 {
            let key = match position % 3 {
                0 => number((position * 7919 % 500) as f64),
                1 => Key::create_binary(format!("record {}", position * 7919 % 500).into_bytes())
                    .as_ref()
                    .clone(),
                _ => Key::create_array(vec![Rc::new(number(position as f64)), Rc::new(string("e"))])
                    .as_ref()
                    .clone(),
            };
            let mut words: Vec<u64> = (0..random(9)).map(|_| random(40)).collect();
            words.sort_unstable();
            words.dedup();
            let words = words.iter().map(|word| string(&format!("w{word}"))).collect();
            let mut index_keys = vec![(2, words)];
            if random(2) == 0 {
                index_keys.push((3, vec![number(random(1000) as f64)]));
            }
            // NB: An index that was deleted, whose keys count for nothing.
            index_keys.push((9, vec![string("gone")]));
            rows.push(row(&key, random(1000), index_keys));
        }
        assert_same(&rows);
        assert_same(&Rows::new());
    }

    #[test]
    fn equal_keys_load_as_if_each_was_inserted() {
        assert_same(&vec![
            row(&number(0.0), 1, vec![(2, vec![number(5.0)])]),
            row(&number(-0.0), 2, vec![(2, vec![number(6.0)])]),
            row(&number(1.0), 3, vec![(2, vec![number(0.0)])]),
            row(&number(2.0), 4, vec![(2, vec![number(-0.0)])]),
        ]);
        assert_same(&vec![row(&number(1.0), 1, vec![(2, vec![number(5.0), number(5.0)])])]);
    }

    #[test]
    fn rows_that_are_cut_off_are_refused() {
        let (key, _, index_keys) = row(&number(1.0), 1, vec![(2, vec![string("word"), number(5.0)])]);
        let add = |key: &[u8], index_keys: &[u8]| BulkLoad::new(&empty_store()).add(key, Value::Row(1), index_keys);
        assert!(add(&key, &index_keys).is_some());
        for end in 0..index_keys.len() {
            assert!(add(&key, &index_keys[..end]).is_none());
        }
        assert!(add(&key, &[&index_keys[..], &[0]].concat()).is_none());
        assert!(add(&key[1..], &index_keys).is_none());
    }
}
