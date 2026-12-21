/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Minimal read-only SQLite 3 wrapper backed by dynamically loaded `libsqlite3` (`libloading`).
//!
//! Copies the target database (plus any `-wal`/`-shm` sidecar files) into a private temporary directory before
//! opening read-only so importing from a currently running browser never fails with `SQLITE_BUSY` and never
//! modifies the source browser's files.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;

const SQLITE_INTEGER: c_int = 1;
const SQLITE_FLOAT: c_int = 2;
const SQLITE_TEXT: c_int = 3;
const SQLITE_BLOB: c_int = 4;
const SQLITE_NULL: c_int = 5;

type Sqlite3 = c_void;
type Sqlite3Stmt = c_void;

type FnOpenV2 = unsafe extern "C" fn(*const c_char, *mut *mut Sqlite3, c_int, *const c_char) -> c_int;
type FnCloseV2 = unsafe extern "C" fn(*mut Sqlite3) -> c_int;
type FnPrepareV2 =
    unsafe extern "C" fn(*mut Sqlite3, *const c_char, c_int, *mut *mut Sqlite3Stmt, *mut *const c_char) -> c_int;
type FnStep = unsafe extern "C" fn(*mut Sqlite3Stmt) -> c_int;
type FnFinalize = unsafe extern "C" fn(*mut Sqlite3Stmt) -> c_int;
type FnColumnCount = unsafe extern "C" fn(*mut Sqlite3Stmt) -> c_int;
type FnColumnType = unsafe extern "C" fn(*mut Sqlite3Stmt, c_int) -> c_int;
type FnColumnInt64 = unsafe extern "C" fn(*mut Sqlite3Stmt, c_int) -> i64;
type FnColumnDouble = unsafe extern "C" fn(*mut Sqlite3Stmt, c_int) -> f64;
type FnColumnText = unsafe extern "C" fn(*mut Sqlite3Stmt, c_int) -> *const u8;
type FnColumnBlob = unsafe extern "C" fn(*mut Sqlite3Stmt, c_int) -> *const c_void;
type FnColumnBytes = unsafe extern "C" fn(*mut Sqlite3Stmt, c_int) -> c_int;
type FnErrmsg = unsafe extern "C" fn(*mut Sqlite3) -> *const c_char;

struct SqliteApi {
    _library: libloading::Library,
    open_v2: FnOpenV2,
    close_v2: FnCloseV2,
    prepare_v2: FnPrepareV2,
    step: FnStep,
    finalize: FnFinalize,
    column_count: FnColumnCount,
    column_type: FnColumnType,
    column_int64: FnColumnInt64,
    column_double: FnColumnDouble,
    column_text: FnColumnText,
    column_blob: FnColumnBlob,
    column_bytes: FnColumnBytes,
    errmsg: FnErrmsg,
}

// SAFETY: Symbols inside `SqliteApi` are immutable process-wide function pointers.
unsafe impl Send for SqliteApi {}
unsafe impl Sync for SqliteApi {}

fn sqlite_api() -> Result<&'static SqliteApi, String> {
    static API: OnceLock<Option<SqliteApi>> = OnceLock::new();
    API.get_or_init(|| {
        let candidates: &[&str] = if cfg!(target_os = "macos") {
            &["libsqlite3.dylib", "/usr/lib/libsqlite3.dylib"]
        } else if cfg!(target_os = "windows") {
            &["sqlite3.dll", "winsqlite3.dll"]
        } else {
            &["libsqlite3.so.0", "libsqlite3.so"]
        };
        for name in candidates {
            let Ok(library) = (unsafe { libloading::Library::new(name) }) else {
                continue;
            };
            unsafe {
                let (
                    Ok(open_v2),
                    Ok(close_v2),
                    Ok(prepare_v2),
                    Ok(step),
                    Ok(finalize),
                    Ok(column_count),
                    Ok(column_type),
                    Ok(column_int64),
                    Ok(column_double),
                    Ok(column_text),
                    Ok(column_blob),
                    Ok(column_bytes),
                    Ok(errmsg),
                ) = (
                    library.get::<FnOpenV2>(b"sqlite3_open_v2\0").map(|s| *s),
                    library.get::<FnCloseV2>(b"sqlite3_close_v2\0").map(|s| *s),
                    library.get::<FnPrepareV2>(b"sqlite3_prepare_v2\0").map(|s| *s),
                    library.get::<FnStep>(b"sqlite3_step\0").map(|s| *s),
                    library.get::<FnFinalize>(b"sqlite3_finalize\0").map(|s| *s),
                    library.get::<FnColumnCount>(b"sqlite3_column_count\0").map(|s| *s),
                    library.get::<FnColumnType>(b"sqlite3_column_type\0").map(|s| *s),
                    library.get::<FnColumnInt64>(b"sqlite3_column_int64\0").map(|s| *s),
                    library.get::<FnColumnDouble>(b"sqlite3_column_double\0").map(|s| *s),
                    library.get::<FnColumnText>(b"sqlite3_column_text\0").map(|s| *s),
                    library.get::<FnColumnBlob>(b"sqlite3_column_blob\0").map(|s| *s),
                    library.get::<FnColumnBytes>(b"sqlite3_column_bytes\0").map(|s| *s),
                    library.get::<FnErrmsg>(b"sqlite3_errmsg\0").map(|s| *s),
                )
                else {
                    continue;
                };
                return Some(SqliteApi {
                    _library: library,
                    open_v2,
                    close_v2,
                    prepare_v2,
                    step,
                    finalize,
                    column_count,
                    column_type,
                    column_int64,
                    column_double,
                    column_text,
                    column_blob,
                    column_bytes,
                    errmsg,
                });
            }
        }
        None
    })
    .as_ref()
    .ok_or_else(|| "system libsqlite3 could not be loaded".to_string())
}

/// One typed column value returned by [`SqliteDb::query`].
#[derive(Clone, Debug, PartialEq)]
pub enum SqlValue {
    Null,
    Int(i64),
    Float(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl SqlValue {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_string_lossy(&self) -> String {
        match self {
            Self::Text(s) => s.clone(),
            Self::Blob(b) => String::from_utf8_lossy(b).into_owned(),
            Self::Int(n) => n.to_string(),
            Self::Float(f) => f.to_string(),
            Self::Null => String::new(),
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            Self::Float(f) => Some(*f as i64),
            Self::Text(s) => s.trim().parse().ok(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(f) => Some(*f),
            Self::Int(n) => Some(*n as f64),
            Self::Text(s) => s.trim().parse().ok(),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Blob(b) => Some(b.as_slice()),
            Self::Text(s) => Some(s.as_bytes()),
            _ => None,
        }
    }
}

/// Read-only snapshot handle over a copied SQLite database file.
pub struct SqliteDb {
    api: &'static SqliteApi,
    db: *mut Sqlite3,
    temp_dir: PathBuf,
}

/// Copies `src` to `dst`, opening with full Windows share flags (`FILE_SHARE_READ | WRITE | DELETE`) so
/// databases held open by a running Chrome, Edge, Brave, Firefox, or Zen process can still be snapshotted.
fn copy_file_shared(src: &Path, dst: &Path) -> std::io::Result<u64> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_ALL: u32 = 0x0000_0001 | 0x0000_0002 | 0x0000_0004;
        let mut reader = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_ALL)
            .open(src)?;
        let mut writer = std::fs::File::create(dst)?;
        std::io::copy(&mut reader, &mut writer)
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::fs::copy(src, dst)
    }
}

impl SqliteDb {
    /// Copies `path` (and optional `-wal`/`-shm` sidecars) to a temporary directory and opens it read-only.
    pub fn open_snapshot(path: &Path) -> Result<Self, String> {
        if !path.is_file() {
            return Err(format!("database `{}` does not exist", path.display()));
        }
        let api = sqlite_api()?;
        let temp_dir = std::env::temp_dir().join(format!("zendia-import-db-{}", crate::passwords::new_guid()));
        std::fs::create_dir_all(&temp_dir).map_err(|e| format!("create temp dir: {e}"))?;

        let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("import.sqlite");
        let dest = temp_dir.join(file_name);
        if let Err(e) = copy_file_shared(path, &dest) {
            let _ = std::fs::remove_dir_all(&temp_dir);
            return Err(format!("copy `{}`: {e}", path.display()));
        }
        for suffix in ["-wal", "-shm"] {
            let mut src_os = path.as_os_str().to_os_string();
            src_os.push(suffix);
            let src_sidecar = PathBuf::from(src_os);
            if src_sidecar.is_file() {
                let mut dst_os = dest.as_os_str().to_os_string();
                dst_os.push(suffix);
                let _ = copy_file_shared(&src_sidecar, &PathBuf::from(dst_os));
            }
        }

        let cpath = CString::new(dest.to_string_lossy().as_bytes())
            .map_err(|_| "invalid NUL byte in database path".to_string())?;
        let mut db: *mut Sqlite3 = std::ptr::null_mut();
        // SAFETY: Valid NUL-terminated path passed to `sqlite3_open_v2`.
        let rc = unsafe { (api.open_v2)(cpath.as_ptr(), &mut db, SQLITE_OPEN_READONLY, std::ptr::null()) };
        if rc != SQLITE_OK || db.is_null() {
            let msg = if !db.is_null() {
                let err = unsafe { CStr::from_ptr((api.errmsg)(db)).to_string_lossy().into_owned() };
                unsafe { (api.close_v2)(db) };
                err
            } else {
                format!("sqlite3_open_v2 returned {rc}")
            };
            let _ = std::fs::remove_dir_all(&temp_dir);
            return Err(msg);
        }

        Ok(Self { api, db, temp_dir })
    }

    /// Executes a parameterless `SELECT` query and returns all rows.
    pub fn query(&self, sql: &str) -> Result<Vec<Vec<SqlValue>>, String> {
        let csql = CString::new(sql).map_err(|_| "NUL byte in SQL query".to_string())?;
        let mut stmt: *mut Sqlite3Stmt = std::ptr::null_mut();
        // SAFETY: Valid DB handle and NUL-terminated SQL statement.
        let rc = unsafe { (self.api.prepare_v2)(self.db, csql.as_ptr(), -1, &mut stmt, std::ptr::null_mut()) };
        if rc != SQLITE_OK || stmt.is_null() {
            let err = unsafe {
                CStr::from_ptr((self.api.errmsg)(self.db))
                    .to_string_lossy()
                    .into_owned()
            };
            return Err(err);
        }

        let mut rows = Vec::new();
        let col_count = unsafe { (self.api.column_count)(stmt) };
        loop {
            let step_rc = unsafe { (self.api.step)(stmt) };
            if step_rc == SQLITE_ROW {
                let mut row = Vec::with_capacity(col_count.max(0) as usize);
                for idx in 0..col_count {
                    let ty = unsafe { (self.api.column_type)(stmt, idx) };
                    let val = match ty {
                        SQLITE_INTEGER => SqlValue::Int(unsafe { (self.api.column_int64)(stmt, idx) }),
                        SQLITE_FLOAT => SqlValue::Float(unsafe { (self.api.column_double)(stmt, idx) }),
                        SQLITE_TEXT => {
                            let ptr = unsafe { (self.api.column_text)(stmt, idx) };
                            let len = unsafe { (self.api.column_bytes)(stmt, idx) }.max(0) as usize;
                            if ptr.is_null() || len == 0 {
                                SqlValue::Text(String::new())
                            } else {
                                let bytes: Vec<u8> = (0..len).map(|i| unsafe { *ptr.add(i) }).collect();
                                SqlValue::Text(String::from_utf8_lossy(&bytes).into_owned())
                            }
                        }
                        SQLITE_BLOB => {
                            let ptr = unsafe { (self.api.column_blob)(stmt, idx) } as *const u8;
                            let len = unsafe { (self.api.column_bytes)(stmt, idx) }.max(0) as usize;
                            if ptr.is_null() || len == 0 {
                                SqlValue::Blob(Vec::new())
                            } else {
                                let bytes: Vec<u8> = (0..len).map(|i| unsafe { *ptr.add(i) }).collect();
                                SqlValue::Blob(bytes)
                            }
                        }
                        SQLITE_NULL => SqlValue::Null,
                        _ => SqlValue::Null,
                    };
                    row.push(val);
                }
                rows.push(row);
            } else if step_rc == SQLITE_DONE {
                break;
            } else {
                let err = unsafe {
                    CStr::from_ptr((self.api.errmsg)(self.db))
                        .to_string_lossy()
                        .into_owned()
                };
                unsafe { (self.api.finalize)(stmt) };
                return Err(err);
            }
        }
        unsafe { (self.api.finalize)(stmt) };
        Ok(rows)
    }

    /// Returns whether a table named `table_name` exists in `sqlite_master`.
    pub fn has_table(&self, table_name: &str) -> bool {
        let escaped = table_name.replace('\'', "''");
        self.query(&format!(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='{escaped}' LIMIT 1"
        ))
        .is_ok_and(|rows| !rows.is_empty())
    }

    /// Test-only helper that creates a new SQLite database at `path` and executes `statements`.
    #[cfg(test)]
    pub fn create_for_test(path: &Path, statements: &[&str]) -> Result<(), String> {
        const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
        const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create_dir_all: {e}"))?;
        }
        let api = sqlite_api()?;
        let cpath = CString::new(path.to_string_lossy().as_bytes()).map_err(|_| "NUL in path".to_string())?;
        let mut db: *mut Sqlite3 = std::ptr::null_mut();
        let rc = unsafe {
            (api.open_v2)(
                cpath.as_ptr(),
                &mut db,
                SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE,
                std::ptr::null(),
            )
        };
        if rc != SQLITE_OK || db.is_null() {
            if !db.is_null() {
                unsafe { (api.close_v2)(db) };
            }
            return Err(format!("sqlite3_open_v2 create failed ({rc})"));
        }
        let mut err: Option<String> = None;
        for sql in statements {
            let Ok(csql) = CString::new(*sql) else {
                err = Some("NUL in SQL".to_string());
                break;
            };
            let mut stmt: *mut Sqlite3Stmt = std::ptr::null_mut();
            let rc = unsafe { (api.prepare_v2)(db, csql.as_ptr(), -1, &mut stmt, std::ptr::null_mut()) };
            if rc != SQLITE_OK || stmt.is_null() {
                let msg = unsafe { CStr::from_ptr((api.errmsg)(db)).to_string_lossy().into_owned() };
                err = Some(format!("{msg} in `{sql}`"));
                break;
            }
            let step_rc = unsafe { (api.step)(stmt) };
            unsafe { (api.finalize)(stmt) };
            if step_rc != SQLITE_DONE && step_rc != SQLITE_ROW {
                let msg = unsafe { CStr::from_ptr((api.errmsg)(db)).to_string_lossy().into_owned() };
                err = Some(format!("{msg} stepping `{sql}`"));
                break;
            }
        }
        unsafe { (api.close_v2)(db) };
        match err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

impl Drop for SqliteDb {
    fn drop(&mut self) {
        if !self.db.is_null() {
            unsafe {
                (self.api.close_v2)(self.db);
            }
            self.db = std::ptr::null_mut();
        }
        let _ = std::fs::remove_dir_all(&self.temp_dir);
    }
}
