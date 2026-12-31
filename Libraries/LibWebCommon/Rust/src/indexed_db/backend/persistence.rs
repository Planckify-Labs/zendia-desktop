/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Persist index keys with records: Recomputing them requires the agent to run script.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::bulk_load::BulkLoad;
use super::row_format::{
    FORMAT, PersistedDatabase, PersistedIndex, PersistedIndexKeys, PersistedObjectStore, decode, encode,
};
use super::store::{Index, ObjectStore, Undo, Value};
use super::{Backend, Database, Error, ErrorKind, Request, Transaction};
use crate::indexed_db::Name;
use crate::indexed_db::key_range::OrderedKey;

pub enum Write {
    Metadata(Vec<u8>),
    Record {
        store: u64,
        key: Vec<u8>,
        value: Rc<Vec<u8>>,
        index_keys: Vec<u8>,
    },
    /// Replaces the index keys of a record whose row has its value already.
    IndexKeys {
        store: u64,
        key: Vec<u8>,
        index_keys: Vec<u8>,
    },
    DeleteRecord {
        store: u64,
        key: Vec<u8>,
    },
    DeleteStore(u64),
    DeleteDatabase,
}

/// What receives a database's row as it loads: its name, and its shape.
pub type DatabaseRowSink<'a> = dyn FnMut(&[u8], &[u8]) + 'a;

/// What receives a record's row as it loads: its database's name, its object store's id, its key, its value, and its
/// index keys.
pub type RecordRowSink<'a> = dyn FnMut(&[u8], u64, &[u8], RowValue<'_>, &[u8]) + 'a;

/// The value of a row, of which only the length is read if it's over LARGEST_VALUE_IN_MEMORY.
pub enum RowValue<'a> {
    Read(&'a [u8]),
    Left(u64),
}

pub trait Persistence {
    /// Hands over the rows of every database of a storage key: each database's name and shape, and then each record
    /// with the name of its database. Returns whether every row could be read; what it handed over is void if not.
    fn load(
        &mut self,
        storage_key: &str,
        on_database: &mut DatabaseRowSink<'_>,
        on_record: &mut RecordRowSink<'_>,
    ) -> bool;

    /// Reads the value of a record that a load left in its row, or that a write put there.
    fn read_value(&self, storage_key: &str, database: &[u8], store: u64, key: &[u8]) -> Option<Vec<u8>>;

    /// Applies the changes to one database's rows, all or none, and returns whether it did.
    fn write(&mut self, storage_key: &str, database: &[u8], writes: Vec<Write>, durable: bool) -> bool;
}

/// Where the values of a database are that aren't in memory.
pub(super) struct ValueRows<'a> {
    pub persistence: Option<&'a dyn Persistence>,
    pub storage_key: &'a str,
    pub database: &'a Name,
}

impl ValueRows<'_> {
    pub fn value_of(&self, store: &ObjectStore, key: &OrderedKey) -> Result<Option<Vec<u8>>, Error> {
        // NB: The row is under the key that the store holds: An equal key can differ in its bytes (0 and -0).
        let Some((stored_key, value)) = store.records.get_key_value(key) else {
            return Ok(None);
        };
        if let Value::Memory(value) = value {
            return Ok(Some(value.as_ref().clone()));
        }
        let read = || {
            self.persistence?.read_value(
                self.storage_key,
                &encode(self.database)?,
                store.id,
                &encode(stored_key.key().as_ref())?,
            )
        };
        // NB: The specification has a "NotReadableError" for this, which the agent reports for values it can't
        //     deserialize; what it's told of here is a disk that fails.
        read()
            .map(Some)
            .ok_or_else(|| Error::new(ErrorKind::Unknown, "The value couldn't be read from the disk"))
    }
}

fn metadata_of(database: &Database, committed: &HashMap<Name, u64>) -> Option<Vec<u8>> {
    encode(&PersistedDatabase {
        format: FORMAT,
        version: database.version,
        next_id: database.next_id,
        object_stores: database
            .object_stores
            .iter()
            .map(|store| PersistedObjectStore {
                id: store.id,
                name: store.name.clone(),
                key_path: store.key_path.clone(),
                key_generator: store.key_generator.as_ref().map(|generator| {
                    committed
                        .get(&store.name)
                        .copied()
                        .unwrap_or(generator.current_number())
                }),
                indexes: store
                    .indexes
                    .iter()
                    .map(|index| PersistedIndex {
                        id: index.id,
                        name: index.name.clone(),
                        key_path: index.key_path.clone(),
                        unique: index.unique,
                        multi_entry: index.multi_entry,
                    })
                    .collect(),
            })
            .collect(),
    })
}

fn database_from_metadata(name: Name, bytes: &[u8]) -> Option<Database> {
    let persisted = decode::<PersistedDatabase>(bytes)?;
    if persisted.format != FORMAT {
        return None;
    }
    let mut database = Database::new(name);
    database.version = persisted.version;
    database.next_id = persisted.next_id;
    for persisted_store in persisted.object_stores {
        let mut store = ObjectStore::new(
            persisted_store.id,
            persisted_store.name,
            persisted_store.key_path,
            persisted_store.key_generator.is_some(),
        );
        if let (Some(generator), Some(current_number)) = (store.key_generator.as_mut(), persisted_store.key_generator) {
            generator.set(current_number);
        }
        for index in persisted_store.indexes {
            store.indexes.push(Index::new(
                index.id,
                index.name,
                index.key_path,
                index.unique,
                index.multi_entry,
            ));
        }
        database.object_stores.push(store);
    }
    Some(database)
}

fn record_write(store: &ObjectStore, key: &OrderedKey) -> Option<Write> {
    Some(match store.records.get_key_value(key) {
        // NB: The key that the store holds is the one to persist: An equal key can differ in its bytes (0 and -0).
        Some((stored_key, value)) => {
            let index_keys = encode(
                &store
                    .index_keys_by_id(stored_key)
                    .into_iter()
                    .map(|(index, keys)| PersistedIndexKeys { index, keys })
                    .collect::<Vec<_>>(),
            )?;
            let (store, key) = (store.id, encode(stored_key.key().as_ref())?);
            match value {
                Value::Memory(value) => Write::Record {
                    store,
                    key,
                    value: Rc::clone(value),
                    index_keys,
                },
                Value::Row(_) => Write::IndexKeys { store, key, index_keys },
            }
        }
        None => Write::DeleteRecord {
            store: store.id,
            key: encode(key.key().as_ref())?,
        },
    })
}

fn touched_record_writes(
    database: &Database,
    undo: &[Undo],
    skip_stores: &HashSet<u64>,
    writes: &mut Vec<Write>,
) -> Option<BTreeSet<(u64, OrderedKey)>> {
    let mut seen: BTreeSet<(u64, OrderedKey)> = BTreeSet::new();
    for entry in undo {
        let Undo::Record { store_id, key, .. } = entry else {
            continue;
        };
        if skip_stores.contains(store_id) || !seen.insert((*store_id, key.clone())) {
            continue;
        }
        if let Some(store) = database.object_stores.iter().find(|store| store.id == *store_id) {
            // NB: The first undo entry of a key holds the key as it was before, if the record existed. An equal key
            //     can differ in its bytes (0 and -0), so a record that's now under the other one leaves its old row.
            let old_key = encode(key.key().as_ref())?;
            if let Some((stored_key, _)) = store.records.get_key_value(key)
                && encode(stored_key.key().as_ref())? != old_key
            {
                writes.push(Write::DeleteRecord {
                    store: store.id,
                    key: old_key,
                });
            }
            writes.push(record_write(store, key)?);
        }
    }
    Some(seen)
}

/// The databases of a storage key as its rows describe them, read apart from the backend that adopts them: Reading
/// takes seconds for a site that keeps hundreds of thousands of records, so it can happen on another thread.
pub struct LoadedStorageKey {
    databases: Vec<Database>,
    unreadable: Vec<Name>,
    read_time: Duration,
}

// SAFETY: Everything reachable from the databases was made by read_storage_key() and is reachable from nowhere else, so
//         no count of an `Rc` is touched by two threads.
unsafe impl Send for LoadedStorageKey {}

/// Returns none if a row couldn't be read.
pub fn read_storage_key(persistence: &mut dyn Persistence, storage_key: &str) -> Option<LoadedStorageKey> {
    struct Reading {
        databases: Vec<Database>,
        by_name: HashMap<Vec<u8>, usize>,
        // The records of each object store of each database.
        records: Vec<Vec<BulkLoad>>,
        unreadable: Vec<Name>,
        broken: HashSet<usize>,
    }
    let started = Instant::now();
    let reading = RefCell::new(Reading {
        databases: Vec::new(),
        by_name: HashMap::new(),
        records: Vec::new(),
        unreadable: Vec::new(),
        broken: HashSet::new(),
    });
    let loaded = persistence.load(
        storage_key,
        &mut |name, metadata| {
            let Some(name_value) = decode::<Name>(name) else {
                return;
            };
            let mut reading = reading.borrow_mut();
            match database_from_metadata(name_value.clone(), metadata) {
                Some(database) => {
                    let position = reading.databases.len();
                    reading.by_name.insert(name.to_vec(), position);
                    reading
                        .records
                        .push(database.object_stores.iter().map(BulkLoad::new).collect());
                    reading.databases.push(database);
                }
                // NB: A database that another version of Ladybird wrote, in a format this one can't read, stays
                //     where it is: Opening it fails, so nothing here replaces it, though deleting it removes its rows.
                None => reading.unreadable.push(name_value),
            }
        },
        &mut |database, store, key, value, index_keys| {
            let reading = &mut *reading.borrow_mut();
            let Some(&position) = reading.by_name.get(database) else {
                return;
            };
            let Some(records) = reading.databases[position]
                .object_stores
                .iter()
                .position(|entry| entry.id == store)
                .map(|store| &mut reading.records[position][store])
            else {
                return;
            };
            let value = match value {
                RowValue::Read(value) => Value::Memory(Rc::new(value.to_vec())),
                RowValue::Left(length) => Value::Row(length),
            };
            if records.add(key, value, index_keys).is_none() {
                // NB: A database missing a record it has in the profile would replace the record's row on its
                //     next write, so it's left alone like one whose shape can't be read.
                reading.broken.insert(position);
            }
        },
    );
    if !loaded {
        return None;
    }
    let Reading {
        databases,
        records,
        mut unreadable,
        broken,
        ..
    } = reading.into_inner();
    let mut readable = Vec::with_capacity(databases.len());
    for (position, (mut database, records)) in databases.into_iter().zip(records).enumerate() {
        if broken.contains(&position) {
            unreadable.push(database.name);
        } else {
            for (store, records) in database.object_stores.iter_mut().zip(records) {
                records.finish(store);
            }
            readable.push(database);
        }
    }
    Some(LoadedStorageKey {
        databases: readable,
        unreadable,
        read_time: started.elapsed(),
    })
}

impl Backend {
    /// Whether the rows of a storage key have to be read before a request can be handled.
    pub(super) fn needs_rows_for(&self, storage_key: &str, request: &Request) -> bool {
        if self.persistence.is_none() {
            return false;
        }
        if self.parked.contains_key(storage_key) {
            // NB: Only what may start a transaction, or rewrites the databases, needs the records of a parked storage
            //     key. An open may have to upgrade.
            return matches!(
                request,
                Request::CreateTransaction { .. } | Request::Open { .. } | Request::DeleteDatabase { .. }
            );
        }
        !self.loaded.contains(storage_key) && !self.unavailable.contains(storage_key)
    }

    /// Changes whenever the rows of a storage key do.
    pub fn epoch(&self, storage_key: &str) -> u64 {
        self.epochs.get(storage_key).copied().unwrap_or(0)
    }

    /// Takes over what was read of a storage key at an epoch, or that it couldn't be read. Returns false if the rows
    /// changed since, so that they have to be read again.
    pub fn adopt_storage_key(&mut self, storage_key: &str, epoch: u64, loaded: Option<LoadedStorageKey>) -> bool {
        let is_parked = self.parked.contains_key(storage_key);
        // NB: Something that couldn't wait, such as the developer tools, may have read the rows in the meantime.
        if !is_parked && self.loaded.contains(storage_key) {
            return true;
        }
        if self.epoch(storage_key) != epoch {
            return false;
        }
        let Some(loaded) = loaded else {
            // NB: Nothing of the storage key's databases may change while the profile has rows this didn't read. The
            //     next client for the storage key tries again.
            self.unavailable.insert(storage_key.to_owned());
            return true;
        };
        self.unavailable.remove(storage_key);
        self.read_times.insert(storage_key.to_owned(), loaded.read_time);
        self.used.insert(storage_key.to_owned(), Instant::now());
        if !is_parked {
            self.loaded.insert(storage_key.to_owned());
            self.databases
                .entry(storage_key.to_owned())
                .or_default()
                .extend(loaded.databases);
            self.unreadable
                .extend(loaded.unreadable.into_iter().map(|name| (storage_key.to_owned(), name)));
            return true;
        }
        self.parked.remove(storage_key);
        let Some(databases) = self.databases.get_mut(storage_key) else {
            return true;
        };
        for read in loaded.databases {
            let Some(database) = databases.iter_mut().find(|database| database.name == read.name) else {
                continue;
            };
            for read_store in read.object_stores {
                if let Some(store) = database
                    .object_stores
                    .iter_mut()
                    .find(|store| store.id == read_store.id)
                {
                    store.take_records_of(read_store);
                }
            }
        }
        true
    }

    fn read_and_adopt(&mut self, storage_key: &str) {
        let Some(persistence) = self.persistence.as_mut() else {
            return;
        };
        let loaded = read_storage_key(persistence.as_mut(), storage_key);
        let epoch = self.epoch(storage_key);
        self.adopt_storage_key(storage_key, epoch, loaded);
    }

    /// Reads the rows of a storage key right away, for a caller that couldn't have them read ahead.
    pub(super) fn load_storage_key(&mut self, storage_key: &str) {
        if self.loaded.contains(storage_key) {
            return;
        }
        if self.persistence.is_none() {
            self.loaded.insert(storage_key.to_owned());
            return;
        }
        self.read_and_adopt(storage_key);
    }

    /// Reads only persisted database names (skipping record payloads and without inserting hollow database shells into
    /// `self.databases` or `self.loaded`) for `clear_storage_key` on a storage key that was not loaded yet.
    pub(super) fn persisted_database_names(&mut self, storage_key: &str) -> Option<Vec<Name>> {
        let Some(persistence) = self.persistence.as_mut() else {
            return Some(Vec::new());
        };
        let mut names: Vec<Name> = Vec::new();
        let loaded = persistence.load(
            storage_key,
            &mut |name, _| {
                if let Some(name_value) = decode::<Name>(name) {
                    names.push(name_value);
                }
            },
            &mut |_, _, _, _, _| {},
        );
        loaded.then_some(names)
    }

    /// Reloads the persisted records and index entries of a parked `storage_key` back into its live `ObjectStore`s.
    ///
    /// Returns `false` if reloading from disk failed; in that case `storage_key` remains marked parked so subsequent
    /// operations do not treat empty object stores as live data.
    pub(super) fn unpark_storage_key(&mut self, storage_key: &str) -> bool {
        if self.parked.contains_key(storage_key) {
            self.read_and_adopt(storage_key);
        }
        !self.parked.contains_key(storage_key)
    }

    pub(super) fn rows_change(&mut self, storage_key: &str) {
        if self.persistence.is_some() {
            *self.epochs.entry(storage_key.to_owned()).or_default() += 1;
        }
    }

    /// Hands the writes to the persistence, and returns whether they were made: always, without a persistence.
    fn persist(&mut self, storage_key: &str, database: &Name, writes: Vec<Write>, durable: bool) -> bool {
        if writes.is_empty() {
            return true;
        }
        let Some(database) = encode(database) else {
            return false;
        };
        self.rows_change(storage_key);
        match self.persistence.as_mut() {
            Some(persistence) => persistence.write(storage_key, &database, writes, durable),
            None => true,
        }
    }

    pub(super) fn persist_commit(&mut self, transaction: &Transaction) -> bool {
        if self.persistence.is_none() || transaction.mode == super::Mode::ReadOnly {
            return true;
        }
        let Some(database) = self.database(&transaction.storage_key, &transaction.database) else {
            return true;
        };
        // NB: Another transaction that's under way may have moved a key generator of an object store outside this
        //     one's scope; what's written is the number it had before, which its first undo entry for it holds.
        let mut committed: HashMap<Name, u64> = HashMap::new();
        for id in &database.transactions {
            let Some(other) = self.transactions.get(id) else {
                continue;
            };
            for undo in &other.undo {
                if let Undo::KeyGenerator { store, current_number } = undo {
                    committed.entry(store.clone()).or_insert(*current_number);
                }
            }
        }
        let Some(writes) = Self::commit_writes(database, transaction, &committed) else {
            return false;
        };
        let (storage_key, name) = (transaction.storage_key.clone(), transaction.database.clone());
        if !self.persist(&storage_key, &name, writes, transaction.strict) {
            return false;
        }
        if let Some(database) = self.database_mut(&storage_key, &name) {
            for entry in &transaction.undo {
                if let Undo::Record { store_id, key, .. } = entry
                    && let Some(store) = database.object_stores.iter_mut().find(|store| store.id == *store_id)
                {
                    store.leave_value_in_row(key);
                }
            }
        }
        true
    }

    fn commit_writes(
        database: &Database,
        transaction: &Transaction,
        committed: &HashMap<Name, u64>,
    ) -> Option<Vec<Write>> {
        let mut writes = Vec::new();
        let moved_a_key_generator = transaction
            .undo
            .iter()
            .any(|undo| matches!(undo, Undo::KeyGenerator { .. }));
        if transaction.snapshot.is_some() || moved_a_key_generator {
            writes.push(Write::Metadata(metadata_of(database, committed)?));
        }
        let mut rewritten: HashSet<u64> = HashSet::new();
        let mut reindexed: Vec<&ObjectStore> = Vec::new();
        if let Some(snapshot) = &transaction.snapshot {
            // NB: An upgrade can create, delete and rename object stores and indexes. An object store that's new, or
            //     whose set of indexes changed, gets all of its rows again, since its records' index keys changed. The
            //     rows of the latter stay for that, since the records may have left their values there.
            for store in &database.object_stores {
                let before = snapshot.object_stores.iter().find(|before| before.id == store.id);
                let same_indexes = before.is_some_and(|before| {
                    let ids = |store: &ObjectStore| store.indexes.iter().map(|index| index.id).collect::<HashSet<_>>();
                    ids(before) == ids(store)
                });
                if same_indexes {
                    continue;
                }
                if before.is_some() {
                    reindexed.push(store);
                    continue;
                }
                rewritten.insert(store.id);
                writes.push(Write::DeleteStore(store.id));
                for key in store.records.keys() {
                    writes.push(record_write(store, key)?);
                }
            }
            for before in &snapshot.object_stores {
                if !database.object_stores.iter().any(|store| store.id == before.id) {
                    rewritten.insert(before.id);
                    writes.push(Write::DeleteStore(before.id));
                }
            }
        }
        let touched = touched_record_writes(database, &transaction.undo, &rewritten, &mut writes)?;
        for store in reindexed {
            for key in store.records.keys() {
                if !touched.contains(&(store.id, key.clone())) {
                    writes.push(record_write(store, key)?);
                }
            }
        }
        Some(writes)
    }

    pub(super) fn persist_records(&mut self, storage_key: &str, name: &Name, undo: &[Undo]) -> bool {
        if self.persistence.is_none() {
            return true;
        }
        let Some(database) = self.database(storage_key, name) else {
            return true;
        };
        let mut writes = Vec::new();
        if touched_record_writes(database, undo, &HashSet::new(), &mut writes).is_none() {
            return false;
        }
        self.persist(storage_key, name, writes, false)
    }

    pub(super) fn persist_deletion(&mut self, storage_key: &str, name: &Name) -> bool {
        self.persist(storage_key, name, vec![Write::DeleteDatabase], false)
    }
}
