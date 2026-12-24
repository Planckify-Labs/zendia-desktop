/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Spell checking powered by Hunspell behind a single cross-platform backend trait.
//!
//! On Linux this dynamically loads the system `libhunspell` shared library (`libhunspell-1.7.so.0` /
//! `libhunspell.so`) through `libloading` so Zendia gets full Hunspell affix, compound, morphology, and
//! suggestion quality without a hard link-time dependency. macOS (`NSSpellChecker`) and Windows
//! (`ISpellChecker`) plug into the same [`SpellCheckBackend`] trait.
//!
//! Defaults match the old Zendia (Firefox 160): `layout.spellcheckDefault = 1` (enabled), personal dictionary
//! stored as UTF-8 line-per-word in `<profile>/persdict.dat`, multiple dictionaries active simultaneously, and up
//! to 5 spelling suggestions per misspelled word.

use crate::commands::{ArgumentSchema, ArgumentType, CommandDescriptor};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Default value of Firefox's `layout.spellcheckDefault` (`0` = off, `1` = multi-line / enabled, `2` = all fields).
pub const DEFAULT_SPELLCHECK_PREF: i32 = 1;

/// Maximum suggestions returned in context menus (matches Firefox's `spellchecker.max_suggestions`).
pub const MAX_SUGGESTIONS: usize = 5;

/// Personal dictionary file in the profile (same name and line-per-word UTF-8 format as Firefox).
pub const PERSONAL_DICT_FILE: &str = "persdict.dat";

/// A misspelled word span in UTF-16 code units, matching `Web::SpellingError`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpellingErrorSpan {
    pub offset: u32,
    pub length: u32,
}

/// One discovered Hunspell dictionary language.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SpellLanguageInfo {
    /// Normalized BCP-47 tag, e.g. `"en-US"`, `"es-ES"`.
    pub code: String,
    /// Human-readable display label, e.g. `"English (United States)"`.
    pub display_name: String,
    /// Path to the `.dic` file on disk (empty for synthetic/test dictionaries).
    #[serde(default)]
    pub dic_path: String,
}

/// Core-owned spell-checker state exposed in `BrowserModel` for Settings and context menus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpellCheckState {
    /// Whether spell checking is currently enabled (`layout.spellcheckDefault != 0`).
    pub enabled: bool,
    /// Whether the platform spell-check library (e.g. `libhunspell`) is loaded.
    pub engine_available: bool,
    /// Human-readable backend name (e.g. `"Hunspell 1.7.5"`).
    pub engine_name: String,
    /// All discovered dictionaries sorted by display name.
    pub available_languages: Vec<SpellLanguageInfo>,
    /// Currently enabled language codes (multiple languages may be active at once).
    pub active_languages: Vec<String>,
    /// User-learned words stored in `<profile>/persdict.dat`.
    pub personal_words: Vec<String>,
    /// User dictionary folder path (`<profile>/dictionaries`) shown as a hint when no dictionaries exist.
    pub user_dictionary_dir: Option<String>,
}

impl Default for SpellCheckState {
    fn default() -> Self {
        Self {
            enabled: DEFAULT_SPELLCHECK_PREF != 0,
            engine_available: false,
            engine_name: "Hunspell".to_string(),
            available_languages: Vec::new(),
            active_languages: Vec::new(),
            personal_words: Vec::new(),
            user_dictionary_dir: None,
        }
    }
}

/// Cross-platform spell-checker interface used by the browser core and Hub adapter.
pub trait SpellCheckBackend: Send + Sync {
    fn engine_available(&self) -> bool;
    fn engine_name(&self) -> String;
    fn available_languages(&self) -> Vec<SpellLanguageInfo>;
    fn active_languages(&self) -> Vec<String>;
    fn set_active_languages(&self, languages: Vec<String>);
    fn check_text(&self, document_tag: i64, text: &str) -> Vec<SpellingErrorSpan>;
    fn guesses(&self, document_tag: i64, word: &str) -> Vec<String>;
    fn ignore_word(&self, document_tag: i64, word: &str);
    fn learn_word(&self, word: &str);
    fn unlearn_word(&self, word: &str);
    fn personal_words(&self) -> Vec<String>;
    fn close_document(&self, document_tag: i64);
    fn refresh_dictionaries(&self);
    fn user_dictionary_dir(&self) -> Option<PathBuf>;
}

/// No-op backend for default `StubBackend::new()` unit tests when no dictionaries are configured.
#[derive(Default)]
pub struct NoopSpellCheckBackend {
    personal: Mutex<BTreeSet<String>>,
    active: Mutex<Vec<String>>,
}

impl SpellCheckBackend for NoopSpellCheckBackend {
    fn engine_available(&self) -> bool {
        false
    }
    fn engine_name(&self) -> String {
        "Hunspell".to_string()
    }
    fn available_languages(&self) -> Vec<SpellLanguageInfo> {
        Vec::new()
    }
    fn active_languages(&self) -> Vec<String> {
        self.active.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    fn set_active_languages(&self, languages: Vec<String>) {
        *self.active.lock().unwrap_or_else(|e| e.into_inner()) = languages;
    }
    fn check_text(&self, _document_tag: i64, _text: &str) -> Vec<SpellingErrorSpan> {
        Vec::new()
    }
    fn guesses(&self, _document_tag: i64, _word: &str) -> Vec<String> {
        Vec::new()
    }
    fn ignore_word(&self, _document_tag: i64, _word: &str) {}
    fn learn_word(&self, word: &str) {
        let trimmed = word.trim();
        if !trimmed.is_empty() {
            self.personal
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(trimmed.to_string());
        }
    }
    fn unlearn_word(&self, word: &str) {
        self.personal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(word.trim());
    }
    fn personal_words(&self) -> Vec<String> {
        self.personal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }
    fn close_document(&self, _document_tag: i64) {}
    fn refresh_dictionaries(&self) {}
    fn user_dictionary_dir(&self) -> Option<PathBuf> {
        None
    }
}

/// Returns the platform spell-check backend initialized for `profile_dir` and initial language preferences.
pub fn platform_spell_check_backend(
    profile_dir: Option<PathBuf>,
    initial_languages: Vec<String>,
) -> Arc<dyn SpellCheckBackend> {
    #[cfg(target_os = "windows")]
    {
        if let Some(win) = windows_spell::WindowsSpellCheckBackend::new(profile_dir.clone(), initial_languages.clone())
        {
            return Arc::new(win);
        }
    }
    Arc::new(HunspellBackend::new(profile_dir, initial_languages))
}

/// Normalizes a dictionary filename stem (e.g. `"en_US"`, `"en-us"`, `"fr_FR"`) into BCP-47 form (`"en-US"`).
pub fn normalize_language_code(raw: &str) -> String {
    let cleaned = raw.trim().replace('_', "-");
    let mut parts = cleaned.split('-').filter(|p| !p.is_empty());
    let Some(lang) = parts.next() else {
        return String::new();
    };
    let mut out = lang.to_ascii_lowercase();
    for part in parts {
        out.push('-');
        if part.len() == 2 {
            out.push_str(&part.to_ascii_uppercase());
        } else if part.len() == 4 {
            let mut chars = part.chars();
            if let Some(first) = chars.next() {
                out.push(first.to_ascii_uppercase());
                out.push_str(&chars.as_str().to_ascii_lowercase());
            }
        } else {
            out.push_str(part);
        }
    }
    out
}

/// Maps a BCP-47 language tag to a human-readable display name matching Firefox's Languages submenu.
pub fn display_name_for_language(code: &str) -> String {
    let normalized = normalize_language_code(code);
    match normalized.as_str() {
        "en-US" => "English (United States)".to_string(),
        "en-GB" => "English (United Kingdom)".to_string(),
        "en-CA" => "English (Canada)".to_string(),
        "en-AU" => "English (Australia)".to_string(),
        "en-NZ" => "English (New Zealand)".to_string(),
        "en-ZA" => "English (South Africa)".to_string(),
        "en" => "English".to_string(),
        "es-ES" => "Spanish (Spain)".to_string(),
        "es-MX" => "Spanish (Mexico)".to_string(),
        "es-AR" => "Spanish (Argentina)".to_string(),
        "es" => "Spanish".to_string(),
        "fr-FR" => "French (France)".to_string(),
        "fr-CA" => "French (Canada)".to_string(),
        "fr-BE" => "French (Belgium)".to_string(),
        "fr-CH" => "French (Switzerland)".to_string(),
        "fr" => "French".to_string(),
        "de-DE" => "German (Germany)".to_string(),
        "de-AT" => "German (Austria)".to_string(),
        "de-CH" => "German (Switzerland)".to_string(),
        "de" => "German".to_string(),
        "it-IT" => "Italian (Italy)".to_string(),
        "it" => "Italian".to_string(),
        "pt-BR" => "Portuguese (Brazil)".to_string(),
        "pt-PT" => "Portuguese (Portugal)".to_string(),
        "pt" => "Portuguese".to_string(),
        "nl-NL" => "Dutch (Netherlands)".to_string(),
        "nl-BE" => "Dutch (Belgium)".to_string(),
        "nl" => "Dutch".to_string(),
        "pl-PL" => "Polish (Poland)".to_string(),
        "pl" => "Polish".to_string(),
        "ru-RU" => "Russian (Russia)".to_string(),
        "ru" => "Russian".to_string(),
        "uk-UA" => "Ukrainian (Ukraine)".to_string(),
        "sv-SE" => "Swedish (Sweden)".to_string(),
        "nb-NO" => "Norwegian Bokmal (Norway)".to_string(),
        "nn-NO" => "Norwegian Nynorsk (Norway)".to_string(),
        "da-DK" => "Danish (Denmark)".to_string(),
        "fi-FI" => "Finnish (Finland)".to_string(),
        "cs-CZ" => "Czech (Czechia)".to_string(),
        "sk-SK" => "Slovak (Slovakia)".to_string(),
        "hu-HU" => "Hungarian (Hungary)".to_string(),
        "ro-RO" => "Romanian (Romania)".to_string(),
        "tr-TR" => "Turkish (Turkey)".to_string(),
        "el-GR" => "Greek (Greece)".to_string(),
        "he-IL" => "Hebrew (Israel)".to_string(),
        "ar" => "Arabic".to_string(),
        "ca-ES" => "Catalan (Spain)".to_string(),
        "vi-VN" => "Vietnamese (Vietnam)".to_string(),
        "id-ID" => "Indonesian (Indonesia)".to_string(),
        _ => normalized,
    }
}

/// Discovered `.dic`/`.aff` pair on disk.
#[derive(Clone, Debug)]
struct DiscoveredDictionary {
    info: SpellLanguageInfo,
    dic_path: PathBuf,
    aff_path: PathBuf,
}

/// Collects candidate directories containing Hunspell `.dic`/`.aff` pairs.
pub fn dictionary_search_dirs(profile_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(raw) = std::env::var_os("ZENDIA_DICTIONARIES_DIR") {
        for p in std::env::split_paths(&raw) {
            if !p.as_os_str().is_empty() {
                dirs.push(p);
            }
        }
    }
    if let Some(profile) = profile_dir {
        dirs.push(profile.join("dictionaries"));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        dirs.push(parent.join("dictionaries"));
    }
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(data_home).join("hunspell"));
    } else if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(home).join(".local/share/hunspell"));
    }
    if let Some(data_dirs) = std::env::var_os("XDG_DATA_DIRS").filter(|v| !v.is_empty()) {
        for base in std::env::split_paths(&data_dirs) {
            if !base.as_os_str().is_empty() {
                dirs.push(base.join("hunspell"));
                dirs.push(base.join("myspell/dicts"));
                dirs.push(base.join("myspell"));
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        dirs.push(PathBuf::from("/usr/share/hunspell"));
        dirs.push(PathBuf::from("/usr/share/myspell/dicts"));
        dirs.push(PathBuf::from("/usr/share/myspell"));
        dirs.push(PathBuf::from("/usr/local/share/hunspell"));
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            dirs.push(PathBuf::from(home).join("Library/Spelling"));
        }
        dirs.push(PathBuf::from("/Library/Spelling"));
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
            dirs.push(PathBuf::from(appdata).join("zendia").join("dictionaries"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            dirs.push(PathBuf::from(local).join("zendia").join("dictionaries"));
        }
    }
    dirs
}

fn scan_dictionaries(search_dirs: &[PathBuf]) -> Vec<DiscoveredDictionary> {
    let mut by_code: BTreeMap<String, DiscoveredDictionary> = BTreeMap::new();
    let mut seen_canonical: HashSet<PathBuf> = HashSet::new();

    for dir in search_dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("dic") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            // Skip hyphenation dictionaries (hyph_en_US.dic).
            if stem.starts_with("hyph_") || stem.starts_with("th_") {
                continue;
            }
            let aff_path = path.with_extension("aff");
            if !aff_path.is_file() {
                continue;
            }
            let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if !seen_canonical.insert(canonical) {
                continue;
            }
            let code = normalize_language_code(stem);
            if code.is_empty() || by_code.contains_key(&code) {
                continue;
            }
            let display_name = display_name_for_language(&code);
            by_code.insert(
                code.clone(),
                DiscoveredDictionary {
                    info: SpellLanguageInfo {
                        code,
                        display_name,
                        dic_path: path.to_string_lossy().into_owned(),
                    },
                    dic_path: path,
                    aff_path,
                },
            );
        }
    }

    let mut list: Vec<DiscoveredDictionary> = by_code.into_values().collect();
    list.sort_by(|a, b| a.info.display_name.cmp(&b.info.display_name));
    list
}

// =====================================================================================================================
// Dynamic libhunspell C ABI loader

type Hunhandle = c_void;
type FnCreate = unsafe extern "C" fn(*const c_char, *const c_char) -> *mut Hunhandle;
type FnDestroy = unsafe extern "C" fn(*mut Hunhandle);
type FnSpell = unsafe extern "C" fn(*mut Hunhandle, *const c_char) -> c_int;
type FnSuggest = unsafe extern "C" fn(*mut Hunhandle, *mut *mut *mut c_char, *const c_char) -> c_int;
type FnFreeList = unsafe extern "C" fn(*mut Hunhandle, *mut *mut *mut c_char, c_int);
type FnAdd = unsafe extern "C" fn(*mut Hunhandle, *const c_char) -> c_int;
type FnRemove = unsafe extern "C" fn(*mut Hunhandle, *const c_char) -> c_int;
type FnGetDicEncoding = unsafe extern "C" fn(*mut Hunhandle) -> *mut c_char;
type FnGetVersion = unsafe extern "C" fn() -> *const c_char;

struct HunspellApi {
    _library: libloading::Library,
    create: FnCreate,
    destroy: FnDestroy,
    spell: FnSpell,
    suggest: FnSuggest,
    free_list: FnFreeList,
    add: FnAdd,
    remove: FnRemove,
    get_dic_encoding: FnGetDicEncoding,
    version: String,
}

// SAFETY: Function pointers inside `HunspellApi` are immutable for the lifetime of the loaded library, and every
// mutable `Hunhandle` is owned inside a `Mutex`.
unsafe impl Send for HunspellApi {}
unsafe impl Sync for HunspellApi {}

fn hunspell_api() -> Option<&'static HunspellApi> {
    static API: OnceLock<Option<HunspellApi>> = OnceLock::new();
    API.get_or_init(|| {
        let candidates: &[&str] = if cfg!(target_os = "macos") {
            &["libhunspell-1.7.dylib", "libhunspell.dylib"]
        } else if cfg!(target_os = "windows") {
            &["libhunspell-1.7.dll", "hunspell.dll"]
        } else {
            &["libhunspell-1.7.so.0", "libhunspell-1.7.so", "libhunspell.so"]
        };
        for name in candidates {
            // SAFETY: Loading a well-known system shared library and looking up its documented C ABI symbols.
            let loaded = unsafe { libloading::Library::new(name) };
            let Ok(library) = loaded else {
                continue;
            };
            unsafe {
                let Ok(create) = library.get::<FnCreate>(b"Hunspell_create\0").map(|s| *s) else {
                    continue;
                };
                let Ok(destroy) = library.get::<FnDestroy>(b"Hunspell_destroy\0").map(|s| *s) else {
                    continue;
                };
                let Ok(spell) = library.get::<FnSpell>(b"Hunspell_spell\0").map(|s| *s) else {
                    continue;
                };
                let Ok(suggest) = library.get::<FnSuggest>(b"Hunspell_suggest\0").map(|s| *s) else {
                    continue;
                };
                let Ok(free_list) = library.get::<FnFreeList>(b"Hunspell_free_list\0").map(|s| *s) else {
                    continue;
                };
                let Ok(add) = library.get::<FnAdd>(b"Hunspell_add\0").map(|s| *s) else {
                    continue;
                };
                let Ok(remove) = library.get::<FnRemove>(b"Hunspell_remove\0").map(|s| *s) else {
                    continue;
                };
                let Ok(get_dic_encoding) = library
                    .get::<FnGetDicEncoding>(b"Hunspell_get_dic_encoding\0")
                    .map(|s| *s)
                else {
                    continue;
                };
                let version = library
                    .get::<FnGetVersion>(b"Hunspell_get_library_version\0")
                    .ok()
                    .and_then(|f| {
                        let ptr = (*f)();
                        (!ptr.is_null()).then(|| CStr::from_ptr(ptr).to_string_lossy().into_owned())
                    })
                    .unwrap_or_else(|| "1.7".to_string());

                return Some(HunspellApi {
                    _library: library,
                    create,
                    destroy,
                    spell,
                    suggest,
                    free_list,
                    add,
                    remove,
                    get_dic_encoding,
                    version,
                });
            }
        }
        None
    })
    .as_ref()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DicEncoding {
    Utf8,
    Latin1,
}

fn encode_for_dic(word: &str, encoding: DicEncoding) -> Option<CString> {
    match encoding {
        DicEncoding::Utf8 => CString::new(word).ok(),
        DicEncoding::Latin1 => {
            let mut bytes = Vec::with_capacity(word.len());
            for ch in word.chars() {
                if ch == '\0' {
                    return None;
                }
                let code = ch as u32;
                if code <= 0xFF {
                    bytes.push(code as u8);
                } else {
                    return None;
                }
            }
            CString::new(bytes).ok()
        }
    }
}

fn decode_from_dic(raw: &[u8], encoding: DicEncoding) -> String {
    match encoding {
        DicEncoding::Utf8 => String::from_utf8_lossy(raw).into_owned(),
        DicEncoding::Latin1 => raw.iter().map(|&b| char::from(b)).collect(),
    }
}

struct HunspellHandle {
    api: &'static HunspellApi,
    raw: *mut Hunhandle,
    encoding: DicEncoding,
}

// SAFETY: `HunspellHandle` is exclusively accessed while holding the backend's `Mutex`.
unsafe impl Send for HunspellHandle {}

impl HunspellHandle {
    fn open(aff_path: &Path, dic_path: &Path) -> Option<Self> {
        let api = hunspell_api()?;
        let aff = CString::new(aff_path.to_string_lossy().as_bytes()).ok()?;
        let dic = CString::new(dic_path.to_string_lossy().as_bytes()).ok()?;
        // SAFETY: Valid NUL-terminated paths passed to `Hunspell_create`.
        let raw = unsafe { (api.create)(aff.as_ptr(), dic.as_ptr()) };
        if raw.is_null() {
            return None;
        }
        // SAFETY: `raw` is non-null and owned by us.
        let enc_ptr = unsafe { (api.get_dic_encoding)(raw) };
        let enc_name = if enc_ptr.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(enc_ptr) }
                .to_string_lossy()
                .to_ascii_uppercase()
        };
        let encoding = if enc_name.contains("ISO8859-1") || enc_name.contains("ISO-8859-1") || enc_name == "LATIN1" {
            DicEncoding::Latin1
        } else {
            DicEncoding::Utf8
        };
        Some(Self { api, raw, encoding })
    }

    fn spell(&self, word: &str) -> bool {
        let Some(cword) = encode_for_dic(word, self.encoding) else {
            return false;
        };
        // SAFETY: Valid handle and NUL-terminated word.
        unsafe { (self.api.spell)(self.raw, cword.as_ptr()) != 0 }
    }

    fn suggest(&self, word: &str) -> Vec<String> {
        let Some(cword) = encode_for_dic(word, self.encoding) else {
            return Vec::new();
        };
        let mut list: *mut *mut c_char = std::ptr::null_mut();
        // SAFETY: `Hunspell_suggest` allocates `list` with `count` entries freed via `Hunspell_free_list`.
        let count = unsafe { (self.api.suggest)(self.raw, &mut list, cword.as_ptr()) };
        if count <= 0 || list.is_null() {
            return Vec::new();
        }
        let mut results = Vec::with_capacity(count as usize);
        unsafe {
            for idx in 0..(count as usize) {
                let item = *list.add(idx);
                if !item.is_null() {
                    let bytes = CStr::from_ptr(item).to_bytes();
                    results.push(decode_from_dic(bytes, self.encoding));
                }
            }
            (self.api.free_list)(self.raw, &mut list, count);
        }
        results
    }

    fn add(&self, word: &str) {
        if let Some(cword) = encode_for_dic(word, self.encoding) {
            unsafe {
                (self.api.add)(self.raw, cword.as_ptr());
            }
        }
    }

    fn remove(&self, word: &str) {
        if let Some(cword) = encode_for_dic(word, self.encoding) {
            unsafe {
                (self.api.remove)(self.raw, cword.as_ptr());
            }
        }
    }
}

impl Drop for HunspellHandle {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                (self.api.destroy)(self.raw);
            }
            self.raw = std::ptr::null_mut();
        }
    }
}

// =====================================================================================================================
// HunspellBackend

struct HunspellInner {
    search_dirs: Vec<PathBuf>,
    personal_dict_path: Option<PathBuf>,
    user_dict_dir: Option<PathBuf>,
    discovered: Vec<DiscoveredDictionary>,
    active_languages: Vec<String>,
    handles: HashMap<String, HunspellHandle>,
    personal_words: BTreeSet<String>,
    ignored_per_doc: HashMap<i64, HashSet<String>>,
}

impl HunspellInner {
    fn ensure_handles(&mut self) {
        let active: HashSet<&str> = self.active_languages.iter().map(String::as_str).collect();
        self.handles.retain(|code, _| active.contains(code.as_str()));

        let to_load: Vec<(String, PathBuf, PathBuf)> = self
            .active_languages
            .iter()
            .filter(|code| !self.handles.contains_key(*code))
            .filter_map(|code| {
                self.discovered
                    .iter()
                    .find(|d| d.info.code == *code)
                    .map(|d| (code.clone(), d.aff_path.clone(), d.dic_path.clone()))
            })
            .collect();

        for (code, aff, dic) in to_load {
            if let Some(handle) = HunspellHandle::open(&aff, &dic) {
                for word in &self.personal_words {
                    handle.add(word);
                }
                self.handles.insert(code, handle);
            }
        }
    }

    fn is_word_accepted(&self, document_tag: i64, word: &str) -> bool {
        if self.personal_words.contains(word) {
            return true;
        }
        if self
            .ignored_per_doc
            .get(&document_tag)
            .is_some_and(|set| set.contains(word))
        {
            return true;
        }
        if self.handles.is_empty() {
            // No loaded dictionary -> do not falsely underline every word.
            return true;
        }
        let normalized = word.replace('\u{2019}', "'");
        for code in &self.active_languages {
            if let Some(handle) = self.handles.get(code)
                && (handle.spell(word) || (normalized != word && handle.spell(&normalized)))
            {
                return true;
            }
        }
        false
    }

    fn save_personal_dict(&self) {
        let Some(path) = &self.personal_dict_path else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut content = String::new();
        for word in &self.personal_words {
            content.push_str(word);
            content.push('\n');
        }
        let tmp = path.with_extension("dat.tmp");
        if std::fs::write(&tmp, content.as_bytes()).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }

    fn pick_default_active(&mut self, requested: Vec<String>) {
        let available: HashSet<&str> = self.discovered.iter().map(|d| d.info.code.as_str()).collect();
        let mut chosen: Vec<String> = requested
            .into_iter()
            .map(|c| normalize_language_code(&c))
            .filter(|c| available.contains(c.as_str()))
            .collect();
        chosen.dedup();

        if chosen.is_empty() && !self.discovered.is_empty() {
            let sys_locale = std::env::var("LANG")
                .ok()
                .and_then(|l| l.split('.').next().map(normalize_language_code))
                .filter(|t| !t.is_empty() && t != "c" && t != "posix")
                .unwrap_or_else(|| "en-US".to_string());
            if let Some(exact) = self
                .discovered
                .iter()
                .find(|d| d.info.code.eq_ignore_ascii_case(&sys_locale))
            {
                chosen.push(exact.info.code.clone());
            } else if let Some(prefix) = sys_locale.split('-').next()
                && let Some(lang_match) = self.discovered.iter().find(|d| {
                    d.info
                        .code
                        .split('-')
                        .next()
                        .is_some_and(|p| p.eq_ignore_ascii_case(prefix))
                })
            {
                chosen.push(lang_match.info.code.clone());
            } else if let Some(en) = self.discovered.iter().find(|d| d.info.code.starts_with("en-")) {
                chosen.push(en.info.code.clone());
            } else {
                chosen.push(self.discovered[0].info.code.clone());
            }
        }
        self.active_languages = chosen;
    }
}

/// Real Hunspell-backed spell checker with multi-language support and profile personal dictionary (`persdict.dat`).
pub struct HunspellBackend {
    inner: Mutex<HunspellInner>,
}

impl HunspellBackend {
    pub fn new(profile_dir: Option<PathBuf>, initial_languages: Vec<String>) -> Self {
        let search_dirs = dictionary_search_dirs(profile_dir.as_deref());
        let personal_dict_path = profile_dir.as_ref().map(|d| d.join(PERSONAL_DICT_FILE));
        let user_dict_dir = profile_dir.map(|d| d.join("dictionaries"));
        Self::with_dirs(search_dirs, personal_dict_path, user_dict_dir, initial_languages)
    }

    pub fn with_dirs(
        search_dirs: Vec<PathBuf>,
        personal_dict_path: Option<PathBuf>,
        user_dict_dir: Option<PathBuf>,
        initial_languages: Vec<String>,
    ) -> Self {
        let personal_words = personal_dict_path
            .as_deref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|text| {
                text.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
                    .collect::<BTreeSet<_>>()
            })
            .unwrap_or_default();

        let discovered = scan_dictionaries(&search_dirs);
        let mut inner = HunspellInner {
            search_dirs,
            personal_dict_path,
            user_dict_dir,
            discovered,
            active_languages: Vec::new(),
            handles: HashMap::new(),
            personal_words,
            ignored_per_doc: HashMap::new(),
        };
        inner.pick_default_active(initial_languages);
        Self {
            inner: Mutex::new(inner),
        }
    }
}

impl SpellCheckBackend for HunspellBackend {
    fn engine_available(&self) -> bool {
        hunspell_api().is_some()
    }

    fn engine_name(&self) -> String {
        match hunspell_api() {
            Some(api) => format!("Hunspell {}", api.version),
            None => "Hunspell (library not found)".to_string(),
        }
    }

    fn available_languages(&self) -> Vec<SpellLanguageInfo> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .discovered
            .iter()
            .map(|d| d.info.clone())
            .collect()
    }

    fn active_languages(&self) -> Vec<String> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .active_languages
            .clone()
    }

    fn set_active_languages(&self, languages: Vec<String>) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let available: HashSet<&str> = inner.discovered.iter().map(|d| d.info.code.as_str()).collect();
        let mut next: Vec<String> = languages
            .into_iter()
            .map(|l| normalize_language_code(&l))
            .filter(|l| available.contains(l.as_str()))
            .collect();
        next.dedup();
        inner.active_languages = next;
        inner.ensure_handles();
    }

    fn check_text(&self, document_tag: i64, text: &str) -> Vec<SpellingErrorSpan> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.active_languages.is_empty() || hunspell_api().is_none() {
            return Vec::new();
        }
        inner.ensure_handles();
        if inner.handles.is_empty() {
            return Vec::new();
        }

        let mut errors = Vec::new();
        for token in tokenize_words(text) {
            if token.word.contains('-') {
                if inner.is_word_accepted(document_tag, token.word) {
                    continue;
                }
                // Check individual parts of a hyphenated compound so only the misspelled piece is underlined.
                let mut part_utf16_offset = token.utf16_offset;
                for part in token.word.split('-') {
                    let part_utf16_len = part.encode_utf16().count() as u32;
                    if part.chars().count() >= 2
                        && !should_skip_word(part)
                        && !inner.is_word_accepted(document_tag, part)
                    {
                        errors.push(SpellingErrorSpan {
                            offset: part_utf16_offset,
                            length: part_utf16_len,
                        });
                    }
                    part_utf16_offset += part_utf16_len + 1;
                }
            } else if !inner.is_word_accepted(document_tag, token.word) {
                errors.push(SpellingErrorSpan {
                    offset: token.utf16_offset,
                    length: token.utf16_length,
                });
            }
        }
        errors
    }

    fn guesses(&self, _document_tag: i64, word: &str) -> Vec<String> {
        let trimmed = word.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.ensure_handles();
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let normalized = trimmed.replace('\u{2019}', "'");
        for code in &inner.active_languages {
            if let Some(handle) = inner.handles.get(code) {
                for guess in handle.suggest(&normalized) {
                    if seen.insert(guess.clone()) {
                        out.push(guess);
                        if out.len() >= MAX_SUGGESTIONS {
                            return out;
                        }
                    }
                }
            }
        }
        out
    }

    fn ignore_word(&self, document_tag: i64, word: &str) {
        let trimmed = word.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .ignored_per_doc
            .entry(document_tag)
            .or_default()
            .insert(trimmed.to_string());
    }

    fn learn_word(&self, word: &str) {
        let trimmed = word.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.personal_words.insert(trimmed.to_string()) {
            for handle in inner.handles.values() {
                handle.add(trimmed);
            }
            inner.save_personal_dict();
        }
    }

    fn unlearn_word(&self, word: &str) {
        let trimmed = word.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.personal_words.remove(trimmed) {
            for handle in inner.handles.values() {
                handle.remove(trimmed);
            }
            inner.save_personal_dict();
        }
    }

    fn personal_words(&self) -> Vec<String> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .personal_words
            .iter()
            .cloned()
            .collect()
    }

    fn close_document(&self, document_tag: i64) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ignored_per_doc
            .remove(&document_tag);
    }

    fn refresh_dictionaries(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let previous = inner.active_languages.clone();
        inner.discovered = scan_dictionaries(&inner.search_dirs);
        inner.pick_default_active(previous);
        inner.handles.clear();
    }

    fn user_dictionary_dir(&self) -> Option<PathBuf> {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .user_dict_dir
            .clone()
    }
}

#[cfg(target_os = "windows")]
mod windows_spell {
    use super::*;
    use std::ffi::c_void;
    use std::sync::mpsc;
    use windows_sys::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows_sys::core::GUID;

    // CLSID_SpellCheckerFactory {7AB36653-1796-484B-BDFA-E74F1DB7C1DC}
    const CLSID_SPELL_CHECKER_FACTORY: GUID = GUID::from_u128(0x7AB36653_1796_484B_BDFA_E74F1DB7C1DC);
    // IID_ISpellCheckerFactory {8E018A9D-2415-4677-BF08-794EA61F94BB}
    const IID_ISPELL_CHECKER_FACTORY: GUID = GUID::from_u128(0x8E018A9D_2415_4677_BF08_794EA61F94BB);

    #[repr(C)]
    struct IUnknownVtbl {
        query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    #[repr(C)]
    struct IEnumStringVtbl {
        base: IUnknownVtbl,
        next: unsafe extern "system" fn(*mut c_void, u32, *mut *mut u16, *mut u32) -> i32,
    }

    #[repr(C)]
    struct IEnumSpellingErrorVtbl {
        base: IUnknownVtbl,
        next: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
    }

    #[repr(C)]
    struct ISpellCheckerFactoryVtbl {
        base: IUnknownVtbl,
        get_supported_languages: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
        is_supported: unsafe extern "system" fn(*mut c_void, *const u16, *mut i32) -> i32,
        create_spell_checker: unsafe extern "system" fn(*mut c_void, *const u16, *mut *mut c_void) -> i32,
    }

    #[repr(C)]
    struct ISpellCheckerVtbl {
        base: IUnknownVtbl,
        get_language_tag: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> i32,
        check: unsafe extern "system" fn(*mut c_void, *const u16, *mut *mut c_void) -> i32,
        suggest: unsafe extern "system" fn(*mut c_void, *const u16, *mut *mut c_void) -> i32,
        add: unsafe extern "system" fn(*mut c_void, *const u16) -> i32,
        ignore: unsafe extern "system" fn(*mut c_void, *const u16) -> i32,
    }

    unsafe fn release(ptr: *mut c_void) {
        if !ptr.is_null() {
            let vtbl = unsafe { *(ptr as *const *const IUnknownVtbl) };
            unsafe { ((*vtbl).release)(ptr) };
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn drain_enum_string(enum_ptr: *mut c_void, limit: usize) -> Vec<String> {
        let mut out = Vec::new();
        if enum_ptr.is_null() {
            return out;
        }
        let vtbl = unsafe { *(enum_ptr as *const *const IEnumStringVtbl) };
        while out.len() < limit {
            let mut raw: *mut u16 = std::ptr::null_mut();
            let mut fetched: u32 = 0;
            let hr = unsafe { ((*vtbl).next)(enum_ptr, 1, &mut raw, &mut fetched) };
            if hr != 0 || fetched == 0 || raw.is_null() {
                break;
            }
            let mut len = 0usize;
            while unsafe { *raw.add(len) } != 0 {
                len += 1;
            }
            let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(raw, len) });
            unsafe { CoTaskMemFree(raw.cast()) };
            if !s.is_empty() {
                out.push(s);
            }
        }
        out
    }

    enum SpellCmd {
        SetLanguages(Vec<String>),
        CheckWord(String, mpsc::Sender<bool>),
        Suggest(String, mpsc::Sender<Vec<String>>),
        AddWord(String),
        Refresh(mpsc::Sender<Vec<SpellLanguageInfo>>),
    }

    struct WinSpellState {
        personal_dict_path: Option<PathBuf>,
        user_dict_dir: Option<PathBuf>,
        available: Vec<SpellLanguageInfo>,
        active: Vec<String>,
        personal_words: BTreeSet<String>,
        ignored_per_doc: HashMap<i64, HashSet<String>>,
    }

    impl WinSpellState {
        fn save_personal_dict(&self) {
            let Some(path) = &self.personal_dict_path else {
                return;
            };
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let mut content = String::new();
            for word in &self.personal_words {
                content.push_str(word);
                content.push('\n');
            }
            let tmp = path.with_extension("dat.tmp");
            if std::fs::write(&tmp, content.as_bytes()).is_ok() {
                let _ = std::fs::rename(&tmp, path);
            }
        }
    }

    /// Native Windows Spell Checking API (`ISpellCheckerFactory` / `ISpellChecker`) backend.
    pub struct WindowsSpellCheckBackend {
        tx: mpsc::Sender<SpellCmd>,
        state: Mutex<WinSpellState>,
    }

    impl WindowsSpellCheckBackend {
        pub fn new(profile_dir: Option<PathBuf>, initial_languages: Vec<String>) -> Option<Self> {
            let personal_dict_path = profile_dir.as_ref().map(|d| d.join(PERSONAL_DICT_FILE));
            let user_dict_dir = profile_dir.map(|d| d.join("dictionaries"));
            let personal_words: BTreeSet<String> = personal_dict_path
                .as_deref()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .map(|text| {
                    text.lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();

            let (tx, rx) = mpsc::channel::<SpellCmd>();
            let (init_tx, init_rx) = mpsc::channel::<Option<Vec<SpellLanguageInfo>>>();
            let initial_personal: Vec<String> = personal_words.iter().cloned().collect();

            std::thread::Builder::new()
                .name("zendia-win-spell".into())
                .spawn(move || {
                    let hr_init = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
                    if hr_init < 0 {
                        let _ = init_tx.send(None);
                        return;
                    }
                    let mut factory: *mut c_void = std::ptr::null_mut();
                    let hr = unsafe {
                        CoCreateInstance(
                            &CLSID_SPELL_CHECKER_FACTORY,
                            std::ptr::null_mut(),
                            CLSCTX_INPROC_SERVER,
                            &IID_ISPELL_CHECKER_FACTORY,
                            &mut factory,
                        )
                    };
                    if hr < 0 || factory.is_null() {
                        let _ = init_tx.send(None);
                        unsafe { CoUninitialize() };
                        return;
                    }

                    let list_langs = |fac: *mut c_void| -> Vec<SpellLanguageInfo> {
                        let vtbl = unsafe { *(fac as *const *const ISpellCheckerFactoryVtbl) };
                        let mut enum_ptr: *mut c_void = std::ptr::null_mut();
                        if unsafe { ((*vtbl).get_supported_languages)(fac, &mut enum_ptr) } < 0 || enum_ptr.is_null() {
                            return Vec::new();
                        }
                        let raw_langs = unsafe { drain_enum_string(enum_ptr, 128) };
                        unsafe { release(enum_ptr) };
                        let mut seen = BTreeMap::new();
                        for raw in raw_langs {
                            let code = normalize_language_code(&raw);
                            if !code.is_empty() && !seen.contains_key(&code) {
                                let display_name = display_name_for_language(&code);
                                seen.insert(
                                    code.clone(),
                                    SpellLanguageInfo {
                                        code,
                                        display_name,
                                        dic_path: "Windows Spell Checking API".to_string(),
                                    },
                                );
                            }
                        }
                        let mut out: Vec<SpellLanguageInfo> = seen.into_values().collect();
                        out.sort_by(|a, b| a.display_name.cmp(&b.display_name));
                        out
                    };

                    let langs = list_langs(factory);
                    if langs.is_empty() {
                        unsafe {
                            release(factory);
                            CoUninitialize();
                        }
                        let _ = init_tx.send(None);
                        return;
                    }
                    let _ = init_tx.send(Some(langs));

                    let mut checkers: Vec<(String, *mut c_void)> = Vec::new();
                    let clear_checkers = |list: &mut Vec<(String, *mut c_void)>| {
                        for (_, ptr) in list.drain(..) {
                            unsafe { release(ptr) };
                        }
                    };

                    while let Ok(cmd) = rx.recv() {
                        match cmd {
                            SpellCmd::SetLanguages(langs) => {
                                clear_checkers(&mut checkers);
                                let vtbl = unsafe { *(factory as *const *const ISpellCheckerFactoryVtbl) };
                                for lang in langs {
                                    let wide = to_wide(&lang);
                                    let mut checker: *mut c_void = std::ptr::null_mut();
                                    if unsafe { ((*vtbl).create_spell_checker)(factory, wide.as_ptr(), &mut checker) }
                                        >= 0
                                        && !checker.is_null()
                                    {
                                        let cvtbl = unsafe { *(checker as *const *const ISpellCheckerVtbl) };
                                        for w in &initial_personal {
                                            let ww = to_wide(w);
                                            let _ = unsafe { ((*cvtbl).add)(checker, ww.as_ptr()) };
                                        }
                                        checkers.push((lang, checker));
                                    }
                                }
                            }
                            SpellCmd::CheckWord(word, reply) => {
                                if checkers.is_empty() {
                                    let _ = reply.send(true);
                                    continue;
                                }
                                let wide = to_wide(&word);
                                let mut ok = false;
                                for &(_, checker) in &checkers {
                                    let cvtbl = unsafe { *(checker as *const *const ISpellCheckerVtbl) };
                                    let mut err_enum: *mut c_void = std::ptr::null_mut();
                                    if unsafe { ((*cvtbl).check)(checker, wide.as_ptr(), &mut err_enum) } >= 0
                                        && !err_enum.is_null()
                                    {
                                        let evtbl = unsafe { *(err_enum as *const *const IEnumSpellingErrorVtbl) };
                                        let mut err_item: *mut c_void = std::ptr::null_mut();
                                        let hr_next = unsafe { ((*evtbl).next)(err_enum, &mut err_item) };
                                        if hr_next != 0 || err_item.is_null() {
                                            ok = true;
                                        } else {
                                            unsafe { release(err_item) };
                                        }
                                        unsafe { release(err_enum) };
                                        if ok {
                                            break;
                                        }
                                    }
                                }
                                let _ = reply.send(ok);
                            }
                            SpellCmd::Suggest(word, reply) => {
                                let wide = to_wide(&word);
                                let mut out = Vec::new();
                                let mut seen = HashSet::new();
                                for &(_, checker) in &checkers {
                                    let cvtbl = unsafe { *(checker as *const *const ISpellCheckerVtbl) };
                                    let mut sug_enum: *mut c_void = std::ptr::null_mut();
                                    if unsafe { ((*cvtbl).suggest)(checker, wide.as_ptr(), &mut sug_enum) } >= 0
                                        && !sug_enum.is_null()
                                    {
                                        let list = unsafe { drain_enum_string(sug_enum, MAX_SUGGESTIONS) };
                                        unsafe { release(sug_enum) };
                                        for item in list {
                                            if seen.insert(item.clone()) {
                                                out.push(item);
                                                if out.len() >= MAX_SUGGESTIONS {
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                    if out.len() >= MAX_SUGGESTIONS {
                                        break;
                                    }
                                }
                                let _ = reply.send(out);
                            }
                            SpellCmd::AddWord(word) => {
                                let wide = to_wide(&word);
                                for &(_, checker) in &checkers {
                                    let cvtbl = unsafe { *(checker as *const *const ISpellCheckerVtbl) };
                                    let _ = unsafe { ((*cvtbl).add)(checker, wide.as_ptr()) };
                                }
                            }
                            SpellCmd::Refresh(reply) => {
                                let _ = reply.send(list_langs(factory));
                            }
                        }
                    }

                    clear_checkers(&mut checkers);
                    unsafe {
                        release(factory);
                        CoUninitialize();
                    }
                })
                .ok()?;

            let available = init_rx.recv().ok()??;
            let avail_set: HashSet<&str> = available.iter().map(|l| l.code.as_str()).collect();
            let mut active: Vec<String> = initial_languages
                .into_iter()
                .map(|c| normalize_language_code(&c))
                .filter(|c| avail_set.contains(c.as_str()))
                .collect();
            active.dedup();
            if active.is_empty() {
                if let Some(en) = available.iter().find(|l| l.code.eq_ignore_ascii_case("en-US")) {
                    active.push(en.code.clone());
                } else if let Some(first) = available.first() {
                    active.push(first.code.clone());
                }
            }
            let _ = tx.send(SpellCmd::SetLanguages(active.clone()));

            Some(Self {
                tx,
                state: Mutex::new(WinSpellState {
                    personal_dict_path,
                    user_dict_dir,
                    available,
                    active,
                    personal_words,
                    ignored_per_doc: HashMap::new(),
                }),
            })
        }

        fn is_word_accepted(&self, document_tag: i64, word: &str) -> bool {
            {
                let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if state.personal_words.contains(word) {
                    return true;
                }
                if state
                    .ignored_per_doc
                    .get(&document_tag)
                    .is_some_and(|set| set.contains(word))
                {
                    return true;
                }
                if state.active.is_empty() {
                    return true;
                }
            }
            let (reply_tx, reply_rx) = mpsc::channel();
            if self
                .tx
                .send(SpellCmd::CheckWord(word.replace('\u{2019}', "'"), reply_tx))
                .is_err()
            {
                return true;
            }
            reply_rx.recv().unwrap_or(true)
        }
    }

    impl SpellCheckBackend for WindowsSpellCheckBackend {
        fn engine_available(&self) -> bool {
            true
        }

        fn engine_name(&self) -> String {
            "Windows Spell Checking API".to_string()
        }

        fn available_languages(&self) -> Vec<SpellLanguageInfo> {
            self.state.lock().unwrap_or_else(|e| e.into_inner()).available.clone()
        }

        fn active_languages(&self) -> Vec<String> {
            self.state.lock().unwrap_or_else(|e| e.into_inner()).active.clone()
        }

        fn set_active_languages(&self, languages: Vec<String>) {
            let next = {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let avail: HashSet<&str> = state.available.iter().map(|l| l.code.as_str()).collect();
                let mut next: Vec<String> = languages
                    .into_iter()
                    .map(|l| normalize_language_code(&l))
                    .filter(|l| avail.contains(l.as_str()))
                    .collect();
                next.dedup();
                state.active = next.clone();
                next
            };
            let _ = self.tx.send(SpellCmd::SetLanguages(next));
        }

        fn check_text(&self, document_tag: i64, text: &str) -> Vec<SpellingErrorSpan> {
            if self.state.lock().unwrap_or_else(|e| e.into_inner()).active.is_empty() {
                return Vec::new();
            }
            let mut errors = Vec::new();
            for token in tokenize_words(text) {
                if !self.is_word_accepted(document_tag, token.word) {
                    errors.push(SpellingErrorSpan {
                        offset: token.utf16_offset,
                        length: token.utf16_length,
                    });
                }
            }
            errors
        }

        fn guesses(&self, _document_tag: i64, word: &str) -> Vec<String> {
            let trimmed = word.trim();
            if trimmed.is_empty() {
                return Vec::new();
            }
            let (reply_tx, reply_rx) = mpsc::channel();
            if self
                .tx
                .send(SpellCmd::Suggest(trimmed.replace('\u{2019}', "'"), reply_tx))
                .is_err()
            {
                return Vec::new();
            }
            reply_rx.recv().unwrap_or_default()
        }

        fn ignore_word(&self, document_tag: i64, word: &str) {
            let trimmed = word.trim();
            if trimmed.is_empty() {
                return;
            }
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .ignored_per_doc
                .entry(document_tag)
                .or_default()
                .insert(trimmed.to_string());
        }

        fn learn_word(&self, word: &str) {
            let trimmed = word.trim();
            if trimmed.is_empty() {
                return;
            }
            let added = {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let inserted = state.personal_words.insert(trimmed.to_string());
                if inserted {
                    state.save_personal_dict();
                }
                inserted
            };
            if added {
                let _ = self.tx.send(SpellCmd::AddWord(trimmed.to_string()));
            }
        }

        fn unlearn_word(&self, word: &str) {
            let trimmed = word.trim();
            if trimmed.is_empty() {
                return;
            }
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.personal_words.remove(trimmed) {
                state.save_personal_dict();
            }
        }

        fn personal_words(&self) -> Vec<String> {
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .personal_words
                .iter()
                .cloned()
                .collect()
        }

        fn close_document(&self, document_tag: i64) {
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .ignored_per_doc
                .remove(&document_tag);
        }

        fn refresh_dictionaries(&self) {
            let (reply_tx, reply_rx) = mpsc::channel();
            if self.tx.send(SpellCmd::Refresh(reply_tx)).is_ok()
                && let Ok(langs) = reply_rx.recv()
            {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.available = langs;
            }
        }

        fn user_dictionary_dir(&self) -> Option<PathBuf> {
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .user_dict_dir
                .clone()
        }
    }
}

// =====================================================================================================================
// Word tokenizer with exact UTF-16 code unit spans

#[derive(Debug, PartialEq, Eq)]
struct WordToken<'a> {
    word: &'a str,
    utf16_offset: u32,
    utf16_length: u32,
}

fn is_word_interior_punct(ch: char) -> bool {
    matches!(ch, '\'' | '\u{2019}' | '-')
}

fn should_skip_word(word: &str) -> bool {
    if word.chars().count() < 2 {
        return true;
    }
    if word.chars().any(|c| c.is_ascii_digit()) {
        return true;
    }
    false
}

/// Splits `text` into checkable word tokens while skipping URLs, email addresses, and digit-containing words,
/// computing exact UTF-16 code unit offsets and lengths for `Web::SpellingError`.
fn tokenize_words(text: &str) -> Vec<WordToken<'_>> {
    let mut tokens = Vec::new();
    let mut byte_idx = 0usize;
    let mut utf16_pos = 0u32;

    // Walk whitespace-separated chunks first so URLs and email addresses are cleanly skipped intact.
    while byte_idx < text.len() {
        let rest = &text[byte_idx..];
        let mut chars = rest.char_indices();
        let Some((_, first)) = chars.next() else {
            break;
        };
        if first.is_whitespace() {
            byte_idx += first.len_utf8();
            utf16_pos += first.len_utf16() as u32;
            continue;
        }
        let chunk_end = rest
            .char_indices()
            .find(|(_, c)| c.is_whitespace())
            .map(|(i, _)| i)
            .unwrap_or(rest.len());
        let chunk = &rest[..chunk_end];
        let chunk_utf16_start = utf16_pos;
        let chunk_utf16_len = chunk.encode_utf16().count() as u32;
        byte_idx += chunk_end;
        utf16_pos += chunk_utf16_len;

        let lower = chunk.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("ftp://")
            || lower.starts_with("www.")
            || chunk.contains('@')
            || chunk.contains("://")
        {
            continue;
        }

        // Extract maximal runs of alphabetic + interior apostrophe/hyphen inside this non-URL chunk.
        let mut local_u16 = chunk_utf16_start;
        let mut in_word_start: Option<(usize, u32)> = None;
        let mut last_byte_end = 0usize;
        let mut last_u16_end = local_u16;

        for (i, ch) in chunk.char_indices() {
            let ch_u16 = ch.len_utf16() as u32;
            if ch.is_alphabetic() || ch.is_ascii_digit() || (in_word_start.is_some() && is_word_interior_punct(ch)) {
                if in_word_start.is_none() {
                    in_word_start = Some((i, local_u16));
                }
                last_byte_end = i + ch.len_utf8();
                last_u16_end = local_u16 + ch_u16;
            } else if let Some((start_b, start_u16)) = in_word_start.take() {
                push_trimmed_token(&mut tokens, &chunk[start_b..last_byte_end], start_u16);
                let _ = last_u16_end;
            }
            local_u16 += ch_u16;
        }
        if let Some((start_b, start_u16)) = in_word_start.take() {
            push_trimmed_token(&mut tokens, &chunk[start_b..last_byte_end], start_u16);
        }
    }

    tokens
}

fn push_trimmed_token<'a>(tokens: &mut Vec<WordToken<'a>>, raw: &'a str, mut utf16_offset: u32) {
    let mut trimmed = raw;
    while let Some(first) = trimmed.chars().next() {
        if is_word_interior_punct(first) {
            utf16_offset += first.len_utf16() as u32;
            trimmed = &trimmed[first.len_utf8()..];
        } else {
            break;
        }
    }
    while let Some(last) = trimmed.chars().next_back() {
        if is_word_interior_punct(last) {
            trimmed = &trimmed[..trimmed.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    if trimmed.is_empty() || should_skip_word(trimmed) {
        return;
    }
    let utf16_length = trimmed.encode_utf16().count() as u32;
    tokens.push(WordToken {
        word: trimmed,
        utf16_offset,
        utf16_length,
    });
}

/// Command descriptors registered for spell checking.
pub fn spellcheck_command_descriptors() -> Vec<CommandDescriptor> {
    vec![
        CommandDescriptor {
            name: "spellcheck.set_enabled".to_string(),
            title: "Toggle Spell Checking".to_string(),
            description: "Enable or disable checking spelling as you type (layout.spellcheckDefault).".to_string(),
            arguments: vec![ArgumentSchema::new(
                "enabled",
                ArgumentType::Bool,
                true,
                "True to check spelling as you type, false to disable.",
            )],
        },
        CommandDescriptor {
            name: "spellcheck.toggle_language".to_string(),
            title: "Toggle Spell Check Language".to_string(),
            description: "Enable or disable a spell-checking dictionary language.".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "language",
                    ArgumentType::String,
                    true,
                    "BCP-47 language tag such as en-US.",
                ),
                ArgumentSchema::new(
                    "enabled",
                    ArgumentType::Bool,
                    false,
                    "Explicit enabled state; toggles when omitted.",
                ),
            ],
        },
        CommandDescriptor {
            name: "spellcheck.learn".to_string(),
            title: "Add Word to Personal Dictionary".to_string(),
            description: "Add a word to the profile's personal spell-checking dictionary.".to_string(),
            arguments: vec![ArgumentSchema::new("word", ArgumentType::String, true, "Word to add.")],
        },
        CommandDescriptor {
            name: "spellcheck.unlearn".to_string(),
            title: "Remove Word from Personal Dictionary".to_string(),
            description: "Remove a word from the profile's personal spell-checking dictionary.".to_string(),
            arguments: vec![ArgumentSchema::new(
                "word",
                ArgumentType::String,
                true,
                "Word to remove.",
            )],
        },
        CommandDescriptor {
            name: "spellcheck.refresh_dictionaries".to_string(),
            title: "Refresh Spell Check Dictionaries".to_string(),
            description: "Rescan system and profile directories for Hunspell dictionaries.".to_string(),
            arguments: Vec::new(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_test_dic(dir: &Path, name: &str, words: &[&str]) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join(format!("{name}.aff")),
            "SET UTF-8\nTRY esianrtolcdugmphbyfvkwz'\n",
        )
        .unwrap();
        let mut dic = format!("{}\n", words.len());
        for w in words {
            dic.push_str(w);
            dic.push('\n');
        }
        std::fs::write(dir.join(format!("{name}.dic")), dic).unwrap();
    }

    #[test]
    fn tokenizer_tracks_utf16_offsets_across_emoji_and_skips_urls() {
        // '😀' takes 2 UTF-16 code units!
        let text = "😀 helo https://browsr.test user@browsr.test v10 browsr!";
        let tokens = tokenize_words(text);
        assert_eq!(tokens.len(), 2);
        assert_eq!(tokens[0].word, "helo");
        assert_eq!(tokens[0].utf16_offset, 3); // 2 (emoji) + 1 (space)
        assert_eq!(tokens[0].utf16_length, 4);
        assert_eq!(tokens[1].word, "browsr");
        let expected_off = text.split("browsr!").next().unwrap().encode_utf16().count() as u32;
        assert_eq!(tokens[1].utf16_offset, expected_off);
        assert_eq!(tokens[1].utf16_length, 6);
    }

    #[test]
    fn hunspell_checks_suggests_ignores_learns_and_switches_languages() {
        let dir = std::env::temp_dir().join(format!("zendia-spell-test-{}", crate::passwords::new_guid()));
        let dicts = dir.join("dictionaries");
        write_test_dic(&dicts, "en_US", &["hello", "world", "browser", "browsed", "spelling"]);
        write_test_dic(&dicts, "es_ES", &["hola", "mundo", "navegador"]);
        let persdict = dir.join(PERSONAL_DICT_FILE);

        let backend = HunspellBackend::with_dirs(
            vec![dicts.clone()],
            Some(persdict.clone()),
            Some(dicts.clone()),
            vec!["en-US".to_string()],
        );
        if !cfg!(target_os = "linux") && !backend.engine_available() {
            // Windows and macOS check spelling themselves, and rarely have the library.
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        assert!(backend.engine_available(), "system libhunspell should load on Linux");
        assert_eq!(backend.available_languages().len(), 2);
        assert_eq!(backend.active_languages(), vec!["en-US".to_string()]);

        // "hello" is valid; "browsr" and "hola" are flagged under en-US alone.
        let errs = backend.check_text(1, "hello browsr hola");
        assert_eq!(
            errs,
            vec![
                SpellingErrorSpan { offset: 6, length: 6 },
                SpellingErrorSpan { offset: 13, length: 4 },
            ]
        );

        // Suggestions for "browsr" include "browser".
        let guesses = backend.guesses(1, "browsr");
        assert!(
            guesses.iter().any(|g| g == "browser"),
            "expected `browser` in guesses, got {guesses:?}"
        );

        // Ignore is scoped to document_tag 1 only.
        backend.ignore_word(1, "browsr");
        assert_eq!(backend.check_text(1, "hello browsr"), Vec::<SpellingErrorSpan>::new());
        assert_eq!(
            backend.check_text(2, "hello browsr"),
            vec![SpellingErrorSpan { offset: 6, length: 6 }]
        );
        backend.close_document(1);
        assert_eq!(
            backend.check_text(1, "hello browsr"),
            vec![SpellingErrorSpan { offset: 6, length: 6 }]
        );

        // Learning persists to persdict.dat and applies across every document tag.
        backend.learn_word("Zendia");
        assert_eq!(backend.check_text(2, "Zendia"), Vec::<SpellingErrorSpan>::new());
        let reloaded = HunspellBackend::with_dirs(
            vec![dicts.clone()],
            Some(persdict.clone()),
            Some(dicts),
            vec!["en-US".to_string()],
        );
        assert_eq!(reloaded.personal_words(), vec!["Zendia".to_string()]);
        assert_eq!(reloaded.check_text(99, "Zendia"), Vec::<SpellingErrorSpan>::new());

        // Enabling es-ES alongside en-US accepts both English and Spanish words.
        reloaded.set_active_languages(vec!["en-US".to_string(), "es-ES".to_string()]);
        assert_eq!(
            reloaded.check_text(1, "hello hola mundo world"),
            Vec::<SpellingErrorSpan>::new()
        );

        // Unlearn removes from persdict.dat.
        reloaded.unlearn_word("Zendia");
        assert!(reloaded.personal_words().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
