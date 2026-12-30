// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Secret storage for download logins: the freedesktop Secret Service (GNOME Keyring, KWallet) when the session has
//! one, otherwise a private file in the profile readable only by the user.

use crate::download_prefs::SecretStore;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The best store available: the OS keychain (Secret Service on Linux, Credential Manager on Windows),
/// or `fallback_file` when there is none.
pub fn open_secret_store(fallback_file: PathBuf) -> Box<dyn SecretStore> {
    #[cfg(target_os = "linux")]
    if std::env::var_os("ZENDIA_SECRETS_FILE_ONLY").is_none() {
        match secret_service::SecretServiceStore::connect() {
            Ok(Some(store)) => return Box::new(store),
            Err(error) if crate::bounded::bus_timed_out(&error) => {
                eprintln!("zendia: the keychain does not answer; saved passwords are not available until a restart");
                return Box::new(SilentSecretStore);
            }
            Ok(None) | Err(_) => {}
        }
    }
    #[cfg(target_os = "windows")]
    if std::env::var_os("ZENDIA_SECRETS_FILE_ONLY").is_none() {
        return Box::new(windows_cred::WindowsCredentialStore);
    }
    Box::new(FileSecretStore::new(fallback_file))
}

/// Reads the secret `key` of another profile, whose own files are in `zendia_dir`.
pub fn read_secret_of(zendia_dir: &Path, key: &str) -> Option<String> {
    let file = FileSecretStore::new(zendia_dir.join("downloads").join("secrets.json"));
    if std::env::var_os("ZENDIA_SECRETS_FILE_ONLY").is_some() {
        return file.get(key);
    }
    let scope = crate::profiles::keyring_scope_of(zendia_dir);
    #[cfg(target_os = "linux")]
    let kept = secret_service::SecretServiceStore::connect()
        .ok()
        .flatten()
        .and_then(|store| store.get_of(Some(scope), key));
    #[cfg(target_os = "windows")]
    let kept = windows_cred::read_of(&scope, key);
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let kept = {
        let _ = scope;
        None
    };
    kept.or_else(|| file.get(key))
}

/// Stands in for a keychain that is there but does not answer. The secrets are in that keychain, so keeping new ones in
/// the private file instead would leave the browser with two sets of them.
#[cfg(target_os = "linux")]
struct SilentSecretStore;

#[cfg(target_os = "linux")]
impl SecretStore for SilentSecretStore {
    fn get(&self, _: &str) -> Option<String> {
        None
    }

    fn set(&self, _: &str, _: &str, _: &str) -> Result<(), String> {
        Err("The keychain does not answer".to_string())
    }

    fn delete(&self, _: &str) -> Result<(), String> {
        Err("The keychain does not answer".to_string())
    }

    fn location(&self) -> String {
        "the system keychain, which does not answer".to_string()
    }
}

/// Secrets in a JSON file created with mode 0600. Used when no keychain is running (headless sessions, minimal
/// desktops); Settings says so.
pub struct FileSecretStore {
    path: PathBuf,
    lock: Mutex<()>,
}

impl FileSecretStore {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    fn read_all(&self) -> BTreeMap<String, String> {
        fs::read(&self.path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn write_all(&self, map: &BTreeMap<String, String>) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
            }
        }
        static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = self
            .path
            .with_extension(format!("json.{}.{seq}.tmp", std::process::id()));
        let mut bytes = serde_json::to_vec(map).map_err(|e| e.to_string())?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
            options.custom_flags(libc::O_NOFOLLOW);
        }
        let write_result = (|| -> Result<(), String> {
            let mut file = options.open(&tmp).map_err(|e| e.to_string())?;
            file.write_all(&bytes).map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
            fs::rename(&tmp, &self.path).map_err(|e| e.to_string())
        })();
        // Zeroize plaintext secret buffer regardless of write outcome.
        for b in &mut bytes {
            // SAFETY: volatile write to a valid mutable byte prevents the compiler from eliding secret scrubbing.
            unsafe { std::ptr::write_volatile(b, 0) };
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
        if write_result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        write_result
    }
}

impl SecretStore for FileSecretStore {
    fn get(&self, key: &str) -> Option<String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.read_all().get(key).cloned()
    }

    fn set(&self, key: &str, _label: &str, value: &str) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut map = self.read_all();
        map.insert(key.to_string(), value.to_string());
        self.write_all(&map)
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut map = self.read_all();
        if map.remove(key).is_some() {
            self.write_all(&map)?;
        }
        Ok(())
    }

    fn location(&self) -> String {
        "a private file in your profile (no system keychain found)".to_string()
    }
}

#[cfg(target_os = "windows")]
mod windows_cred {
    //! Windows Credential Manager backend (`CredReadW` / `CredWriteW` / `CredDeleteW`).

    use crate::download_prefs::SecretStore;
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
    };

    pub struct WindowsCredentialStore;

    fn target_wide(key: &str) -> Vec<u16> {
        let scoped = if let Some(active) = crate::profiles::active_profile() {
            format!("Zendia:{}:{key}", active.keyring_scope())
        } else {
            format!("Zendia:{key}")
        };
        scoped.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// The secret `key` of the profile with keyring scope `scope`. A profile from before scopes has it without one.
    pub fn read_of(scope: &str, key: &str) -> Option<String> {
        let scoped: Vec<u16> = format!("Zendia:{scope}:{key}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        read_target(&scoped).or_else(|| read_target(&legacy_target_wide(key)))
    }

    fn legacy_target_wide(key: &str) -> Vec<u16> {
        format!("Zendia:{key}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect()
    }

    fn read_target(target: &[u16]) -> Option<String> {
        let mut cred_ptr: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `target` is NUL-terminated UTF-16; on success `cred_ptr` is freed with `CredFree`.
        let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) };
        if ok == 0 || cred_ptr.is_null() {
            return None;
        }
        let result = unsafe {
            let cred = &*cred_ptr;
            if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
                None
            } else {
                let bytes = std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize);
                String::from_utf8(bytes.to_vec()).ok()
            }
        };
        unsafe { CredFree(cred_ptr.cast()) };
        result
    }

    impl SecretStore for WindowsCredentialStore {
        fn get(&self, key: &str) -> Option<String> {
            let target = target_wide(key);
            if let Some(val) = read_target(&target) {
                return Some(val);
            }
            // Fall back to unscoped legacy credential name if this profile is migrating from before profile scoping.
            let legacy = legacy_target_wide(key);
            if legacy != target {
                return read_target(&legacy);
            }
            None
        }

        fn set(&self, key: &str, label: &str, value: &str) -> Result<(), String> {
            let mut target = target_wide(key);
            let mut comment: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
            let mut user: Vec<u16> = "zendia".encode_utf16().chain(std::iter::once(0)).collect();
            let mut blob = value.as_bytes().to_vec();
            let mut cred: CREDENTIALW = unsafe { std::mem::zeroed() };
            cred.Type = CRED_TYPE_GENERIC;
            cred.TargetName = target.as_mut_ptr();
            cred.Comment = comment.as_mut_ptr();
            cred.UserName = user.as_mut_ptr();
            cred.CredentialBlobSize = blob.len() as u32;
            cred.CredentialBlob = blob.as_mut_ptr();
            cred.Persist = CRED_PERSIST_LOCAL_MACHINE;
            // SAFETY: All pointers in `cred` remain valid for the duration of `CredWriteW`.
            let ok = unsafe { CredWriteW(&cred, 0) };
            for b in &mut blob {
                unsafe { std::ptr::write_volatile(b, 0) };
            }
            std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
            if ok == 0 {
                Err(format!(
                    "Windows Credential Manager write failed: {}",
                    std::io::Error::last_os_error()
                ))
            } else {
                Ok(())
            }
        }

        fn delete(&self, key: &str) -> Result<(), String> {
            let target = target_wide(key);
            // SAFETY: `target` is NUL-terminated UTF-16.
            unsafe {
                let _ = CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0);
            }
            Ok(())
        }

        fn location(&self) -> String {
            "Windows Credential Manager".to_string()
        }
    }
}

#[cfg(target_os = "linux")]
mod secret_service {
    //! A minimal Secret Service client: a `plain` session on the session bus, items in the default collection
    //! tagged `application=zendia` and `key=<key>`.

    use crate::download_prefs::SecretStore;
    use std::collections::HashMap;
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

    const BUS: &str = "org.freedesktop.secrets";
    const SERVICE_PATH: &str = "/org/freedesktop/secrets";
    const DEFAULT_COLLECTION: &str = "/org/freedesktop/secrets/aliases/default";

    type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

    pub struct SecretServiceStore {
        conn: Connection,
        session: OwnedObjectPath,
    }

    impl SecretServiceStore {
        /// Connects when the session bus has a running, unlocked Secret Service. A locked keychain would need an
        /// unlock prompt; Zendia uses its private file then rather than prompting from a background thread.
        pub fn connect() -> zbus::Result<Option<Self>> {
            let conn = crate::bounded::session_bus()?;
            let dbus = Proxy::new(
                &conn,
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
            )?;
            let has_owner: bool = dbus.call("NameHasOwner", &(BUS,))?;
            if !has_owner {
                return Ok(None);
            }
            let service = Proxy::new(&conn, BUS, SERVICE_PATH, "org.freedesktop.Secret.Service")?;
            let (_, session): (OwnedValue, OwnedObjectPath) =
                service.call("OpenSession", &("plain", Value::from("")))?;
            let collection = Proxy::new(&conn, BUS, DEFAULT_COLLECTION, "org.freedesktop.Secret.Collection")?;
            let locked: bool = collection.get_property("Locked")?;
            if locked {
                return Ok(None);
            }
            Ok(Some(Self { conn, session }))
        }

        /// What the item with `key` of the profile with keyring scope `scope` is marked with.
        fn attributes(scope: Option<String>, key: &str) -> HashMap<String, String> {
            let mut attrs = HashMap::from([
                ("application".to_string(), "zendia".to_string()),
                ("key".to_string(), key.to_string()),
            ]);
            attrs.extend(scope.map(|scope| ("profile".to_string(), scope)));
            attrs
        }

        fn active_scope() -> Option<String> {
            crate::profiles::active_profile().map(|active| active.keyring_scope())
        }

        fn find(&self, scope: Option<String>, key: &str) -> Option<OwnedObjectPath> {
            let service = Proxy::new(&self.conn, BUS, SERVICE_PATH, "org.freedesktop.Secret.Service").ok()?;
            let attrs = Self::attributes(scope, key);
            let (unlocked, _locked): (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) =
                service.call("SearchItems", &(attrs,)).ok()?;
            unlocked.into_iter().next()
        }

        /// The secret `key` of the profile with keyring scope `scope`.
        pub fn get_of(&self, scope: Option<String>, key: &str) -> Option<String> {
            let item = self.find(scope, key)?;
            let proxy = Proxy::new(&self.conn, BUS, item.as_str(), "org.freedesktop.Secret.Item").ok()?;
            let (_, _, value, _): Secret = proxy.call("GetSecret", &(&self.session,)).ok()?;
            String::from_utf8(value).ok()
        }
    }

    impl SecretStore for SecretServiceStore {
        fn get(&self, key: &str) -> Option<String> {
            self.get_of(Self::active_scope(), key)
        }

        fn set(&self, key: &str, label: &str, value: &str) -> Result<(), String> {
            let collection = Proxy::new(&self.conn, BUS, DEFAULT_COLLECTION, "org.freedesktop.Secret.Collection")
                .map_err(|e| e.to_string())?;
            let attrs = Self::attributes(Self::active_scope(), key);
            let mut props: HashMap<&str, Value> = HashMap::new();
            props.insert("org.freedesktop.Secret.Item.Label", Value::from(label));
            props.insert("org.freedesktop.Secret.Item.Attributes", Value::from(attrs));
            let secret: (&OwnedObjectPath, Vec<u8>, Vec<u8>, &str) = (
                &self.session,
                Vec::new(),
                value.as_bytes().to_vec(),
                "text/plain; charset=utf8",
            );
            let (_item, prompt): (OwnedObjectPath, OwnedObjectPath) = collection
                .call("CreateItem", &(props, secret, true))
                .map_err(|e| e.to_string())?;
            if prompt.as_str() != "/" {
                return Err("The keychain asked for confirmation; unlock it and try again".to_string());
            }
            Ok(())
        }

        fn delete(&self, key: &str) -> Result<(), String> {
            let Some(item) = self.find(Self::active_scope(), key) else {
                return Ok(());
            };
            let proxy =
                Proxy::new(&self.conn, BUS, item.as_str(), "org.freedesktop.Secret.Item").map_err(|e| e.to_string())?;
            let _prompt: OwnedObjectPath = proxy.call("Delete", &()).map_err(|e| e.to_string())?;
            Ok(())
        }

        fn location(&self) -> String {
            "the system keychain".to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_store_keeps_secrets_private() {
        let dir = std::env::temp_dir().join(format!("zendia-secrets-{}", std::process::id()));
        let path = dir.join("secrets.json");
        let store = FileSecretStore::new(path.clone());
        assert_eq!(store.get("a"), None);
        store.set("a", "label", "one").unwrap();
        store.set("b", "label", "two").unwrap();
        assert_eq!(store.get("a").as_deref(), Some("one"));
        store.delete("a").unwrap();
        assert_eq!(store.get("a"), None);
        assert_eq!(store.get("b").as_deref(), Some("two"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
