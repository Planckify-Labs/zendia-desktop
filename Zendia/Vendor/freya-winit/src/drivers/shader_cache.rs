//! Compiled shaders, kept on disk for the next start.
//!
//! On Windows, ANGLE translates each shader to Direct3D's language and has it compiled when something is first drawn with
//! it. That takes tens of milliseconds, so without a cache the first menu, popup or page button after every start
//! stutters. Vulkan drivers keep their own.
//!
//! What Skia gives to either is kept as well, see `skia_shaders.rs`.

#[cfg(any(target_os = "windows", test))]
use std::{cell::RefCell, ffi::c_void};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock, RwLock,
        mpsc::{RecvTimeoutError, SyncSender, sync_channel},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAGIC: &[u8; 4] = b"ZSC2";
const HEADER: usize = 16;
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
/// Updates of ANGLE and of graphics drivers leave shaders behind that nothing asks for again.
const MAX_TOTAL_BYTES: u64 = 48 * 1024 * 1024;
/// Guard against corrupted or unexpectedly huge cache entries before allocating.
const MAX_ENTRY_BYTES: u64 = 16 * 1024 * 1024;
/// Bounded async writer queue so stalled disks never buffer unbounded shader blobs in RAM.
const MAX_QUEUED_JOBS: usize = 256;
/// Small write-through buffer so a shader written asynchronously is immediately visible to reads.
const MAX_PENDING_ENTRIES: usize = 64;
const MAX_PENDING_BYTES: usize = 8 * 1024 * 1024;
/// Defer the `stat()`-heavy eviction sweep off cold startup I/O, and re-run periodically during long sessions.
const INITIAL_SWEEP_DELAY: Duration = Duration::from_secs(15);
const SWEEP_EVERY_BYTES: u64 = 8 * 1024 * 1024;
/// Orphaned `.tmp` files from crashed or `_exit(0)` processes older than this are pruned during sweeps.
const STALE_TMP_AGE: Duration = Duration::from_secs(5 * 60);

static CACHE: OnceLock<ShaderCache> = OnceLock::new();

/// Where to keep compiled shaders, and which version of the app this is. The first call counts, and it has to come
/// before the first window.
pub fn keep_shaders_in(folder: PathBuf, app_version: &'static str) {
    CACHE.get_or_init(|| ShaderCache::new(folder, app_version));
}

pub(super) fn get(key: &[u8]) -> Option<Vec<u8>> {
    CACHE.get()?.get(key)
}

pub(super) fn set(key: &[u8], value: &[u8]) {
    if let Some(cache) = CACHE.get() {
        cache.set(key, value);
    }
}

/// A number for this build of the app, if shaders are kept: another one can come with another Skia, which may write
/// other shaders for the same key.
pub(super) fn build() -> Option<u64> {
    CACHE.get()?.build_id()
}

enum WriteJob {
    Store { id: u128, path: PathBuf, bytes: Vec<u8> },
    Touch(PathBuf),
}

#[derive(Default)]
struct CacheIndex {
    scanned: bool,
    disk_keys: HashSet<u128>,
    touched: HashSet<u128>,
    pending: HashMap<u128, (Vec<u8>, Vec<u8>)>,
    pending_bytes: usize,
}

struct ShaderCache {
    folder: PathBuf,
    app_version: &'static str,
    build_id: OnceLock<Option<u64>>,
    index: Arc<RwLock<CacheIndex>>,
    /// Files to write or touch, for a thread of their own: the UI thread compiles shaders in the middle of a frame.
    writes: Option<SyncSender<WriteJob>>,
}

impl ShaderCache {
    fn new(folder: PathBuf, app_version: &'static str) -> Self {
        let index = Arc::new(RwLock::new(CacheIndex::default()));
        let (writes, to_write) = sync_channel::<WriteJob>(MAX_QUEUED_JOBS);
        let writer = {
            let folder = folder.clone();
            let index = Arc::clone(&index);
            std::thread::Builder::new()
                .name("freya-shader-cache".into())
                .spawn(move || {
                    // Populate the filename index without `stat()`ing every entry so cache misses on the UI thread
                    // skip disk syscalls while avoiding cold-start metadata storms.
                    let existing = scan_disk_keys(&folder);
                    if let Ok(mut guard) = index.write() {
                        guard.disk_keys.extend(existing);
                        guard.scanned = true;
                    }

                    let mut next_sweep_at = Some(Instant::now() + INITIAL_SWEEP_DELAY);
                    let mut bytes_written_since_sweep = 0u64;
                    loop {
                        let job = match next_sweep_at {
                            Some(deadline) => {
                                let wait = deadline.saturating_duration_since(Instant::now());
                                match to_write.recv_timeout(wait) {
                                    Ok(job) => Some(job),
                                    Err(RecvTimeoutError::Timeout) => {
                                        remove_oldest(&folder, MAX_TOTAL_BYTES);
                                        bytes_written_since_sweep = 0;
                                        next_sweep_at = None;
                                        continue;
                                    }
                                    Err(RecvTimeoutError::Disconnected) => break,
                                }
                            }
                            None => match to_write.recv() {
                                Ok(job) => Some(job),
                                Err(_) => break,
                            },
                        };
                        let Some(job) = job else {
                            continue;
                        };
                        match job {
                            WriteJob::Store { id, path, bytes } => {
                                let len = bytes.len() as u64;
                                let ok = write(&path, &bytes);
                                if let Ok(mut guard) = index.write() {
                                    if let Some((k, v)) = guard.pending.remove(&id) {
                                        guard.pending_bytes = guard.pending_bytes.saturating_sub(k.len() + v.len());
                                    }
                                    if ok {
                                        guard.disk_keys.insert(id);
                                        guard.touched.insert(id);
                                    }
                                }
                                if ok {
                                    bytes_written_since_sweep = bytes_written_since_sweep.saturating_add(len);
                                    if bytes_written_since_sweep >= SWEEP_EVERY_BYTES {
                                        remove_oldest(&folder, MAX_TOTAL_BYTES);
                                        bytes_written_since_sweep = 0;
                                        next_sweep_at = None;
                                    }
                                }
                            }
                            WriteJob::Touch(path) => {
                                if let Ok(file) = fs::File::options().write(true).open(&path) {
                                    let _ = file.set_modified(SystemTime::now());
                                }
                            }
                        }
                    }
                })
        };
        Self {
            folder,
            app_version,
            build_id: OnceLock::new(),
            index,
            writes: writer.is_ok().then_some(writes),
        }
    }

    fn build_id(&self) -> Option<u64> {
        *self.build_id.get_or_init(|| {
            let program = std::env::current_exe().and_then(fs::metadata).ok()?;
            let changed = program.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            let parts = [program.len(), changed.as_nanos() as u64];
            let mut bytes = [0u8; 16];
            bytes[..8].copy_from_slice(&parts[0].to_le_bytes());
            bytes[8..].copy_from_slice(&parts[1].to_le_bytes());
            Some(hash(&bytes, hash(self.app_version.as_bytes(), FNV_OFFSET_BASIS)))
        })
    }

    fn key_id(key: &[u8]) -> u128 {
        let h1 = hash(key, FNV_OFFSET_BASIS);
        let h2 = hash(key, 0x9ae1_6a3b_2f90_404f);
        (u128::from(h1) << 64) | u128::from(h2)
    }

    fn path_for_id(&self, id: u128) -> PathBuf {
        self.folder.join(format!("{id:032x}.bin"))
    }

    #[cfg(test)]
    fn path(&self, key: &[u8]) -> PathBuf {
        self.path_for_id(Self::key_id(key))
    }

    fn get(&self, key: &[u8]) -> Option<Vec<u8>> {
        let id = Self::key_id(key);
        let mut need_touch = false;
        if let Ok(guard) = self.index.read() {
            if let Some((stored_key, value)) = guard.pending.get(&id)
                && stored_key.as_slice() == key
            {
                return Some(value.clone());
            }
            if guard.scanned && !guard.disk_keys.contains(&id) {
                return None;
            }
            need_touch = !guard.touched.contains(&id);
        }

        let path = self.path_for_id(id);
        let raw = read_bounded(&path, MAX_ENTRY_BYTES)?;
        let decoded = decode(key, raw);
        if decoded.is_some() {
            if need_touch
                && let Some(writes) = &self.writes
                && let Ok(mut guard) = self.index.write()
                && guard.touched.insert(id)
            {
                let _ = writes.try_send(WriteJob::Touch(path));
            }
        } else if let Ok(mut guard) = self.index.write() {
            guard.disk_keys.remove(&id);
        }
        decoded
    }

    fn set(&self, key: &[u8], value: &[u8]) {
        let Some(encoded) = encode(key, value) else {
            return;
        };
        if encoded.len() as u64 > MAX_ENTRY_BYTES {
            return;
        }
        let id = Self::key_id(key);
        let path = self.path_for_id(id);
        if let Ok(mut guard) = self.index.write() {
            let entry_bytes = key.len() + value.len();
            if let Some((old_k, old_v)) = guard.pending.remove(&id) {
                guard.pending_bytes = guard.pending_bytes.saturating_sub(old_k.len() + old_v.len());
            }
            if guard.pending.len() < MAX_PENDING_ENTRIES && guard.pending_bytes + entry_bytes <= MAX_PENDING_BYTES {
                guard.pending.insert(id, (key.to_vec(), value.to_vec()));
                guard.pending_bytes += entry_bytes;
            }
        }
        if let Some(writes) = &self.writes
            && writes
                .try_send(WriteJob::Store {
                    id,
                    path,
                    bytes: encoded,
                })
                .is_err()
            && let Ok(mut guard) = self.index.write()
            && let Some((k, v)) = guard.pending.remove(&id)
        {
            guard.pending_bytes = guard.pending_bytes.saturating_sub(k.len() + v.len());
        }
    }

    #[cfg(test)]
    fn refresh_index_for_test(&self) {
        let existing = scan_disk_keys(&self.folder);
        if let Ok(mut guard) = self.index.write() {
            guard.disk_keys = existing;
            guard.scanned = true;
        }
    }
}

fn scan_disk_keys(folder: &Path) -> HashSet<u128> {
    let Ok(entries) = fs::read_dir(folder) else {
        return HashSet::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let hex = name.strip_suffix(".bin")?;
            (hex.len() == 32).then(|| u128::from_str_radix(hex, 16).ok())?
        })
        .collect()
}

fn read_bounded(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    let mut file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len < HEADER as u64 || len > max_bytes {
        return None;
    }
    let mut buf = Vec::with_capacity(len as usize);
    std::io::Read::read_to_end(&mut file, &mut buf).ok()?;
    Some(buf)
}

/// FNV-1a.
pub(super) fn hash(bytes: &[u8], seed: u64) -> u64 {
    bytes.iter().fold(seed, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3)
    })
}

fn encode(key: &[u8], value: &[u8]) -> Option<Vec<u8>> {
    let key_len = u32::try_from(key.len()).ok()?;
    let total = HEADER.checked_add(key.len())?.checked_add(value.len())?;
    let mut file = Vec::with_capacity(total);
    file.extend_from_slice(MAGIC);
    file.extend_from_slice(&key_len.to_le_bytes());
    file.extend_from_slice(&hash(value, FNV_OFFSET_BASIS).to_le_bytes());
    file.extend_from_slice(key);
    file.extend_from_slice(value);
    Some(file)
}

/// The value in `file`, if it is one for `key` and is whole.
fn decode(key: &[u8], mut file: Vec<u8>) -> Option<Vec<u8>> {
    let header = file.get(..HEADER)?;
    let key_length = u32::from_le_bytes(header[4..8].try_into().ok()?) as usize;
    let checksum = u64::from_le_bytes(header[8..16].try_into().ok()?);
    let value_offset = HEADER.checked_add(key_length)?;
    if &header[..4] != MAGIC || key_length != key.len() || file.get(HEADER..value_offset)? != key {
        return None;
    }
    let value = file.split_off(value_offset);
    (hash(&value, FNV_OFFSET_BASIS) == checksum).then_some(value)
}

/// Under another name first: another Zendia may read the file at any time.
fn write(path: &Path, bytes: &[u8]) -> bool {
    let unfinished = path.with_extension(format!("{}.tmp", std::process::id()));
    let written = path
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(&unfinished, bytes))
        .and_then(|()| fs::rename(&unfinished, path));
    if let Err(error) = written {
        tracing::debug!("could not keep a compiled shader: {error}");
        let _ = fs::remove_file(&unfinished);
        return false;
    }
    true
}

fn remove_oldest(folder: &Path, max_total_bytes: u64) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let now = SystemTime::now();
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let about = entry.metadata().ok().filter(|about| about.is_file())?;
            let modified = about.modified().ok()?;
            let ext = path.extension().and_then(|e| e.to_str());
            if ext == Some("tmp") {
                if now.duration_since(modified).is_ok_and(|age| age >= STALE_TMP_AGE) {
                    let _ = fs::remove_file(&path);
                }
                return None;
            }
            if ext != Some("bin") {
                return None;
            }
            Some((modified, about.len(), path))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    files.sort();
    for (_, size, path) in files {
        if total <= max_total_bytes {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
}

#[cfg(any(target_os = "windows", test))]
thread_local! {
    /// The value ANGLE asked the size of. It asks for the value itself next.
    static ASKED_FOR: RefCell<Option<(Vec<u8>, Vec<u8>)>> = const { RefCell::new(None) };
}

/// # Safety
/// `data` points to `size` bytes, or is null.
#[cfg(any(target_os = "windows", test))]
unsafe fn bytes<'a>(data: *const c_void, size: isize) -> Option<&'a [u8]> {
    let size = usize::try_from(size).ok().filter(|size| *size > 0 && !data.is_null())?;
    // SAFETY: As above.
    Some(unsafe { std::slice::from_raw_parts(data.cast(), size) })
}

/// `EGLSetBlobFuncANDROID`
#[cfg(any(target_os = "windows", test))]
pub(super) unsafe extern "C" fn set_blob(key: *const c_void, key_size: isize, value: *const c_void, value_size: isize) {
    // SAFETY: ANGLE passes a key and a value with their sizes.
    if let (Some(key), Some(value)) = unsafe { (bytes(key, key_size), bytes(value, value_size)) } {
        // Invalidate any stale cached size-query value for this key.
        ASKED_FOR.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.as_ref().is_some_and(|(known, _)| known.as_slice() == key) {
                *slot = None;
            }
        });
        set(key, value);
    }
}

/// `EGLGetBlobFuncANDROID`: the size of the value, which is copied to `value` when it fits.
#[cfg(any(target_os = "windows", test))]
pub(super) unsafe extern "C" fn get_blob(
    key: *const c_void,
    key_size: isize,
    value: *mut c_void,
    value_size: isize,
) -> isize {
    // SAFETY: ANGLE passes a key with its size.
    let Some(key) = (unsafe { bytes(key, key_size) }) else {
        return 0;
    };
    let asked_for = ASKED_FOR
        .take()
        .filter(|(known, _)| known == key)
        .map(|(_, found)| found)
        .or_else(|| get(key));
    let Some(found) = asked_for else {
        return 0;
    };
    let Ok(size) = isize::try_from(found.len()) else {
        return 0;
    };
    if value.is_null() || value_size < size {
        ASKED_FOR.set(Some((key.to_vec(), found)));
    } else {
        // SAFETY: ANGLE passes room for `value_size` bytes, which is enough.
        unsafe { std::ptr::copy_nonoverlapping(found.as_ptr(), value.cast(), found.len()) };
    }
    size
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn is_on() -> bool {
    CACHE.get().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("zendia-shaders-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn gives_back_what_was_kept_and_nothing_that_is_damaged() {
        let folder = folder("kept");
        let cache = ShaderCache::new(folder.clone(), "1.2.3");
        assert_eq!(cache.get(b"key"), None);
        let path = cache.path(b"key");
        assert!(write(&path, &encode(b"key", b"compiled").unwrap()));
        cache.refresh_index_for_test();
        assert_eq!(cache.get(b"key").as_deref(), Some(&b"compiled"[..]));
        assert_eq!(cache.get(b"other"), None);
        assert!(write(&path, &encode(b"key", b"newer").unwrap()));
        cache.refresh_index_for_test();
        assert_eq!(cache.get(b"key").as_deref(), Some(&b"newer"[..]));

        let whole = encode(b"key", b"compiled").unwrap();
        for length in 0..whole.len() {
            assert!(write(&path, &whole[..length]));
            cache.refresh_index_for_test();
            assert_eq!(cache.get(b"key"), None, "cut off after {length} bytes");
        }
        for index in 0..whole.len() {
            let mut damaged = whole.clone();
            damaged[index] ^= 0x10;
            assert!(write(&path, &damaged));
            cache.refresh_index_for_test();
            assert_eq!(cache.get(b"key"), None, "damaged at byte {index}");
        }
        // Leading zero bytes must contribute to the checksum (non-zero FNV offset basis).
        let zeros_a = encode(b"z", &[0, 0, 1]).unwrap();
        let zeros_b = encode(b"z", &[0, 1]).unwrap();
        assert_ne!(&zeros_a[8..16], &zeros_b[8..16]);
        let _ = fs::remove_dir_all(folder);
    }

    #[test]
    fn writes_on_its_own_thread() {
        let folder = folder("thread");
        let cache = ShaderCache::new(folder.clone(), "1.2.3");
        cache.set(b"key", b"compiled");
        // Immediately readable from the write-through pending cache.
        assert_eq!(cache.get(b"key").as_deref(), Some(&b"compiled"[..]));
        // Also lands on disk asynchronously.
        let path = cache.path(b"key");
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !path.is_file() {
            assert!(std::time::Instant::now() < end, "never written");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let _ = fs::remove_dir_all(folder);
    }

    #[test]
    fn the_oldest_go_when_there_are_too_many() {
        let folder = folder("oldest");
        let now = std::time::SystemTime::now();
        for age in 0..5u64 {
            let path = folder.join(format!("{age}.bin"));
            assert!(write(&path, &[0; 100]));
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(now - std::time::Duration::from_secs(age * 60))
                .unwrap();
        }
        remove_oldest(&folder, 250);
        let mut left: Vec<_> = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["0.bin", "1.bin"]);
        remove_oldest(&folder.join("missing"), 0);
        let _ = fs::remove_dir_all(folder);
    }

    /// As ANGLE asks: first for the size, then for the value.
    #[test]
    fn answers_angle() {
        let folder = folder("angle");
        assert!(!is_on());
        assert_eq!(build(), None);
        keep_shaders_in(folder.clone(), "1.2.3");
        assert!(is_on());
        assert!(build().is_some() && build() == build());
        let (key, value) = (b"program", b"compiled");
        let ask = |room: &mut [u8]| {
            let to = if room.is_empty() {
                std::ptr::null_mut()
            } else {
                room.as_mut_ptr().cast()
            };
            // SAFETY: The pointers are to slices of these sizes.
            unsafe { get_blob(key.as_ptr().cast(), key.len() as isize, to, room.len() as isize) }
        };
        assert_eq!(ask(&mut []), 0);
        // SAFETY: As above.
        unsafe {
            set_blob(
                key.as_ptr().cast(),
                key.len() as isize,
                value.as_ptr().cast(),
                value.len() as isize,
            )
        };
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while ask(&mut []) == 0 {
            assert!(std::time::Instant::now() < end, "never written");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let mut small = [0; 3];
        assert_eq!(ask(&mut small), 8);
        assert_eq!(small, [0; 3]);
        let mut room = [0; 10];
        assert_eq!(ask(&mut room), 8);
        assert_eq!(&room, b"compiled\0\0");
        // SAFETY: Neither is read.
        assert_eq!(unsafe { get_blob(std::ptr::null(), 0, std::ptr::null_mut(), 0) }, 0);
        unsafe { set_blob(std::ptr::null(), 4, std::ptr::null(), -1) };
        let _ = fs::remove_dir_all(folder);
    }
}
