//! Keeps what Skia makes of its shaders, next to what the graphics driver makes of them.
//!
//! Skia writes a shader for each kind of drawing and translates it for the graphics driver when it's first used. Each
//! takes about a millisecond of the UI thread: half of the first frame's time, and some of the first menu's.
//!
//! `skia_safe` can't give Skia a `GrContextOptions::PersistentCache`, a C++ class for its users to implement. So this
//! lays out the object as C++ compilers do. That is only done for x86_64: C++ returns `load`'s value in a way on ARM
//! that Rust has no words for, and nothing here could test it.

use freya_engine::prelude::gpu::ContextOptions;

/// The options for a context that draws with the GPU and driver that `device` describes. Shaders are only kept if
/// [`keep_shaders_in`](super::keep_shaders_in) was called.
pub(super) fn context_options(device: &[&[u8]]) -> ContextOptions {
    #[allow(unused_mut)]
    let mut options = ContextOptions::default();
    #[cfg(target_arch = "x86_64")]
    if let Some(cache) = cache::Cache::for_device(device) {
        cache.add_to(&mut options);
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = device;
    options
}

#[cfg(target_arch = "x86_64")]
pub(super) mod cache {
    use std::{ffi::c_void, mem::ManuallyDrop};

    use freya_engine::prelude::{SkData, gpu::ContextOptions};
    use skia_bindings::GrContextOptions;

    use crate::drivers::shader_cache::{self, hash};

    /// `GrContextOptions::PersistentCache`, a class with virtual functions and nothing else.
    #[repr(C)]
    pub struct Cache {
        functions: *const Functions,
        /// Goes before Skia's own keys, as those only tell the shaders of one Skia and one device apart.
        prefix: [u8; 12],
    }

    /// A pointer to Skia's data, borrowed from it.
    type DataPointer = *const c_void;

    type Destroy = unsafe extern "C" fn(*mut Cache);
    type Store = unsafe extern "C" fn(*mut Cache, DataPointer, DataPointer);
    type StoreDescribed = unsafe extern "C" fn(*mut Cache, DataPointer, DataPointer, *const c_void);
    /// `sk_sp<SkData> load(const SkData&)`. The result goes to a place the caller gives, which is the first argument
    /// for most compilers and the second one for Microsoft's.
    #[cfg(not(target_env = "msvc"))]
    type Load = unsafe extern "C" fn(*mut *mut c_void, *mut Cache, DataPointer) -> *mut *mut c_void;
    #[cfg(target_env = "msvc")]
    type Load = unsafe extern "C" fn(*mut Cache, *mut *mut c_void, DataPointer) -> *mut *mut c_void;

    /// The table of virtual functions, in the order of the class. An object points to its first function.
    #[cfg(not(target_env = "msvc"))]
    #[repr(C)]
    struct Functions {
        destroy: Destroy,
        destroy_and_free: Destroy,
        load: Load,
        store: Store,
        store_described: StoreDescribed,
    }

    /// Microsoft's has one destructor, and overloads the other way round.
    #[cfg(target_env = "msvc")]
    #[repr(C)]
    struct Functions {
        destroy: Destroy,
        load: Load,
        store_described: StoreDescribed,
        store: Store,
    }

    static FUNCTIONS: Functions = Functions {
        destroy: never_destroyed,
        #[cfg(not(target_env = "msvc"))]
        destroy_and_free: never_destroyed,
        load,
        store,
        store_described,
    };

    const _: () = assert!(
        size_of::<ContextOptions>() == size_of::<GrContextOptions>()
            && align_of::<ContextOptions>() == align_of::<GrContextOptions>()
            && size_of::<SkData>() == size_of::<*mut c_void>()
    );

    impl Cache {
        pub(super) fn for_device(device: &[&[u8]]) -> Option<&'static Self> {
            use std::sync::{Mutex, PoisonError};
            static INTERNED: Mutex<Vec<([u8; 12], &'static Cache)>> = Mutex::new(Vec::new());

            let build = shader_cache::build()?;
            let mut prefix = *b"skia\0\0\0\0\0\0\0\0";
            let device = device.iter().fold(build, |seed, part| {
                let with_len = hash(&(part.len() as u64).to_le_bytes(), seed);
                hash(part, with_len)
            });
            prefix[4..].copy_from_slice(&device.to_le_bytes());

            let mut interned = INTERNED.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(&(_, existing)) = interned.iter().find(|(p, _)| *p == prefix) {
                return Some(existing);
            }
            // SAFETY: Interned once per unique device prefix for the process lifetime so repeated context rebuilds
            //         reuse the same static object without leaking.
            let leaked: &'static Self = Box::leak(Box::new(Self {
                functions: &raw const FUNCTIONS,
                prefix,
            }));
            interned.push((prefix, leaked));
            Some(leaked)
        }

        pub(super) fn add_to(&'static self, options: &mut ContextOptions) {
            // SAFETY: `ContextOptions` is `GrContextOptions` under another name. Skia only calls the functions, and
            //         those only read the object.
            let options = unsafe { &mut *(&raw mut *options).cast::<GrContextOptions>() };
            options.fPersistentCache = (&raw const *self).cast_mut().cast();
        }

        fn key(&self, key: &[u8]) -> Vec<u8> {
            [&self.prefix[..], key].concat()
        }
    }

    /// # Safety
    /// `data` points to an `SkData`, which outlives the result.
    unsafe fn bytes<'a>(data: &'a DataPointer) -> &'a [u8] {
        // SAFETY: `SkData` (Skia's `Data`) is such a pointer. Only looking through it leaves its owners as they are.
        unsafe { &*(&raw const *data).cast::<SkData>() }.as_bytes()
    }

    #[cfg(not(target_env = "msvc"))]
    unsafe extern "C" fn load(result: *mut *mut c_void, this: *mut Cache, key: DataPointer) -> *mut *mut c_void {
        // SAFETY: Skia passes an object of ours, a key, and room for a pointer.
        unsafe { result.write(find(&*this, bytes(&key))) };
        result
    }

    #[cfg(target_env = "msvc")]
    unsafe extern "C" fn load(this: *mut Cache, result: *mut *mut c_void, key: DataPointer) -> *mut *mut c_void {
        // SAFETY: Skia passes an object of ours, a key, and room for a pointer.
        unsafe { result.write(find(&*this, bytes(&key))) };
        result
    }

    /// An `SkData` that belongs to the caller, or null.
    fn find(cache: &Cache, key: &[u8]) -> *mut c_void {
        let Some(shader) = shader_cache::get(&cache.key(key)) else {
            return std::ptr::null_mut();
        };
        #[cfg(test)]
        FOUND.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let shader = ManuallyDrop::new(SkData::new_copy(&shader));
        // SAFETY: `SkData` (Skia's `Data`) is a pointer that owns what it points to, and that goes to the caller.
        unsafe { (&raw const *shader).cast::<*mut c_void>().read() }
    }

    #[cfg(test)]
    pub static FOUND: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    unsafe extern "C" fn store(this: *mut Cache, key: DataPointer, shader: DataPointer) {
        // SAFETY: Skia passes an object of ours, a key and a shader.
        unsafe { shader_cache::set(&(*this).key(bytes(&key)), bytes(&shader)) };
    }

    unsafe extern "C" fn store_described(this: *mut Cache, key: DataPointer, shader: DataPointer, _: *const c_void) {
        // SAFETY: As above.
        unsafe { store(this, key, shader) };
    }

    /// The options only borrow the object.
    unsafe extern "C" fn never_destroyed(_: *mut Cache) {}

    // SAFETY: Nothing in the table or Cache changes after creation, and its functions may be called from any thread.
    unsafe impl Sync for Functions {}
    unsafe impl Sync for Cache {}
}
