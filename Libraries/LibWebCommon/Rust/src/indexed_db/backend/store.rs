/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

use std::collections::{BTreeMap, BTreeSet, btree_map};
use std::rc::Rc;

use libipc_rust::wire::{Decode, Encode};

use crate::indexed_db::Name;

use crate::indexed_db::backend::{Error, ErrorKind};
use crate::indexed_db::key::{Key, KeyType, KeyValue};
use crate::indexed_db::key_generator::{KeyGenerator, MAX_KEY_GENERATOR_VALUE};
use crate::indexed_db::key_range::{KeyRange, OrderedKey};

/// The longest value that a persistent backend keeps in memory. Sites have hundreds of megabytes of longer ones, which
/// take a few microseconds each to read when the site asks for them.
/// NB: Tests leave nearly all values in their rows, so that everything they check works with those.
pub const LARGEST_VALUE_IN_MEMORY: u64 = if cfg!(test) { 2 } else { 256 };

/// A record's value, serialized by the agent that stored it, https://w3c.github.io/IndexedDB/#object-store-record
#[derive(Clone)]
pub enum Value {
    Memory(Rc<Vec<u8>>),
    /// The value of the record's row, which has this many bytes. The row can't change while the record has this: Only
    /// a commit writes rows, and the records that it writes have their values in memory until then.
    Row(u64),
}

impl Value {
    pub fn length(&self) -> u64 {
        match self {
            Self::Memory(value) => value.len() as u64,
            Self::Row(length) => *length,
        }
    }
}

// https://w3c.github.io/IndexedDB/#key-path-construct
#[derive(Clone, Debug, PartialEq, Encode, Decode)]
pub enum KeyPath {
    String(Name),
    Sequence(Vec<Name>),
}

/// Marks a key the backend hasn't generated yet; replaced only at the store's key path.
pub const GENERATED_KEY_PLACEHOLDER: &[u8] = b"\xff\xfe\x00Ladybird generated key\x00\xfe\xff";

/// The keys an agent extracted from a value for one index, https://w3c.github.io/IndexedDB/#store-a-record-into-an-object-store
#[derive(Clone, Encode, Decode)]
pub enum IndexKeys {
    /// The keys to store the record under, none when the index key path yields no valid key. A key that is, or holds,
    /// the generated-key placeholder gets the generated key there.
    Keys(Vec<Key>),
}

fn is_placeholder(key: &Key) -> bool {
    key.r#type() == KeyType::Binary && key.value_as_byte_buffer() == GENERATED_KEY_PLACEHOLDER
}

/// Replace only at the store's key path; equal binary keys at other paths are application data.
fn with_generated_key(key: &Key, index_key_path: &KeyPath, store_key_path: &Name, generated: &Rc<Key>) -> Rc<Key> {
    match index_key_path {
        KeyPath::String(path) if path == store_key_path && is_placeholder(key) => generated.clone(),
        KeyPath::Sequence(paths) if key.r#type() == KeyType::Array && key.subkeys().len() == paths.len() => {
            Key::create_array(
                key.subkeys()
                    .iter()
                    .zip(paths)
                    .map(|(subkey, path)| {
                        if path == store_key_path && is_placeholder(subkey) {
                            generated.clone()
                        } else {
                            subkey.clone()
                        }
                    })
                    .collect(),
            )
        }
        _ => Rc::new(key.clone()),
    }
}

/// The keys of the object store records that one key of an index references: just one for most, which then takes no
/// allocation of its own. An index can have millions of these.
#[derive(Clone)]
pub(super) enum References {
    One(OrderedKey),
    Many(BTreeSet<OrderedKey>),
}

impl References {
    /// Returns whether the key is new.
    fn insert(&mut self, primary_key: OrderedKey) -> bool {
        match self {
            Self::One(key) if *key == primary_key => false,
            Self::One(key) => {
                *self = Self::Many(BTreeSet::from([key.clone(), primary_key]));
                true
            }
            Self::Many(keys) => keys.insert(primary_key),
        }
    }

    /// Returns whether the key was there, and whether none is left.
    fn remove(&mut self, primary_key: &OrderedKey) -> (bool, bool) {
        match self {
            // NB: The caller removes this whole then.
            Self::One(key) => (key == primary_key, key == primary_key),
            Self::Many(keys) => (keys.remove(primary_key), keys.is_empty()),
        }
    }

    fn iter(&self) -> impl DoubleEndedIterator<Item = &OrderedKey> {
        let (one, many) = match self {
            Self::One(key) => (Some(key), None),
            Self::Many(keys) => (None, Some(keys.iter())),
        };
        one.into_iter().chain(many.into_iter().flatten())
    }

    fn range(
        &self,
        range: (core::ops::Bound<OrderedKey>, core::ops::Bound<OrderedKey>),
    ) -> impl DoubleEndedIterator<Item = &OrderedKey> {
        use core::ops::RangeBounds;
        let (one, many) = match self {
            Self::One(key) => (range.contains(key).then_some(key), None),
            Self::Many(keys) => (None, Some(keys.range(range))),
        };
        one.into_iter().chain(many.into_iter().flatten())
    }
}

/// The index keys of one object store record, of which most indexes have one.
#[derive(Clone)]
pub(super) enum KeysOfRecord {
    One(OrderedKey),
    Many(Vec<OrderedKey>),
}

impl KeysOfRecord {
    fn push(&mut self, key: OrderedKey) {
        match self {
            Self::One(first) => *self = Self::Many(vec![first.clone(), key]),
            Self::Many(keys) => keys.push(key),
        }
    }

    fn as_slice(&self) -> &[OrderedKey] {
        match self {
            Self::One(key) => core::slice::from_ref(key),
            Self::Many(keys) => keys,
        }
    }
}

// https://w3c.github.io/IndexedDB/#index-construct
#[derive(Clone)]
pub struct Index {
    // NB: A number that stays the index's own while it exists, whatever its name, which its persisted records use.
    pub id: u64,
    pub name: Name,
    pub key_path: KeyPath,
    pub unique: bool,
    pub multi_entry: bool,

    records: BTreeMap<OrderedKey, References>,

    // The index keys of each referenced object store record, so removing a record's index records needs no scan.
    keys_of_record: BTreeMap<OrderedKey, KeysOfRecord>,

    bytes: u64,
}

impl Index {
    pub fn new(id: u64, name: Name, key_path: KeyPath, unique: bool, multi_entry: bool) -> Self {
        Self {
            id,
            name,
            key_path,
            unique,
            multi_entry,
            records: BTreeMap::new(),
            keys_of_record: BTreeMap::new(),
            bytes: 0,
        }
    }

    fn has_key_for_other_record(&self, key: &OrderedKey, primary_key: &OrderedKey) -> bool {
        self.records
            .get(key)
            .is_some_and(|referenced| referenced.iter().any(|entry| entry != primary_key))
    }

    fn insert(&mut self, key: OrderedKey, primary_key: OrderedKey) {
        let mut key = key;
        match self.records.entry(key.clone()) {
            btree_map::Entry::Vacant(entry) => {
                entry.insert(References::One(primary_key.clone()));
            }
            btree_map::Entry::Occupied(mut entry) => {
                if !entry.get_mut().insert(primary_key.clone()) {
                    return;
                }
                // NB: An index of words has the same few thousand for millions of records, which share them then.
                if entry.key().key().is_same_as(key.key()) {
                    key = entry.key().clone();
                }
            }
        }
        self.bytes += index_record_bytes(&key, &primary_key);
        match self.keys_of_record.entry(primary_key) {
            btree_map::Entry::Vacant(entry) => {
                entry.insert(KeysOfRecord::One(key));
            }
            btree_map::Entry::Occupied(mut entry) => entry.get_mut().push(key),
        }
    }

    /// Takes all records of the index, sorted, by their key and by the key of the object store record.
    pub(super) fn set_records(
        &mut self,
        records: Vec<(OrderedKey, References)>,
        keys_of_record: Vec<(OrderedKey, KeysOfRecord)>,
    ) {
        self.bytes = keys_of_record
            .iter()
            .flat_map(|(primary_key, keys)| {
                keys.as_slice()
                    .iter()
                    .map(move |key| index_record_bytes(key, primary_key))
            })
            .sum();
        self.records = BTreeMap::from_iter(records);
        self.keys_of_record = BTreeMap::from_iter(keys_of_record);
    }

    /// Gives back the room that the keys of a record were given to grow.
    fn did_insert_all_keys_of(&mut self, primary_key: &OrderedKey) {
        if let Some(KeysOfRecord::Many(keys)) = self.keys_of_record.get_mut(primary_key) {
            keys.shrink_to_fit();
        }
    }

    fn remove_records_referencing(&mut self, primary_key: &OrderedKey) {
        let Some(keys) = self.keys_of_record.remove(primary_key) else {
            return;
        };
        for key in keys.as_slice() {
            if let Some(referenced) = self.records.get_mut(key) {
                let (was_there, none_is_left) = referenced.remove(primary_key);
                if was_there {
                    self.bytes -= index_record_bytes(key, primary_key);
                }
                if none_is_left {
                    self.records.remove(key);
                }
            }
        }
    }

    fn keys_of(&self, primary_key: &OrderedKey) -> Vec<OrderedKey> {
        self.keys_of_record
            .get(primary_key)
            .map_or_else(Vec::new, |keys| keys.as_slice().to_vec())
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn len(&self) -> usize {
        self.keys_of_record.values().map(|keys| keys.as_slice().len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub(super) fn into_records(self) -> (BTreeMap<OrderedKey, References>, BTreeMap<OrderedKey, KeysOfRecord>) {
        (self.records, self.keys_of_record)
    }

    /// An index like this one, without its records.
    fn shape(&self) -> Self {
        Self::new(
            self.id,
            self.name.clone(),
            self.key_path.clone(),
            self.unique,
            self.multi_entry,
        )
    }

    /// Skips to the object store key within an index key, so continuing a cursor doesn't rescan duplicates.
    pub fn records_in_range_from<'a>(
        &'a self,
        range: &KeyRange,
        reverse: bool,
        skip: Option<(OrderedKey, OrderedKey)>,
    ) -> Box<dyn Iterator<Item = (&'a OrderedKey, &'a OrderedKey)> + 'a> {
        use core::ops::Bound;
        if range.is_empty() {
            return Box::new(core::iter::empty());
        }
        let groups = self.records.range(range.bounds());
        let groups: Box<dyn Iterator<Item = (&'a OrderedKey, &'a References)> + 'a> = if reverse {
            Box::new(groups.rev())
        } else {
            Box::new(groups)
        };
        Box::new(groups.flat_map(move |(key, referenced)| {
            let records: Box<dyn Iterator<Item = &'a OrderedKey> + 'a> = match &skip {
                Some((group, from)) if group == key => {
                    if reverse {
                        Box::new(
                            referenced
                                .range((Bound::Unbounded, Bound::Included(from.clone())))
                                .rev(),
                        )
                    } else {
                        Box::new(referenced.range((Bound::Included(from.clone()), Bound::Unbounded)))
                    }
                }
                _ if reverse => Box::new(referenced.iter().rev()),
                _ => Box::new(referenced.iter()),
            };
            records.map(move |primary_key| (key, primary_key))
        }))
    }

    pub fn records_in_range<'a>(
        &'a self,
        range: &KeyRange,
    ) -> Box<dyn DoubleEndedIterator<Item = (&'a OrderedKey, &'a OrderedKey)> + 'a> {
        if range.is_empty() {
            return Box::new(core::iter::empty());
        }
        Box::new(
            self.records
                .range(range.bounds())
                .flat_map(|(key, referenced)| referenced.iter().map(move |primary_key| (key, primary_key))),
        )
    }
}

#[derive(Clone, Encode, Decode)]
pub struct NamedIndexKeys {
    pub index: Name,
    pub keys: IndexKeys,
}

/// What undoes one change of a transaction, https://w3c.github.io/IndexedDB/#abort-a-transaction
pub(crate) enum Undo {
    Record {
        store_id: u64,
        key: OrderedKey,
        previous: Option<Value>,
        // NB: By index id rather than name, which an entry for every record would otherwise copy.
        previous_index_records: Vec<(u64, Vec<OrderedKey>)>,
    },
    /// Restores the pre-operation number.
    KeyGenerator { store: Name, current_number: u64 },
}

// https://w3c.github.io/IndexedDB/#object-store-construct
#[derive(Clone)]
pub struct ObjectStore {
    // NB: A number that stays the object store's own while it exists, whatever its name, which its persisted records
    //     use.
    pub id: u64,
    pub name: Name,
    pub key_path: Option<KeyPath>,
    pub key_generator: Option<KeyGenerator>,
    // NB: Records only change through insert_record() and remove_record(), which keep the byte count.
    pub records: BTreeMap<OrderedKey, Value>,
    pub indexes: Vec<Index>,

    bytes: u64,

    // The indexes whose records an agent is computing from the records it was handed, and the keys of the records that
    // changed since, whose index records the agent's computation can't be trusted for.
    populating: Vec<(Name, BTreeSet<OrderedKey>)>,
}

impl ObjectStore {
    pub fn new(id: u64, name: Name, key_path: Option<KeyPath>, auto_increment: bool) -> Self {
        Self {
            id,
            name,
            key_path,
            key_generator: auto_increment.then(KeyGenerator::new),
            records: BTreeMap::new(),
            indexes: Vec::new(),
            populating: Vec::new(),
            bytes: 0,
        }
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
            + name_bytes(&self.name)
            + self.key_path.as_ref().map_or(0, key_path_bytes)
            + self
                .indexes
                .iter()
                .map(|index| index.bytes() + name_bytes(&index.name) + key_path_bytes(&index.key_path))
                .sum::<u64>()
    }

    pub(crate) fn bytes_of_record(&self, key: &OrderedKey) -> u64 {
        let Some((stored_key, value)) = self.records.get_key_value(key) else {
            return 0;
        };
        let index_bytes: u64 = self
            .indexes
            .iter()
            .flat_map(|index| index.keys_of(stored_key))
            .map(|index_key| index_record_bytes(&index_key, stored_key))
            .sum();
        record_bytes(stored_key, value) + index_bytes
    }

    fn insert_record(&mut self, key: OrderedKey, value: Value) {
        self.bytes += record_bytes(&key, &value);
        if let Some((old_key, old_value)) = self.records.remove_entry(&key) {
            self.bytes -= record_bytes(&old_key, &old_value);
        }
        self.records.insert(key, value);
    }

    fn remove_record(&mut self, key: &OrderedKey) -> Option<Value> {
        let (old_key, old_value) = self.records.remove_entry(key)?;
        self.bytes -= record_bytes(&old_key, &old_value);
        Some(old_value)
    }

    /// Takes all records of the store, sorted by their key.
    pub(super) fn set_records(&mut self, records: Vec<(OrderedKey, Value)>) {
        self.bytes = records.iter().map(|(key, value)| record_bytes(key, value)).sum();
        self.records = BTreeMap::from_iter(records);
    }

    /// Leaves the shape of the store, and returns its records, with those of its indexes.
    pub(crate) fn take_records_for_parking(&mut self) -> ObjectStore {
        let mut shape = ObjectStore::new(
            self.id,
            self.name.clone(),
            self.key_path.clone(),
            self.key_generator.is_some(),
        );
        shape.key_generator.clone_from(&self.key_generator);
        shape.populating = core::mem::take(&mut self.populating);
        shape.indexes = self.indexes.iter().map(Index::shape).collect();
        core::mem::replace(self, shape)
    }

    /// Fills a parked object store with the records of one that was read from the same rows.
    pub(crate) fn take_records_of(&mut self, read: ObjectStore) {
        self.records = read.records;
        self.bytes = read.bytes;
        for read_index in read.indexes {
            if let Some(index) = self.indexes.iter_mut().find(|index| index.id == read_index.id) {
                index.records = read_index.records;
                index.keys_of_record = read_index.keys_of_record;
                index.bytes = read_index.bytes;
            }
        }
    }

    pub(crate) fn has_populating_indexes(&self) -> bool {
        !self.populating.is_empty()
    }

    pub(crate) fn begin_population(&mut self, index: &Name) {
        self.populating.retain(|(name, _)| name != index);
        self.populating.push((index.clone(), BTreeSet::new()));
    }

    pub(crate) fn rename_population(&mut self, index: &Name, new_name: &Name) {
        for (name, _) in &mut self.populating {
            if name == index {
                *name = new_name.clone();
            }
        }
    }

    fn record_changed(&mut self, key: &OrderedKey) {
        for (_, changed) in &mut self.populating {
            changed.insert(key.clone());
        }
    }

    pub fn index(&self, name: &Name) -> Option<&Index> {
        self.indexes.iter().find(|index| index.name == *name)
    }

    pub fn index_mut(&mut self, name: &Name) -> Option<&mut Index> {
        self.indexes.iter_mut().find(|index| index.name == *name)
    }

    pub fn records_in_range<'a>(
        &'a self,
        range: &KeyRange,
    ) -> Box<dyn DoubleEndedIterator<Item = (&'a OrderedKey, &'a Value)> + 'a> {
        if range.is_empty() {
            return Box::new(core::iter::empty());
        }
        Box::new(self.records.range(range.bounds()))
    }

    /// Forgets the value of a record whose row has it by now, if it's worth it.
    pub(crate) fn leave_value_in_row(&mut self, key: &OrderedKey) {
        if let Some(value) = self.records.get_mut(key)
            && value.length() > LARGEST_VALUE_IN_MEMORY
        {
            *value = Value::Row(value.length());
        }
    }

    fn index_records_of(&self, primary_key: &OrderedKey) -> Vec<(u64, Vec<OrderedKey>)> {
        self.indexes
            .iter()
            .map(|index| (index.id, index.keys_of(primary_key)))
            .collect()
    }

    // https://w3c.github.io/IndexedDB/#generate-a-key
    fn generate_a_key(&mut self) -> Result<u64, Error> {
        // 1. Let generator be store's key generator.
        let generator = self.key_generator.as_mut().expect("the store uses a key generator");

        // 2. Let key be generator's current number.
        let key = generator.current_number();

        // 3. If key is greater than 2^53 (9007199254740992), then return failure.
        // NB: As a double, 2^53 + 1 would round to 2^53.
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "2^53 is an integer"
        )]
        if key > MAX_KEY_GENERATOR_VALUE as u64 {
            return Err(Error::new(ErrorKind::Constraint, "Key is greater than 2^53"));
        }

        // 4. Increase generator's current number by 1.
        generator.increment(1);

        // 5. Return key.
        Ok(key)
    }

    // https://w3c.github.io/IndexedDB/#possibly-update-the-key-generator
    fn possibly_update_the_key_generator(&mut self, key: &Key) {
        // 1. If the type of key is not number, abort these steps.
        if key.r#type() != KeyType::Number {
            return;
        }

        // 2. Let value be the value of key.
        // 3. Set value to the minimum of value and 2^53 (9007199254740992).
        // 4. Set value to the largest integer not greater than value.
        let value = key.value_as_double().min(MAX_KEY_GENERATOR_VALUE).floor();

        // 5. Let generator be store's key generator.
        let generator = self.key_generator.as_mut().expect("the store uses a key generator");

        // 6. If value is greater than or equal to generator's current number, then set generator's current number to
        //    value + 1.
        if value >= generator.current_number() as f64 {
            generator.set(value as u64 + 1);
        }
    }

    // https://w3c.github.io/IndexedDB/#store-a-record-into-an-object-store
    pub(crate) fn store_a_record(
        &mut self,
        value: Value,
        key: Option<Key>,
        index_keys: &[NamedIndexKeys],
        no_overwrite: bool,
        undo: &mut Vec<Undo>,
    ) -> Result<Key, Error> {
        let generator_before = self.key_generator.as_ref().map(KeyGenerator::current_number);
        // Only generated in-line keys use placeholders; otherwise matching binary keys are application data.
        let generated_at = match (&self.key_path, key.is_none() && self.key_generator.is_some()) {
            (Some(KeyPath::String(path)), true) => Some(path.clone()),
            _ => None,
        };

        // 1. If store uses a key generator, then:
        let key = if self.key_generator.is_some() {
            match key {
                // 1.1. If key is undefined, then:
                None => {
                    // 1.1.1. Let key be the result of generating a key for store.
                    // 1.1.2. If key is failure, then this operation failed with a "ConstraintError" DOMException. Abort
                    //        this algorithm without taking any further steps.
                    // NB: The agent injects the key when it reads the value back, since only it can run script.
                    Key::create_number(self.generate_a_key()? as f64)
                }
                // 1.2. Otherwise, run possibly update the key generator for store with key.
                Some(key) => {
                    self.possibly_update_the_key_generator(&key);
                    Rc::new(key)
                }
            }
        } else {
            Rc::new(key.ok_or_else(|| Error::new(ErrorKind::Data, "The object store needs a key"))?)
        };
        let ordered_key = OrderedKey(key.clone());
        let key_for_index = key.clone();

        let index_keys_for = |index: &Index| -> Vec<OrderedKey> {
            let Some(entry) = index_keys.iter().find(|entry| entry.index == index.name) else {
                return Vec::new();
            };
            match &entry.keys {
                IndexKeys::Keys(keys) => keys
                    .iter()
                    .map(|key| {
                        OrderedKey(match &generated_at {
                            Some(store_key_path) => {
                                with_generated_key(key, &index.key_path, store_key_path, &key_for_index)
                            }
                            None => Rc::new(key.clone()),
                        })
                    })
                    .collect(),
            }
        };

        // https://w3c.github.io/IndexedDB/#asynchronously-execute-a-request
        // 5.4. If result is an error, then revert all changes made by operation.
        // NB: Constraint checks precede record mutations, so only the key generator needs restoring.
        // https://w3c.github.io/IndexedDB/#store-a-record-into-an-object-store
        let restore_generator = |store: &mut ObjectStore| {
            if let (Some(generator), Some(number)) = (store.key_generator.as_mut(), generator_before) {
                generator.set(number);
            }
        };

        // 2. If the no-overwrite flag was given to these steps and is true, and a record already exists in store with
        //    its key equal to key, then this operation failed with a "ConstraintError" DOMException. Abort this
        //    algorithm without taking any further steps.
        if no_overwrite && self.records.contains_key(&ordered_key) {
            restore_generator(self);
            return Err(Error::new(
                ErrorKind::Constraint,
                "Record already exists for this key in the object store",
            ));
        }

        // 5. For each index which references store:
        // NB: The agent extracts and validates index keys in steps 5.1 and 5.2.
        // 5.3. If index’s multiEntry flag is false, or if index key is not an array key, and if index already contains
        //      a record with key equal to index key, and index’s unique flag is true, then this operation failed with a
        //      "ConstraintError" DOMException. Abort this algorithm without taking any further steps.
        // 5.4. If index’s multiEntry flag is true and index key is an array key, and if index already contains a record
        //      with key equal to any of the subkeys of index key, and index’s unique flag is true, then this operation
        //      failed with a "ConstraintError" DOMException. Abort this algorithm without taking any further steps.
        // NB: Check before mutating anything so constraint failures leave the store unchanged.
        for index in &self.indexes {
            if !index.unique {
                continue;
            }
            for index_key in index_keys_for(index) {
                if index.has_key_for_other_record(&index_key, &ordered_key) {
                    restore_generator(self);
                    return Err(Error::new(
                        ErrorKind::Constraint,
                        "Record already exists for this key in a unique index",
                    ));
                }
            }
        }

        if let Some(number) = generator_before
            && Some(number) != self.key_generator.as_ref().map(KeyGenerator::current_number)
        {
            undo.push(Undo::KeyGenerator {
                store: self.name.clone(),
                current_number: number,
            });
        }

        // NB: An existing record keeps the key it was stored under, which an equal key can differ from in its bytes (0
        //     and -0); the undo entry holds that one, so the row it names is the one in the profile.
        let stored_key = self
            .records
            .get_key_value(&ordered_key)
            .map_or_else(|| ordered_key.clone(), |(key, _)| key.clone());
        undo.push(Undo::Record {
            store_id: self.id,
            key: stored_key,
            previous: self.records.get(&ordered_key).cloned(),
            previous_index_records: self.index_records_of(&ordered_key),
        });
        self.record_changed(&ordered_key);

        // 3. If a record already exists in store with its key equal to key, then remove the record from store using
        //    delete records from an object store.
        for index in &mut self.indexes {
            index.remove_records_referencing(&ordered_key);
        }

        // 4. Store a record in store containing key as its key and ! StructuredSerializeForStorage(value) as its value.
        //    The record is stored in the object store’s list of records such that the list is sorted according to the
        //    key of the records in ascending order.
        // NB: The agent serializes value before sending it to the backend.
        self.insert_record(ordered_key.clone(), value);

        // 5. For each index which references store:
        // 5.5. If index’s multiEntry flag is false, or if index key is not an array key then store a record in
        //      index containing index key as its key and key as its value. The record is stored in index’s list of
        //      records such that the list is sorted primarily on the records keys, and secondarily on the records
        //      values, in ascending order.
        // 5.6. If index’s multiEntry flag is true and index key is an array key, then for each subkey of the subkeys
        //      of index key store a record in index containing subkey as its key and key as its value. The records
        //      are stored in index’s list of records such that the list is sorted primarily on the records keys, and
        //      secondarily on the records values, in ascending order.
        // NB: The agent already split a multiEntry index's array key into its distinct subkeys.
        let keys_per_index: Vec<Vec<OrderedKey>> = self.indexes.iter().map(index_keys_for).collect();
        for (index, keys) in self.indexes.iter_mut().zip(keys_per_index) {
            for index_key in keys {
                index.insert(index_key, ordered_key.clone());
            }
        }

        // 6. Return key.
        Ok(key.as_ref().clone())
    }

    /// Puts back a record that the store held when it was persisted, with its index keys by index id. Index keys of
    /// an index that no longer exists are dropped.
    pub(crate) fn load_record(&mut self, key: Key, value: Value, index_keys: Vec<(u64, Vec<Key>)>) {
        let ordered_key = OrderedKey(Rc::new(key));
        for (index_id, keys) in index_keys {
            if let Some(index) = self.indexes.iter_mut().find(|index| index.id == index_id) {
                for index_key in keys {
                    index.insert(OrderedKey(Rc::new(index_key)), ordered_key.clone());
                }
                index.did_insert_all_keys_of(&ordered_key);
            }
        }
        self.insert_record(ordered_key, value);
    }

    pub(crate) fn index_keys_by_id(&self, primary_key: &OrderedKey) -> Vec<(u64, Vec<Key>)> {
        self.indexes
            .iter()
            .map(|index| {
                let keys = index
                    .keys_of(primary_key)
                    .iter()
                    .map(|key| key.key().as_ref().clone())
                    .collect();
                (index.id, keys)
            })
            .filter(|(_, keys): &(u64, Vec<Key>)| !keys.is_empty())
            .collect()
    }

    // https://w3c.github.io/IndexedDB/#delete-records-from-an-object-store
    pub(crate) fn delete_records(&mut self, range: &KeyRange, undo: &mut Vec<Undo>) {
        // 1. Remove all records, if any, from store's list of records with key in range.
        let keys: Vec<OrderedKey> = self.records_in_range(range).map(|(key, _)| key.clone()).collect();
        for key in keys {
            self.record_changed(&key);
            undo.push(Undo::Record {
                store_id: self.id,
                key: key.clone(),
                previous: self.remove_record(&key),
                previous_index_records: self.index_records_of(&key),
            });

            // 2. For each index which references store, remove every record from index's list of records whose value
            //    is in range, if any such records exist.
            for index in &mut self.indexes {
                index.remove_records_referencing(&key);
            }
        }
    }

    // https://w3c.github.io/IndexedDB/#clear-an-object-store
    pub(crate) fn clear(&mut self, undo: &mut Vec<Undo>) {
        // 1. Remove all records from store.
        // 2. In all indexes which reference store, remove all records.
        self.delete_records(&KeyRange::unbounded(), undo);
    }

    pub(crate) fn restore_record(
        &mut self,
        key: OrderedKey,
        previous: Option<Value>,
        previous_index_records: Vec<(u64, Vec<OrderedKey>)>,
    ) {
        for index in &mut self.indexes {
            index.remove_records_referencing(&key);
        }
        match previous {
            Some(value) => {
                self.insert_record(key.clone(), value);
                for (id, keys) in previous_index_records {
                    if let Some(index) = self.indexes.iter_mut().find(|index| index.id == id) {
                        for index_key in keys {
                            index.insert(index_key, key.clone());
                        }
                    }
                }
            }
            None => {
                self.remove_record(&key);
            }
        }
    }

    /// Ends the population of a new index: the index records an agent computed for the records it was handed. A record
    /// that changed or went away since got its index records when it changed, if it still exists.
    pub(crate) fn finish_population(&mut self, index_name: &Name, entries: &[(Key, Vec<Key>)]) -> Result<(), Error> {
        let changed = self
            .populating
            .iter()
            .position(|(name, _)| name == index_name)
            .map(|position| self.populating.remove(position).1)
            .unwrap_or_default();
        for (primary_key, keys) in entries {
            let ordered = OrderedKey(Rc::new(primary_key.clone()));
            if changed.contains(&ordered) || !self.records.contains_key(&ordered) {
                continue;
            }
            self.add_index_keys(index_name, primary_key, keys)?;
        }
        Ok(())
    }

    pub(crate) fn add_index_keys(&mut self, index_name: &Name, primary_key: &Key, keys: &[Key]) -> Result<(), Error> {
        let primary_key = OrderedKey(Rc::new(primary_key.clone()));
        let index = self
            .index_mut(index_name)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "No index with this name"))?;
        for key in keys {
            let key = OrderedKey(Rc::new(key.clone()));
            if index.unique && index.has_key_for_other_record(&key, &primary_key) {
                return Err(Error::new(
                    ErrorKind::Constraint,
                    "Record already exists for this key in a unique index",
                ));
            }
            index.insert(key, primary_key.clone());
        }
        Ok(())
    }
}

/// The bytes that a key takes, by the measure that storage quotas use: A string counts two bytes a code unit, and an
/// array counts the keys it holds, and 8 bytes for each of them, so even an array of empty arrays takes room.
pub(crate) fn key_bytes(key: &Key) -> u64 {
    match key.value() {
        KeyValue::Double(_) => 8,
        KeyValue::String(string) => 2 * string.length_in_code_units() as u64,
        KeyValue::Bytes(bytes) => bytes.len() as u64,
        KeyValue::Keys(keys) => keys.iter().map(|key| 8 + key_bytes(key)).sum(),
    }
}

/// What a record, an index record or an undo entry takes beyond its keys and value, so that many small ones count for
/// the memory they take.
pub(crate) const ENTRY_OVERHEAD: u64 = 32;

pub(crate) fn name_bytes(name: &Name) -> u64 {
    2 * name.0.len() as u64
}

pub(crate) fn key_path_bytes(key_path: &KeyPath) -> u64 {
    match key_path {
        KeyPath::String(path) => name_bytes(path),
        KeyPath::Sequence(paths) => paths.iter().map(name_bytes).sum(),
    }
}

fn record_bytes(key: &OrderedKey, value: &Value) -> u64 {
    key_bytes(key.key()) + value.length() + ENTRY_OVERHEAD
}

fn index_record_bytes(key: &OrderedKey, primary_key: &OrderedKey) -> u64 {
    key_bytes(key.key()) + key_bytes(primary_key.key()) + ENTRY_OVERHEAD
}
