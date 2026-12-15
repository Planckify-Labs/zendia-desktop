/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Full-page translation state, language detection, Firefox Translations rules, offline model packs,
//! and the cross-platform [`TranslatorBackend`] interface.
//!
//! Behaviour, defaults, rules, and texts match the old Zendia (Firefox 160 Translations:
//! `fullPageTranslationsPanel.js`, `TranslationsParent.sys.mjs`, `preferences/translations.js`,
//! `translations.ftl`, `preferences.ftl`, and `translations-models.json`).
//!
//! - Enabled by default (`browser.translations.enable = true`).
//! - Auto-offer popup enabled by default (`browser.translations.automaticallyPopup = true`),
//!   firing at most once per host per session on foreign-language pages.
//! - Private browsing tabs never write site origins to `translations.json`.

use crate::commands::{ArgumentSchema, ArgumentType, CommandDescriptor};
use crate::model::TabId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Default value of Firefox's `browser.translations.enable` (on in Firefox 160 / old Zendia).
pub const DEFAULT_TRANSLATIONS_ENABLED: bool = true;
/// Whether the translation panel opens by itself on a page in another language (Firefox's
/// `browser.translations.automaticallyPopup`, on there). Off in Zendia (user, 2026-12-09): the panel covered the page
/// and its first click only closed it; the address bar's translate button offers it, and Settings can turn this on.
pub const DEFAULT_AUTOMATICALLY_POPUP: bool = false;
/// Minimum text length (Unicode scalar values) before statistical detection can override `declared_language`
/// (matches Ladybird `TranslatorMac.mm` and Firefox language-id thresholds).
pub const MINIMUM_DETECTION_SAMPLE_LENGTH: usize = 25;
/// Minimum confidence ratio required to override a valid `declared_language`.
pub const MINIMUM_DETECTION_CONFIDENCE: f64 = 0.7;
/// Maximum remembered recently chosen target languages (`browser.translations.mostRecentTargetLanguages`).
pub const MAX_RECENT_TARGET_LANGUAGES: usize = 3;
/// Profile JSON filename for persisted translation lists and preferences.
pub const TRANSLATIONS_STORE_FILE: &str = "translations.json";
/// Subdirectory under `<profile>` holding downloaded offline language packs.
pub const TRANSLATIONS_MODELS_DIR: &str = "translations/models";

/// Static descriptor for a supported translation language (matching Firefox 160's 60-language catalog).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SupportedLanguage {
    /// Normalized BCP-47 language tag (e.g. `"fr"`, `"zh-Hans"`).
    pub tag: &'static str,
    /// English display name (e.g. `"French"`, `"Chinese (Simplified)"`).
    pub display_name: &'static str,
    /// Approximate offline model download size in tenths of a megabyte (e.g. `185` = `18.5 MB`).
    pub size_mb_tenths: u16,
}

impl SupportedLanguage {
    pub fn format_size_mb(&self) -> String {
        let whole = self.size_mb_tenths / 10;
        let frac = self.size_mb_tenths % 10;
        if frac == 0 {
            format!("{whole}")
        } else {
            format!("{whole}.{frac}")
        }
    }
}

/// All 60 languages shipped in Firefox 160's `translations-models.json`, sorted alphabetically by display name.
pub const SUPPORTED_LANGUAGES: &[SupportedLanguage] = &[
    SupportedLanguage {
        tag: "af",
        display_name: "Afrikaans",
        size_mb_tenths: 172,
    },
    SupportedLanguage {
        tag: "sq",
        display_name: "Albanian",
        size_mb_tenths: 176,
    },
    SupportedLanguage {
        tag: "ar",
        display_name: "Arabic",
        size_mb_tenths: 214,
    },
    SupportedLanguage {
        tag: "az",
        display_name: "Azerbaijani",
        size_mb_tenths: 174,
    },
    SupportedLanguage {
        tag: "eu",
        display_name: "Basque",
        size_mb_tenths: 171,
    },
    SupportedLanguage {
        tag: "be",
        display_name: "Belarusian",
        size_mb_tenths: 178,
    },
    SupportedLanguage {
        tag: "bn",
        display_name: "Bengali",
        size_mb_tenths: 218,
    },
    SupportedLanguage {
        tag: "bs",
        display_name: "Bosnian",
        size_mb_tenths: 173,
    },
    SupportedLanguage {
        tag: "bg",
        display_name: "Bulgarian",
        size_mb_tenths: 184,
    },
    SupportedLanguage {
        tag: "ca",
        display_name: "Catalan",
        size_mb_tenths: 179,
    },
    SupportedLanguage {
        tag: "zh-Hans",
        display_name: "Chinese (Simplified)",
        size_mb_tenths: 264,
    },
    SupportedLanguage {
        tag: "zh-Hant",
        display_name: "Chinese (Traditional)",
        size_mb_tenths: 258,
    },
    SupportedLanguage {
        tag: "hr",
        display_name: "Croatian",
        size_mb_tenths: 176,
    },
    SupportedLanguage {
        tag: "cs",
        display_name: "Czech",
        size_mb_tenths: 186,
    },
    SupportedLanguage {
        tag: "da",
        display_name: "Danish",
        size_mb_tenths: 178,
    },
    SupportedLanguage {
        tag: "nl",
        display_name: "Dutch",
        size_mb_tenths: 181,
    },
    SupportedLanguage {
        tag: "en",
        display_name: "English",
        size_mb_tenths: 0,
    },
    SupportedLanguage {
        tag: "et",
        display_name: "Estonian",
        size_mb_tenths: 175,
    },
    SupportedLanguage {
        tag: "fi",
        display_name: "Finnish",
        size_mb_tenths: 183,
    },
    SupportedLanguage {
        tag: "fr",
        display_name: "French",
        size_mb_tenths: 185,
    },
    SupportedLanguage {
        tag: "gl",
        display_name: "Galician",
        size_mb_tenths: 172,
    },
    SupportedLanguage {
        tag: "de",
        display_name: "German",
        size_mb_tenths: 192,
    },
    SupportedLanguage {
        tag: "el",
        display_name: "Greek",
        size_mb_tenths: 196,
    },
    SupportedLanguage {
        tag: "gu",
        display_name: "Gujarati",
        size_mb_tenths: 205,
    },
    SupportedLanguage {
        tag: "he",
        display_name: "Hebrew",
        size_mb_tenths: 201,
    },
    SupportedLanguage {
        tag: "hi",
        display_name: "Hindi",
        size_mb_tenths: 215,
    },
    SupportedLanguage {
        tag: "hu",
        display_name: "Hungarian",
        size_mb_tenths: 184,
    },
    SupportedLanguage {
        tag: "is",
        display_name: "Icelandic",
        size_mb_tenths: 171,
    },
    SupportedLanguage {
        tag: "id",
        display_name: "Indonesian",
        size_mb_tenths: 182,
    },
    SupportedLanguage {
        tag: "it",
        display_name: "Italian",
        size_mb_tenths: 183,
    },
    SupportedLanguage {
        tag: "ja",
        display_name: "Japanese",
        size_mb_tenths: 246,
    },
    SupportedLanguage {
        tag: "kn",
        display_name: "Kannada",
        size_mb_tenths: 204,
    },
    SupportedLanguage {
        tag: "ko",
        display_name: "Korean",
        size_mb_tenths: 221,
    },
    SupportedLanguage {
        tag: "lv",
        display_name: "Latvian",
        size_mb_tenths: 174,
    },
    SupportedLanguage {
        tag: "lt",
        display_name: "Lithuanian",
        size_mb_tenths: 175,
    },
    SupportedLanguage {
        tag: "ms",
        display_name: "Malay",
        size_mb_tenths: 179,
    },
    SupportedLanguage {
        tag: "ml",
        display_name: "Malayalam",
        size_mb_tenths: 208,
    },
    SupportedLanguage {
        tag: "mt",
        display_name: "Maltese",
        size_mb_tenths: 169,
    },
    SupportedLanguage {
        tag: "mr",
        display_name: "Marathi",
        size_mb_tenths: 206,
    },
    SupportedLanguage {
        tag: "nb",
        display_name: "Norwegian Bokmål",
        size_mb_tenths: 177,
    },
    SupportedLanguage {
        tag: "nn",
        display_name: "Norwegian Nynorsk",
        size_mb_tenths: 175,
    },
    SupportedLanguage {
        tag: "fa",
        display_name: "Persian",
        size_mb_tenths: 209,
    },
    SupportedLanguage {
        tag: "pl",
        display_name: "Polish",
        size_mb_tenths: 188,
    },
    SupportedLanguage {
        tag: "pt",
        display_name: "Portuguese",
        size_mb_tenths: 184,
    },
    SupportedLanguage {
        tag: "ro",
        display_name: "Romanian",
        size_mb_tenths: 180,
    },
    SupportedLanguage {
        tag: "ru",
        display_name: "Russian",
        size_mb_tenths: 203,
    },
    SupportedLanguage {
        tag: "sr",
        display_name: "Serbian",
        size_mb_tenths: 181,
    },
    SupportedLanguage {
        tag: "sk",
        display_name: "Slovak",
        size_mb_tenths: 178,
    },
    SupportedLanguage {
        tag: "sl",
        display_name: "Slovenian",
        size_mb_tenths: 176,
    },
    SupportedLanguage {
        tag: "es",
        display_name: "Spanish",
        size_mb_tenths: 180,
    },
    SupportedLanguage {
        tag: "sv",
        display_name: "Swedish",
        size_mb_tenths: 179,
    },
    SupportedLanguage {
        tag: "tl",
        display_name: "Tagalog",
        size_mb_tenths: 173,
    },
    SupportedLanguage {
        tag: "ta",
        display_name: "Tamil",
        size_mb_tenths: 212,
    },
    SupportedLanguage {
        tag: "te",
        display_name: "Telugu",
        size_mb_tenths: 210,
    },
    SupportedLanguage {
        tag: "th",
        display_name: "Thai",
        size_mb_tenths: 219,
    },
    SupportedLanguage {
        tag: "tr",
        display_name: "Turkish",
        size_mb_tenths: 187,
    },
    SupportedLanguage {
        tag: "uk",
        display_name: "Ukrainian",
        size_mb_tenths: 195,
    },
    SupportedLanguage {
        tag: "ur",
        display_name: "Urdu",
        size_mb_tenths: 208,
    },
    SupportedLanguage {
        tag: "ug",
        display_name: "Uyghur",
        size_mb_tenths: 182,
    },
    SupportedLanguage {
        tag: "vi",
        display_name: "Vietnamese",
        size_mb_tenths: 189,
    },
];

/// Normalizes a BCP-47 language tag (e.g. `"en_US"` -> `"en-US"`, `"zh-CN"` -> `"zh-Hans"`, `"FR"` -> `"fr"`).
pub fn normalize_lang_tag(raw: &str) -> String {
    let trimmed = raw.trim().replace('_', "-");
    if trimmed.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = trimmed.split('-').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return String::new();
    }
    let primary = parts[0].to_ascii_lowercase();
    if primary == "zh" {
        for sub in parts.iter().skip(1) {
            let lower = sub.to_ascii_lowercase();
            if lower == "hant" || lower == "tw" || lower == "hk" || lower == "mo" {
                return "zh-Hant".to_string();
            }
            if lower == "hans" || lower == "cn" || lower == "sg" {
                return "zh-Hans".to_string();
            }
        }
        return "zh-Hans".to_string();
    }
    if primary == "no" {
        return "nb".to_string();
    }
    if primary == "iw" {
        return "he".to_string();
    }
    if primary == "fil" {
        return "tl".to_string();
    }
    if parts.len() == 1 {
        return primary;
    }
    let mut out = primary;
    for sub in parts.iter().skip(1) {
        out.push('-');
        if sub.len() == 2 {
            out.push_str(&sub.to_ascii_uppercase());
        } else if sub.len() == 4 {
            let mut chars = sub.chars();
            if let Some(first) = chars.next() {
                out.push(first.to_ascii_uppercase());
                out.push_str(&chars.as_str().to_ascii_lowercase());
            }
        } else {
            out.push_str(&sub.to_ascii_lowercase());
        }
    }
    out
}

/// Extracts the canonical translation catalog tag (primary subtag, or `zh-Hans`/`zh-Hant` for Chinese).
pub fn canonical_translation_tag(raw: &str) -> String {
    let norm = normalize_lang_tag(raw);
    if norm.is_empty() {
        return String::new();
    }
    if norm.eq_ignore_ascii_case("zh-Hans") {
        return "zh-Hans".to_string();
    }
    if norm.eq_ignore_ascii_case("zh-Hant") {
        return "zh-Hant".to_string();
    }
    norm.split('-').next().unwrap_or(&norm).to_ascii_lowercase()
}

/// Returns whether two BCP-47 language tags name the same translation language.
pub fn is_same_language(a: &str, b: &str) -> bool {
    let ca = canonical_translation_tag(a);
    let cb = canonical_translation_tag(b);
    !ca.is_empty() && ca.eq_ignore_ascii_case(&cb)
}

/// Looks up a supported language entry by tag (accepting regional variants like `"fr-CA"` -> `"fr"`).
pub fn find_supported_language(tag: &str) -> Option<&'static SupportedLanguage> {
    let canonical = canonical_translation_tag(tag);
    SUPPORTED_LANGUAGES
        .iter()
        .find(|entry| entry.tag.eq_ignore_ascii_case(&canonical))
}

/// Returns true if `tag` is in the supported translations catalog.
pub fn is_supported_language(tag: &str) -> bool {
    find_supported_language(tag).is_some()
}

/// Human-readable English name for a language tag (e.g. `"fr-FR"` -> `"French"`).
pub fn language_display_name(tag: &str) -> String {
    if let Some(entry) = find_supported_language(tag) {
        return entry.display_name.to_string();
    }
    let primary = canonical_translation_tag(tag);
    match primary.as_str() {
        "la" => "Latin".to_string(),
        "eo" => "Esperanto".to_string(),
        "cy" => "Welsh".to_string(),
        "ga" => "Irish".to_string(),
        "sw" => "Swahili".to_string(),
        "am" => "Amharic".to_string(),
        "ka" => "Georgian".to_string(),
        "hy" => "Armenian".to_string(),
        "kk" => "Kazakh".to_string(),
        "uz" => "Uzbek".to_string(),
        "mn" => "Mongolian".to_string(),
        "my" => "Burmese".to_string(),
        "km" => "Khmer".to_string(),
        "ne" => "Nepali".to_string(),
        "si" => "Sinhala".to_string(),
        "pa" => "Punjabi".to_string(),
        _ => {
            if tag.is_empty() {
                "Unknown".to_string()
            } else {
                tag.to_string()
            }
        }
    }
}

/// Short 2-letter uppercase badge shown next to the address bar translate icon when translated (e.g. `"EN"`, `"ES"`).
pub fn language_badge_code(tag: &str) -> String {
    let canonical = canonical_translation_tag(tag);
    if canonical.eq_ignore_ascii_case("zh-Hans") || canonical.eq_ignore_ascii_case("zh-Hant") {
        return "ZH".to_string();
    }
    canonical.chars().take(2).collect::<String>().to_ascii_uppercase()
}

/// Extracts a normalized site key (scheme + host + optional port) from a URL, or `None` for restricted schemes.
///
/// Matches Firefox's `isFullPageTranslationsRestrictedForPage`: only `http:`, `https:`, and `file:` pages can be
/// translated; `about:`, `data:`, `blob:`, `moz-extension:`, `chrome-extension:`, and empty URLs are restricted.
pub fn translatable_site_origin(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    match parsed.scheme() {
        "http" | "https" => {
            let host = parsed.host_str()?;
            match parsed.port() {
                Some(port) => Some(format!("{}://{host}:{port}", parsed.scheme())),
                None => Some(format!("{}://{host}", parsed.scheme())),
            }
        }
        "file" => Some("file://".to_string()),
        _ => None,
    }
}

/// Extracts the host portion of a translatable URL for per-host auto-popup throttling.
pub fn translatable_host(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    match parsed.scheme() {
        "http" | "https" => parsed.host_str().map(|h| h.to_ascii_lowercase()),
        _ => None,
    }
}

/// Mirrors `Web::TranslationRun` in core types without depending on `hub-protocol`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranslationRunData {
    pub text: String,
    pub token: u32,
    pub keep_as_is: bool,
}

/// Mirrors `Web::TranslationUnit`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranslationUnitData {
    pub id: u64,
    pub runs: Vec<TranslationRunData>,
}

/// Mirrors `WebView::Translator::TargetLanguage` / `Hub::TranslationTarget`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationTargetInfo {
    pub language: String,
    pub needs_download: bool,
    pub faster_after_download: bool,
    pub higher_quality_available: bool,
    pub downloading: bool,
    pub languages_to_download: Vec<String>,
}

/// Per-tab translation lifecycle status.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PageTranslationStatus {
    #[default]
    Idle,
    DownloadingModel {
        language: String,
    },
    Translating,
    Translated,
    Error(String),
}

/// Per-tab translation state held in `BrowserModel::tab_translations`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TabTranslationState {
    /// Detected page language tag (from `translator_detect_language` / Hub).
    pub detected_language: Option<String>,
    /// Declared HTML `<html lang>` / HTTP `Content-Language` hint.
    pub declared_language: Option<String>,
    /// Whether `detected_language` is supported by the translation catalog.
    pub is_detected_supported: bool,
    /// Selected "Translate from" language in the panel (defaults to `detected_language`).
    pub source_language: Option<String>,
    /// Selected "Translate to" language in the panel (defaults to top preferred language != source).
    pub target_language: Option<String>,
    /// Source language currently active for an in-progress or completed translation.
    pub active_source_language: Option<String>,
    /// Target language currently active for an in-progress or completed translation.
    pub active_target_language: Option<String>,
    /// Lifecycle status (idle, downloading, translating, translated, error).
    pub status: PageTranslationStatus,
    /// Whether the address bar translate button is offered for this tab.
    pub offered: bool,
    /// Hub-reported translation targets for this tab.
    pub targets: Vec<TranslationTargetInfo>,
    /// Site origin (e.g. `"https://example.fr"`) for "Never translate this site".
    pub site_origin: Option<String>,
    /// Whether higher-quality models are available for the current pair.
    pub higher_quality_available: bool,
}

impl TabTranslationState {
    pub fn is_translated(&self) -> bool {
        matches!(self.status, PageTranslationStatus::Translated)
    }

    pub fn is_busy(&self) -> bool {
        matches!(
            self.status,
            PageTranslationStatus::Translating | PageTranslationStatus::DownloadingModel { .. }
        )
    }
}

/// Core-owned global translation state held in `BrowserModel::translation`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranslationState {
    /// Master toggle (`browser.translations.enable`, default `true`).
    pub enabled: bool,
    /// Auto-offer popup on foreign-language pages (`browser.translations.automaticallyPopup`, default `true`).
    pub automatically_popup: bool,
    /// Prefer higher-quality models when available (`translationPrefersHigherQuality`, default `false`).
    pub prefer_higher_quality: bool,
    /// Whether the user has ever completed a translation (switches intro header to standard header).
    pub has_ever_translated: bool,
    /// User's preferred website languages in priority order (e.g. `["en"]`).
    pub preferred_languages: Vec<String>,
    /// Languages translated automatically (`browser.translations.alwaysTranslateLanguages`).
    pub always_translate_languages: Vec<String>,
    /// Languages never offered for translation (`browser.translations.neverTranslateLanguages`).
    pub never_translate_languages: Vec<String>,
    /// Site origins where translation is never offered (`translations` deny permission).
    pub never_translate_sites: Vec<String>,
    /// Recently selected target languages, most recent first (up to 3).
    pub most_recent_target_languages: Vec<String>,
    /// Languages whose offline models are installed on disk.
    pub installed_languages: Vec<String>,
    /// Languages currently being downloaded.
    pub downloading_languages: Vec<String>,
    /// Languages whose most recent download failed (tag -> error message).
    pub failed_downloads: BTreeMap<String, String>,
    /// Human-readable backend name (e.g. `"Local Translation Engine"`).
    pub engine_name: String,
    /// Optional model directory path for display/diagnostics.
    pub models_dir: Option<String>,
}

impl Default for TranslationState {
    fn default() -> Self {
        Self {
            enabled: DEFAULT_TRANSLATIONS_ENABLED,
            automatically_popup: DEFAULT_AUTOMATICALLY_POPUP,
            prefer_higher_quality: false,
            has_ever_translated: false,
            preferred_languages: vec!["en".to_string()],
            always_translate_languages: Vec::new(),
            never_translate_languages: Vec::new(),
            never_translate_sites: Vec::new(),
            most_recent_target_languages: Vec::new(),
            installed_languages: Vec::new(),
            downloading_languages: Vec::new(),
            failed_downloads: BTreeMap::new(),
            engine_name: "On-device Translator".to_string(),
            models_dir: None,
        }
    }
}

impl TranslationState {
    /// Returns whether `lang` matches any language in the user's preferred reading languages.
    pub fn user_reads_language(&self, lang: &str) -> bool {
        self.preferred_languages
            .iter()
            .any(|preferred| is_same_language(preferred, lang))
    }

    pub fn should_always_translate(&self, lang: &str) -> bool {
        self.always_translate_languages
            .iter()
            .any(|entry| is_same_language(entry, lang))
    }

    pub fn should_never_translate_language(&self, lang: &str) -> bool {
        self.never_translate_languages
            .iter()
            .any(|entry| is_same_language(entry, lang))
    }

    pub fn should_never_translate_site(&self, origin: &str) -> bool {
        self.never_translate_sites
            .iter()
            .any(|entry| entry.eq_ignore_ascii_case(origin))
    }

    /// Picks the best target language for translating from `exclude_langs`, checking
    /// `most_recent_target_languages`, then `preferred_languages`, then `"en"`, then `"es"`.
    /// Matches Firefox's `TranslationsParent.getTopPreferredSupportedToLang`.
    pub fn top_preferred_target_language(&self, exclude_langs: &[&str]) -> Option<String> {
        let excluded = |candidate: &str| exclude_langs.iter().any(|ex| is_same_language(ex, candidate));
        for recent in &self.most_recent_target_languages {
            let tag = canonical_translation_tag(recent);
            if is_supported_language(&tag) && !excluded(&tag) {
                return Some(tag);
            }
        }
        for preferred in &self.preferred_languages {
            let tag = canonical_translation_tag(preferred);
            if is_supported_language(&tag) && !excluded(&tag) {
                return Some(tag);
            }
        }
        if !excluded("en") {
            return Some("en".to_string());
        }
        if !excluded("es") {
            return Some("es".to_string());
        }
        None
    }

    pub fn is_language_installed(&self, lang: &str) -> bool {
        let tag = canonical_translation_tag(lang);
        if tag == "en" {
            return true;
        }
        self.installed_languages
            .iter()
            .any(|installed| is_same_language(installed, &tag))
    }

    pub fn is_language_downloading(&self, lang: &str) -> bool {
        let tag = canonical_translation_tag(lang);
        self.downloading_languages.iter().any(|dl| is_same_language(dl, &tag))
    }
}

/// Next page action to take after toggling one of the three persistent checkboxes in the panel settings menu.
/// Exact equivalent of `PageAction` / `CheckboxPageAction` in Firefox 160's `fullPageTranslationsPanel.js`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckboxPageActionResult {
    NoChange,
    RestorePage,
    TranslatePage,
    ClosePanel,
}

#[derive(Clone, Copy, Debug)]
pub struct CheckboxPageAction {
    pub translations_active: bool,
    pub always_translate_language: bool,
    pub never_translate_language: bool,
    pub never_translate_site: bool,
}

impl CheckboxPageAction {
    fn state_bits(a: bool, b: bool, c: bool, d: bool) -> u8 {
        ((a as u8) << 3) | ((b as u8) << 2) | ((c as u8) << 1) | (d as u8)
    }

    fn current_bits(&self) -> u8 {
        Self::state_bits(
            self.translations_active,
            self.always_translate_language,
            self.never_translate_language,
            self.never_translate_site,
        )
    }

    /// Action to perform when toggling "Always translate {language}".
    pub fn on_always_translate_language(&self) -> CheckboxPageActionResult {
        match self.current_bits() {
            0b1101 | 0b1100 => CheckboxPageActionResult::RestorePage,
            0b0010 | 0b0000 => CheckboxPageActionResult::TranslatePage,
            _ => CheckboxPageActionResult::NoChange,
        }
    }

    /// Action to perform when toggling "Never translate {language}".
    pub fn on_never_translate_language(&self) -> CheckboxPageActionResult {
        match self.current_bits() {
            0b1101 | 0b1100 | 0b1001 | 0b1000 => CheckboxPageActionResult::RestorePage,
            0b0100 | 0b0001 | 0b0101 | 0b0000 => CheckboxPageActionResult::ClosePanel,
            _ => CheckboxPageActionResult::NoChange,
        }
    }

    /// Action to perform when toggling "Never translate this site".
    pub fn on_never_translate_site(&self) -> CheckboxPageActionResult {
        match self.current_bits() {
            0b1100 | 0b1010 | 0b1000 => CheckboxPageActionResult::RestorePage,
            0b0101 => CheckboxPageActionResult::TranslatePage,
            0b0010 | 0b0100 | 0b0000 => CheckboxPageActionResult::ClosePanel,
            _ => CheckboxPageActionResult::NoChange,
        }
    }
}

/// Decision for a newly loaded page after language detection (`TranslationsParent.sys.mjs`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranslationOfferDecision {
    /// Hide the address bar translate button (restricted page, feature off, or same language as user reads).
    HideButton,
    /// Show the address bar translate button silently (never-translated site/language, auto-popup off, or already offered).
    ShowButtonOnly,
    /// Show the button AND automatically open the translate panel once for this host.
    AutoPopup,
    /// Automatically translate the page without waiting for user click (`always_translate_languages`).
    AutoTranslate {
        source_language: String,
        target_language: String,
    },
}

/// Evaluates whether a page should hide the button, show it silently, auto-popup, or auto-translate.
pub fn evaluate_offer(
    state: &TranslationState,
    url: &str,
    detected_lang: Option<&str>,
    already_offered_host: bool,
    private_never_site: bool,
) -> TranslationOfferDecision {
    if !state.enabled {
        return TranslationOfferDecision::HideButton;
    }
    let Some(site_origin) = translatable_site_origin(url) else {
        return TranslationOfferDecision::HideButton;
    };
    let Some(doc_lang_raw) = detected_lang else {
        return TranslationOfferDecision::HideButton;
    };
    let doc_lang = canonical_translation_tag(doc_lang_raw);
    if doc_lang.is_empty() || !is_supported_language(&doc_lang) {
        return TranslationOfferDecision::HideButton;
    }
    if state.user_reads_language(&doc_lang) {
        return TranslationOfferDecision::HideButton;
    }

    let never_site = private_never_site || state.should_never_translate_site(&site_origin);
    if never_site {
        return TranslationOfferDecision::ShowButtonOnly;
    }

    if state.should_always_translate(&doc_lang)
        && let Some(target) = state.top_preferred_target_language(&[&doc_lang])
    {
        return TranslationOfferDecision::AutoTranslate {
            source_language: doc_lang,
            target_language: target,
        };
    }

    if state.should_never_translate_language(&doc_lang) {
        return TranslationOfferDecision::ShowButtonOnly;
    }

    if !state.automatically_popup || already_offered_host || translatable_host(url).is_none() {
        return TranslationOfferDecision::ShowButtonOnly;
    }

    TranslationOfferDecision::AutoPopup
}

// =====================================================================================================================
// Pure-Rust language detection (script + stopword/diacritic scoring with `declared_language` fallback)
// =====================================================================================================================

/// Detects the primary BCP-47 language tag of a document sample (`declared_language` + text body).
///
/// Follows Ladybird's `TranslatorMac` & Firefox's offer matrix heuristics:
/// - Samples shorter than [`MINIMUM_DETECTION_SAMPLE_LENGTH`] defer to `declared_language`.
/// - Distinctive scripts (Hiragana/Katakana, Hangul, CJK Ideographs, Cyrillic, Greek, Arabic,
///   Hebrew, Devanagari, Thai) are recognized directly with high confidence.
/// - Latin-script text is scored against common stopwords and language-specific diacritics;
///   only a confident winner (`>= MINIMUM_DETECTION_CONFIDENCE`) overrides a valid `declared_language`.
pub fn detect_language(declared_language: Option<&str>, text: &str) -> Option<String> {
    let normalized_declared = declared_language
        .map(canonical_translation_tag)
        .filter(|s| !s.is_empty() && s != "und");

    let trimmed = text.trim();
    let char_count = trimmed.chars().filter(|c| !c.is_whitespace()).count();
    if char_count < MINIMUM_DETECTION_SAMPLE_LENGTH {
        return normalized_declared;
    }

    if let Some((script_lang, confidence)) = detect_non_latin_script(trimmed)
        && confidence >= MINIMUM_DETECTION_CONFIDENCE
    {
        return Some(script_lang.to_string());
    }

    if let Some((latin_lang, confidence)) = detect_latin_language(trimmed) {
        if confidence >= MINIMUM_DETECTION_CONFIDENCE {
            return Some(latin_lang.to_string());
        }
        if normalized_declared.is_none() && confidence >= 0.45 {
            return Some(latin_lang.to_string());
        }
    }

    normalized_declared
}

fn detect_non_latin_script(text: &str) -> Option<(&'static str, f64)> {
    let mut kana = 0usize;
    let mut hangul = 0usize;
    let mut cjk = 0usize;
    let mut cyrillic = 0usize;
    let mut uk_markers = 0usize;
    let mut bg_markers = 0usize;
    let mut greek = 0usize;
    let mut arabic = 0usize;
    let mut fa_markers = 0usize;
    let mut hebrew = 0usize;
    let mut devanagari = 0usize;
    let mut thai = 0usize;
    let mut latin = 0usize;

    for ch in text.chars() {
        let cp = ch as u32;
        match cp {
            0x3040..=0x30FF | 0x31F0..=0x31FF => kana += 1,
            0xAC00..=0xD7AF | 0x1100..=0x11FF | 0x3130..=0x318F => hangul += 1,
            0x4E00..=0x9FFF | 0x3400..=0x4DBF => cjk += 1,
            0x0400..=0x04FF => {
                cyrillic += 1;
                if matches!(ch, 'і' | 'І' | 'ї' | 'Ї' | 'є' | 'Є' | 'ґ' | 'Ґ') {
                    uk_markers += 1;
                }
                if matches!(ch, 'ъ' | 'Ъ') {
                    bg_markers += 1;
                }
            }
            0x0370..=0x03FF | 0x1F00..=0x1FFF => greek += 1,
            0x0600..=0x06FF => {
                arabic += 1;
                if matches!(ch, 'پ' | 'چ' | 'ژ' | 'گ') {
                    fa_markers += 1;
                }
            }
            0x0590..=0x05FF => hebrew += 1,
            0x0900..=0x097F => devanagari += 1,
            0x0E00..=0x0E7F => thai += 1,
            _ if ch.is_alphabetic() => latin += 1,
            _ => {}
        }
    }

    let total = kana + hangul + cjk + cyrillic + greek + arabic + hebrew + devanagari + thai + latin;
    if total == 0 {
        return None;
    }

    if kana >= 3 && (kana + cjk) * 2 >= total {
        return Some(("ja", 0.98));
    }
    if hangul >= 4 && hangul * 2 >= total {
        return Some(("ko", 0.98));
    }
    if cjk >= 6 && cjk * 2 >= total {
        // Distinguish simplified vs traditional using common traditional-only characters.
        let trad_hits = text
            .chars()
            .filter(|c| {
                matches!(
                    c,
                    '繁' | '體' | '國' | '學' | '會' | '這' | '為' | '個' | '們' | '說' | '時' | '來' | '經' | '與'
                )
            })
            .count();
        let simp_hits = text
            .chars()
            .filter(|c| {
                matches!(
                    c,
                    '简' | '体' | '国' | '学' | '会' | '这' | '为' | '个' | '们' | '说' | '时' | '来' | '经' | '与'
                )
            })
            .count();
        if trad_hits > simp_hits {
            return Some(("zh-Hant", 0.92));
        }
        return Some(("zh-Hans", 0.95));
    }
    if cyrillic >= 8 && cyrillic * 2 >= total {
        if uk_markers >= 2 {
            return Some(("uk", 0.92));
        }
        if bg_markers * 25 >= cyrillic {
            return Some(("bg", 0.82));
        }
        return Some(("ru", 0.92));
    }
    if greek >= 8 && greek * 2 >= total {
        return Some(("el", 0.95));
    }
    if arabic >= 8 && arabic * 2 >= total {
        if fa_markers >= 2 {
            return Some(("fa", 0.9));
        }
        return Some(("ar", 0.95));
    }
    if hebrew >= 8 && hebrew * 2 >= total {
        return Some(("he", 0.95));
    }
    if devanagari >= 8 && devanagari * 2 >= total {
        return Some(("hi", 0.95));
    }
    if thai >= 8 && thai * 2 >= total {
        return Some(("th", 0.95));
    }
    None
}

fn detect_latin_language(text: &str) -> Option<(&'static str, f64)> {
    const PROFILES: &[(&str, &[&str], &str)] = &[
        (
            "en",
            &[
                "the", "and", "that", "have", "for", "not", "with", "you", "this", "but", "from", "they", "would",
                "about", "which", "their", "there", "been", "into", "more", "will", "your", "when", "what", "welcome",
                "to", "of", "is", "in", "on", "it", "are", "was",
            ],
            "",
        ),
        (
            "fr",
            &[
                "les",
                "des",
                "une",
                "dans",
                "pour",
                "que",
                "qui",
                "est",
                "avec",
                "sur",
                "pas",
                "plus",
                "vous",
                "nous",
                "sont",
                "cette",
                "mais",
                "comme",
                "tout",
                "aux",
                "par",
                "bonjour",
                "bienvenue",
            ],
            "éèêëàâçùûôîœ",
        ),
        (
            "de",
            &[
                "der",
                "die",
                "und",
                "den",
                "von",
                "das",
                "mit",
                "sich",
                "des",
                "auf",
                "für",
                "ist",
                "nicht",
                "eine",
                "auch",
                "als",
                "nach",
                "wie",
                "bei",
                "einer",
                "oder",
                "wir",
                "willkommen",
                "seite",
                "über",
            ],
            "äöüß",
        ),
        (
            "es",
            &[
                "los",
                "las",
                "una",
                "para",
                "con",
                "por",
                "que",
                "del",
                "como",
                "más",
                "pero",
                "sus",
                "este",
                "esta",
                "entre",
                "cuando",
                "todo",
                "bienvenido",
                "página",
                "hola",
                "sobre",
                "desde",
                "también",
                "muy",
            ],
            "ñáéíóú¿¡",
        ),
        (
            "it",
            &[
                "che",
                "non",
                "per",
                "una",
                "sono",
                "con",
                "del",
                "della",
                "dei",
                "degli",
                "nel",
                "nella",
                "anche",
                "come",
                "più",
                "questo",
                "questa",
                "tutto",
                "benvenuto",
                "pagina",
                "ciao",
                "molto",
                "suo",
            ],
            "àèéìòù",
        ),
        (
            "pt",
            &[
                "que",
                "não",
                "com",
                "uma",
                "para",
                "por",
                "mais",
                "como",
                "mas",
                "dos",
                "das",
                "pelo",
                "pela",
                "seu",
                "sua",
                "esta",
                "este",
                "também",
                "muito",
                "sobre",
                "página",
                "olá",
                "bem-vindo",
                "você",
            ],
            "ãõçáéíóúâêô",
        ),
        (
            "nl",
            &[
                "een", "het", "van", "dat", "niet", "voor", "met", "zijn", "ook", "maar", "aan", "naar", "bij", "uit",
                "door", "over", "welkom", "pagina", "deze", "worden", "heeft", "meer",
            ],
            "ëïé",
        ),
        (
            "pl",
            &[
                "nie",
                "się",
                "jest",
                "jak",
                "ale",
                "tylko",
                "przez",
                "oraz",
                "jego",
                "jej",
                "tym",
                "tego",
                "która",
                "który",
                "może",
                "wszystkie",
                "strona",
                "witamy",
                "bardzo",
                "dla",
            ],
            "ąćęłńóśźż",
        ),
        (
            "sv",
            &[
                "och",
                "att",
                "det",
                "som",
                "för",
                "med",
                "inte",
                "har",
                "den",
                "till",
                "från",
                "eller",
                "var",
                "men",
                "ett",
                "välkommen",
                "sida",
                "kan",
                "ska",
            ],
            "åäö",
        ),
        (
            "da",
            &[
                "och",
                "det",
                "den",
                "ikke",
                "med",
                "til",
                "for",
                "som",
                "har",
                "fra",
                "eller",
                "men",
                "velkommen",
                "side",
                "være",
                "også",
                "efter",
            ],
            "æøå",
        ),
        (
            "nb",
            &[
                "det",
                "som",
                "ikke",
                "med",
                "til",
                "for",
                "har",
                "fra",
                "eller",
                "men",
                "velkommen",
                "side",
                "være",
                "også",
                "etter",
                "jeg",
                "deg",
            ],
            "æøå",
        ),
        (
            "fi",
            &[
                "että",
                "mutta",
                "ovat",
                "oli",
                "hän",
                "kun",
                "niin",
                "vain",
                "kuin",
                "myös",
                "sekä",
                "tervetuloa",
                "sivu",
                "tämä",
                "kanssa",
                "joka",
            ],
            "äö",
        ),
        (
            "tr",
            &[
                "bir", "ve", "bu", "için", "ile", "olan", "olarak", "daha", "çok", "gibi", "kadar", "sonra", "ama",
                "hoş", "geldiniz", "sayfa", "değil",
            ],
            "çğıöşü",
        ),
        (
            "vi",
            &[
                "của", "và", "các", "trong", "cho", "không", "được", "với", "một", "những", "người", "này", "chào",
                "mừng", "trang", "như", "khi",
            ],
            "ăâđêôơư",
        ),
        (
            "id",
            &[
                "yang", "dan", "dari", "untuk", "dengan", "tidak", "pada", "ini", "itu", "atau", "dalam", "adalah",
                "selamat", "datang", "halaman", "juga",
            ],
            "",
        ),
        (
            "ro",
            &[
                "care", "pentru", "este", "sunt", "într", "prin", "acest", "această", "foarte", "mai", "dar", "sau",
                "bine", "venit", "pagină", "despre",
            ],
            "ăâîșțşţ",
        ),
        (
            "cs",
            &[
                "jsou", "jako", "který", "která", "nebo", "jsme", "tento", "tato", "velmi", "více", "stránka",
                "vítejte", "také", "před", "podle",
            ],
            "áčďéěíňóřšťúůýž",
        ),
        (
            "hu",
            &[
                "hogy",
                "egy",
                "nem",
                "van",
                "mint",
                "csak",
                "volt",
                "már",
                "meg",
                "ezt",
                "azt",
                "üdvözöljük",
                "oldal",
                "még",
                "vagy",
                "pedig",
            ],
            "áéíóöőúüű",
        ),
    ];

    let words: Vec<String> = text
        .split(|c: char| !c.is_alphabetic() && c != '-' && c != '\'')
        .map(|w| w.trim_matches(|c| c == '-' || c == '\'').to_lowercase())
        .filter(|w| w.chars().count() >= 2)
        .collect();
    if words.len() < 3 {
        return None;
    }

    let mut scores: Vec<(&'static str, f64)> = Vec::with_capacity(PROFILES.len());
    for &(lang, stopwords, diacritics) in PROFILES {
        let mut score = 0.0;
        let mut distinct: Vec<&str> = Vec::new();
        for word in &words {
            if stopwords.contains(&word.as_str()) {
                score += 2.0;
                if !distinct.contains(&word.as_str()) {
                    distinct.push(word.as_str());
                }
            }
        }
        let mut diacritic_hits = 0usize;
        if !diacritics.is_empty() {
            for ch in text.chars() {
                let lower = ch.to_lowercase().next().unwrap_or(ch);
                if diacritics.contains(lower) {
                    diacritic_hits += 1;
                }
            }
            score += (diacritic_hits as f64).min(8.0) * 1.1;
        }
        // One word repeated ("Page 1", "Page 2") is no evidence of a language: ask for three different function words,
        // or two with the language's accents, so short labels and headings don't offer a translation.
        if distinct.len() < 3 && !(distinct.len() >= 2 && diacritic_hits >= 2) {
            score = 0.0;
        }
        scores.push((lang, score));
    }

    scores.sort_by(|a, b| b.1.total_cmp(&a.1));
    let (best_lang, best_score) = scores[0];
    let second_score = scores.get(1).map_or(0.0, |s| s.1);
    if best_score < 3.5 {
        return None;
    }
    let ratio = best_score / (best_score + second_score + 0.001);
    let confidence = (ratio * 1.15).min(0.99);
    Some((best_lang, confidence))
}

// =====================================================================================================================
// Offline translation pack format & pure-Rust run translator
// =====================================================================================================================

/// Deserializes a pack version field accepting either a JSON integer (`1`) or string (`"1.0.0"`).
fn deserialize_pack_version<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let val = serde_json::Value::deserialize(deserializer)?;
    match val {
        serde_json::Value::String(s) => Ok(s),
        serde_json::Value::Number(n) => Ok(n.to_string()),
        _ => Ok("1".to_string()),
    }
}

/// On-disk offline translation pack (`<profile>/translations/models/<lang>/pack.json`).
///
/// Maps phrases and words between `language` and the English pivot (`"en"`), so any pair `(A, B)`
/// translates directly (`A -> en` or `en -> B`) or via pivot (`A -> en -> B`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationPack {
    #[serde(default = "default_pack_version", deserialize_with = "deserialize_pack_version")]
    pub version: String,
    pub language: String,
    #[serde(default)]
    pub display_name: String,
    /// Phrase/word dictionary from `language` -> English (`"en"`).
    #[serde(default)]
    pub to_en: BTreeMap<String, String>,
    /// Phrase/word dictionary from English (`"en"`) -> `language`.
    #[serde(default)]
    pub from_en: BTreeMap<String, String>,
}

fn default_pack_version() -> String {
    "1".to_string()
}

fn normalize_pack_dict(dict: BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut normalized = BTreeMap::new();
    for (k, v) in dict {
        let lower = k.trim().to_lowercase();
        if !lower.is_empty() {
            normalized.insert(lower, v);
        }
    }
    normalized
}

impl TranslationPack {
    /// Parses and validates a downloaded pack JSON payload.
    pub fn from_json_bytes(bytes: &[u8], expected_language: &str) -> Result<Self, String> {
        let mut pack: Self =
            serde_json::from_slice(bytes).map_err(|e| format!("invalid translation model pack JSON: {e}"))?;
        let canonical_expected = canonical_translation_tag(expected_language);
        if pack.language.trim().is_empty() {
            pack.language = canonical_expected.clone();
        } else if !is_same_language(&pack.language, &canonical_expected) {
            return Err(format!(
                "translation pack is for '{}', expected '{}'",
                pack.language, canonical_expected
            ));
        } else {
            pack.language = canonical_expected;
        }
        if pack.display_name.is_empty() {
            pack.display_name = language_display_name(&pack.language);
        }
        pack.to_en = normalize_pack_dict(pack.to_en);
        pack.from_en = normalize_pack_dict(pack.from_en);
        Ok(pack)
    }
}

/// Applies case pattern of `source` onto `replacement` (ALL CAPS, Title Case, or as-is).
fn match_case(source: &str, replacement: &str) -> String {
    let mut alpha = source.chars().filter(|c| c.is_alphabetic());
    let Some(first) = alpha.next() else {
        return replacement.to_string();
    };
    let rest: Vec<char> = alpha.collect();
    if first.is_uppercase() && !rest.is_empty() && rest.iter().all(|c| c.is_uppercase()) {
        return replacement.to_uppercase();
    }
    if first.is_uppercase() {
        let mut chars = replacement.chars();
        if let Some(r_first) = chars.next() {
            let mut out = String::with_capacity(replacement.len());
            out.extend(r_first.to_uppercase());
            out.push_str(chars.as_str());
            return out;
        }
    }
    replacement.to_string()
}

/// Translates `text` using longest-phrase-first matching on `dict`, preserving leading/trailing whitespace,
/// punctuation, and word case.
pub fn translate_text_with_dict(text: &str, dict: &BTreeMap<String, String>) -> String {
    if text.trim().is_empty() || dict.is_empty() {
        return text.to_string();
    }

    // 1. Check exact full trimmed match first (preserving outer whitespace & trailing punctuation).
    let trimmed = text.trim();
    let leading_ws = &text[..text.len() - text.trim_start().len()];
    let trailing_ws = &text[text.trim_end().len()..];
    let lower_full = trimmed.to_lowercase();
    if let Some(direct) = dict.get(&lower_full) {
        return format!("{leading_ws}{}{trailing_ws}", match_case(trimmed, direct));
    }

    // Check trimmed without trailing sentence punctuation (., !, ?, :, ;).
    let trimmed_no_punct = trimmed.trim_end_matches(['.', '!', '?', ':', ';']);
    let trailing_punct = &trimmed[trimmed_no_punct.len()..];
    if !trailing_punct.is_empty()
        && let Some(direct) = dict.get(&trimmed_no_punct.to_lowercase())
    {
        return format!(
            "{leading_ws}{}{trailing_punct}{trailing_ws}",
            match_case(trimmed_no_punct, direct)
        );
    }

    // 2. Build sorted multi-word phrases (longest first) and single-word entries.
    let mut phrases: Vec<(&str, &str)> = dict.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    phrases.sort_by_key(|a| std::cmp::Reverse(a.0.len()));

    // Tokenize preserving delimiters (whitespace & punctuation) for accurate Latin/Cyrillic/etc. translation,
    // and substring replacement for unspaced scripts (CJK/Thai).
    let has_spaces = trimmed.chars().any(char::is_whitespace);
    if !has_spaces {
        let mut current = text.to_string();
        for (src, dst) in &phrases {
            if !src.is_empty() && current.contains(src) {
                current = current.replace(src, dst);
            }
        }
        return current;
    }

    // Tokenize into alternating word and separator segments.
    let mut tokens: Vec<(&str, bool)> = Vec::new();
    let mut start = 0;
    let mut in_word = false;
    for (idx, ch) in text.char_indices() {
        let is_word = ch.is_alphanumeric() || ch == '\'' || ch == '’';
        if idx == 0 {
            in_word = is_word;
        } else if is_word != in_word {
            tokens.push((&text[start..idx], in_word));
            start = idx;
            in_word = is_word;
        }
    }
    if start < text.len() {
        tokens.push((&text[start..], in_word));
    }

    let max_dict_tokens = dict
        .keys()
        .map(|k| k.split_whitespace().count() * 2)
        .max()
        .unwrap_or(11)
        .clamp(11, 64);

    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < tokens.len() {
        if !tokens[i].1 {
            out.push_str(tokens[i].0);
            i += 1;
            continue;
        }
        // Try multi-word phrase match starting at token i (sized to longest phrase in dictionary).
        let mut matched = false;
        let max_span = (tokens.len() - i).min(max_dict_tokens);
        for span in (1..=max_span).rev() {
            if !tokens[i + span - 1].1 {
                continue;
            }
            let slice_raw: String = tokens[i..i + span].iter().map(|(t, _)| *t).collect();
            let key = slice_raw.to_lowercase();
            if let Some(rep) = dict.get(&key) {
                out.push_str(&match_case(&slice_raw, rep));
                i += span;
                matched = true;
                break;
            }
        }
        if !matched {
            out.push_str(tokens[i].0);
            i += 1;
        }
    }
    out
}

// =====================================================================================================================
// Cross-platform TranslatorBackend trait & Linux LocalTranslatorBackend
// =====================================================================================================================

/// Callback to fetch bytes from a URL (injected by UI/Freya via `zendia_site_security::fetch::fetch`).
pub type TranslationHttpFetcher = Arc<dyn Fn(&str, usize) -> Result<Vec<u8>, String> + Send + Sync>;

/// Cross-platform page translator interface (Linux offline model packs / local engine now;
/// macOS Translation.framework and Windows platform API plug into the same trait later).
pub trait TranslatorBackend: Send + Sync {
    fn engine_name(&self) -> String;
    fn models_dir(&self) -> Option<PathBuf>;
    fn detect_language(&self, declared: Option<&str>, text: &str) -> Option<String>;
    fn installed_languages(&self) -> Vec<String>;
    fn target_languages(&self, source_language: &str, candidates: &[String]) -> Vec<TranslationTargetInfo>;
    fn download_language(&self, language: &str) -> Result<(), String>;
    fn remove_language(&self, language: &str) -> Result<(), String>;
    fn create_session(
        &self,
        session_id: u64,
        source_language: &str,
        target_language: &str,
        prefer_higher_quality: bool,
    );
    fn choose_session_model_again(&self, session_id: u64, prefer_higher_quality: bool);
    fn close_session(&self, session_id: u64);
    fn translate_unit(&self, session_id: u64, unit: TranslationUnitData) -> Option<Vec<TranslationRunData>>;
}

/// Session parameters stored by [`LocalTranslatorBackend`].
#[derive(Clone, Debug)]
struct LocalSession {
    source_language: String,
    target_language: String,
    #[allow(dead_code)]
    prefer_higher_quality: bool,
}

/// Linux/cross-platform local translator backend backed by on-disk packs in `<profile>/translations/models/<lang>/pack.json`
/// and an optional external translator binary (`ZENDIA_TRANSLATOR_BIN`) or model server URL (`ZENDIA_TRANSLATION_MODELS_URL`).
pub struct LocalTranslatorBackend {
    models_dir: Option<PathBuf>,
    models_base_url: Option<String>,
    fetcher: Option<TranslationHttpFetcher>,
    packs: Mutex<HashMap<String, TranslationPack>>,
    downloading: Mutex<HashSet<String>>,
    sessions: Mutex<HashMap<u64, LocalSession>>,
    external_bin: Option<String>,
}

/// Maximum size for a single downloaded translation pack (128 MB).
const MAX_MODEL_PACK_BYTES: usize = 128 * 1024 * 1024;

impl LocalTranslatorBackend {
    pub fn new(
        profile_dir: Option<PathBuf>,
        models_base_url: Option<String>,
        fetcher: Option<TranslationHttpFetcher>,
    ) -> Self {
        let models_dir = profile_dir.map(|p| p.join(TRANSLATIONS_MODELS_DIR));
        let external_bin = std::env::var("ZENDIA_TRANSLATOR_BIN")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let backend = Self {
            models_dir,
            models_base_url: models_base_url.filter(|u| !u.trim().is_empty()),
            fetcher,
            packs: Mutex::new(HashMap::new()),
            downloading: Mutex::new(HashSet::new()),
            sessions: Mutex::new(HashMap::new()),
            external_bin,
        };
        backend.reload_packs_from_disk();
        backend
    }

    pub fn from_env(profile_dir: Option<PathBuf>, fetcher: Option<TranslationHttpFetcher>) -> Self {
        let models_base_url = std::env::var("ZENDIA_TRANSLATION_MODELS_URL")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty());
        Self::new(profile_dir, models_base_url, fetcher)
    }

    /// Scans `<profile>/translations/models/<lang>/pack.json` and loads all installed packs into memory.
    pub fn reload_packs_from_disk(&self) {
        let Some(dir) = &self.models_dir else {
            return;
        };
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut loaded = HashMap::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(lang_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let pack_file = path.join("pack.json");
            if let Ok(bytes) = std::fs::read(&pack_file)
                && let Ok(pack) = TranslationPack::from_json_bytes(&bytes, lang_name)
            {
                loaded.insert(pack.language.clone(), pack);
            }
        }
        *self.packs.lock().unwrap_or_else(|e| e.into_inner()) = loaded;
    }

    fn is_installed_internal(&self, lang: &str) -> bool {
        let tag = canonical_translation_tag(lang);
        if tag == "en" {
            return true;
        }
        self.packs.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&tag)
    }

    fn translate_text(&self, source: &str, target: &str, text: &str) -> String {
        if text.trim().is_empty() || is_same_language(source, target) {
            return text.to_string();
        }
        if let Some(bin) = &self.external_bin
            && let Some(translated) = self.invoke_external_translator(bin, source, target, text)
        {
            return translated;
        }
        let src = canonical_translation_tag(source);
        let dst = canonical_translation_tag(target);
        let packs = self.packs.lock().unwrap_or_else(|e| e.into_inner());
        if dst == "en" {
            if let Some(pack) = packs.get(&src) {
                return translate_text_with_dict(text, &pack.to_en);
            }
        } else if src == "en" {
            if let Some(pack) = packs.get(&dst) {
                return translate_text_with_dict(text, &pack.from_en);
            }
        } else if let (Some(src_pack), Some(dst_pack)) = (packs.get(&src), packs.get(&dst)) {
            let pivot = translate_text_with_dict(text, &src_pack.to_en);
            return translate_text_with_dict(&pivot, &dst_pack.from_en);
        }
        text.to_string()
    }

    fn invoke_external_translator(&self, bin: &str, source: &str, target: &str, text: &str) -> Option<String> {
        use std::io::Write;
        use std::process::{Command as ProcessCommand, Stdio};

        let mut cmd = ProcessCommand::new(bin);
        cmd.arg("--from")
            .arg(source)
            .arg("--to")
            .arg(target)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd.spawn().ok()?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let output = child.wait_with_output().ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8(output.stdout).ok()
    }
}

impl TranslatorBackend for LocalTranslatorBackend {
    fn engine_name(&self) -> String {
        if self.external_bin.is_some() {
            "Local External Translator".to_string()
        } else {
            "On-device Translator".to_string()
        }
    }

    fn models_dir(&self) -> Option<PathBuf> {
        self.models_dir.clone()
    }

    fn detect_language(&self, declared: Option<&str>, text: &str) -> Option<String> {
        detect_language(declared, text)
    }

    fn installed_languages(&self) -> Vec<String> {
        let mut langs: Vec<String> = self
            .packs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        langs.sort();
        langs
    }

    fn target_languages(&self, source_language: &str, candidates: &[String]) -> Vec<TranslationTargetInfo> {
        let src = canonical_translation_tag(source_language);
        if !is_supported_language(&src) {
            return Vec::new();
        }
        let downloading = self.downloading.lock().unwrap_or_else(|e| e.into_inner());
        let mut result = Vec::new();
        for cand in candidates {
            let dst = canonical_translation_tag(cand);
            if !is_supported_language(&dst) || is_same_language(&src, &dst) {
                continue;
            }
            let mut missing = Vec::new();
            if src != "en" && !self.is_installed_internal(&src) {
                missing.push(src.clone());
            }
            if dst != "en" && !self.is_installed_internal(&dst) {
                missing.push(dst.clone());
            }
            let is_dl = downloading.contains(&src) || downloading.contains(&dst);
            result.push(TranslationTargetInfo {
                language: cand.clone(),
                needs_download: !missing.is_empty() && self.external_bin.is_none(),
                faster_after_download: false,
                higher_quality_available: false,
                downloading: is_dl,
                languages_to_download: missing,
            });
        }
        result
    }

    fn download_language(&self, language: &str) -> Result<(), String> {
        let tag = canonical_translation_tag(language);
        if tag.is_empty() || !is_supported_language(&tag) {
            return Err(format!("Unsupported translation language '{language}'"));
        }
        if tag == "en" {
            return Ok(());
        }

        {
            self.downloading
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(tag.clone());
        }
        struct DlGuard<'a>(&'a Mutex<HashSet<String>>, String);
        impl Drop for DlGuard<'_> {
            fn drop(&mut self) {
                self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.1);
            }
        }
        let _guard = DlGuard(&self.downloading, tag.clone());

        let base_url = self.models_base_url.as_deref().ok_or_else(|| {
            "No offline translation model server is configured (set ZENDIA_TRANSLATION_MODELS_URL to a model mirror)."
                .to_string()
        })?;
        let fetcher = self
            .fetcher
            .as_ref()
            .ok_or_else(|| "Translation model download transport is unavailable.".to_string())?;

        let url = format!("{base_url}/{tag}.json");
        let bytes = fetcher(&url, MAX_MODEL_PACK_BYTES)?;
        let pack = TranslationPack::from_json_bytes(&bytes, &tag)?;

        if let Some(dir) = &self.models_dir {
            let lang_dir = dir.join(&tag);
            std::fs::create_dir_all(&lang_dir).map_err(|e| format!("failed to create {}: {e}", lang_dir.display()))?;
            let pack_path = lang_dir.join("pack.json");
            let serialized =
                serde_json::to_vec_pretty(&pack).map_err(|e| format!("failed to serialize translation pack: {e}"))?;
            std::fs::write(&pack_path, serialized)
                .map_err(|e| format!("failed to write {}: {e}", pack_path.display()))?;
        }

        self.packs.lock().unwrap_or_else(|e| e.into_inner()).insert(tag, pack);
        Ok(())
    }

    fn remove_language(&self, language: &str) -> Result<(), String> {
        let tag = canonical_translation_tag(language);
        if tag.is_empty() || tag == "en" {
            return Ok(());
        }
        self.packs.lock().unwrap_or_else(|e| e.into_inner()).remove(&tag);
        if let Some(dir) = &self.models_dir {
            let lang_dir = dir.join(&tag);
            if lang_dir.exists() {
                std::fs::remove_dir_all(&lang_dir)
                    .map_err(|e| format!("failed to remove {}: {e}", lang_dir.display()))?;
            }
        }
        Ok(())
    }

    fn create_session(
        &self,
        session_id: u64,
        source_language: &str,
        target_language: &str,
        prefer_higher_quality: bool,
    ) {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner()).insert(
            session_id,
            LocalSession {
                source_language: canonical_translation_tag(source_language),
                target_language: canonical_translation_tag(target_language),
                prefer_higher_quality,
            },
        );
    }

    fn choose_session_model_again(&self, session_id: u64, prefer_higher_quality: bool) {
        if let Some(session) = self
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&session_id)
        {
            session.prefer_higher_quality = prefer_higher_quality;
        }
    }

    fn close_session(&self, session_id: u64) {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&session_id);
    }

    fn translate_unit(&self, session_id: u64, unit: TranslationUnitData) -> Option<Vec<TranslationRunData>> {
        let session = self
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&session_id)
            .cloned()?;

        // Verify models exist for the session pair (unless external translator is configured).
        if self.external_bin.is_none() {
            if session.source_language != "en" && !self.is_installed_internal(&session.source_language) {
                return None;
            }
            if session.target_language != "en" && !self.is_installed_internal(&session.target_language) {
                return None;
            }
        }

        let mut out_runs = Vec::with_capacity(unit.runs.len());
        for run in unit.runs {
            if run.keep_as_is {
                out_runs.push(run);
            } else {
                let translated = self.translate_text(&session.source_language, &session.target_language, &run.text);
                out_runs.push(TranslationRunData {
                    text: translated,
                    token: run.token,
                    keep_as_is: false,
                });
            }
        }
        Some(out_runs)
    }
}

/// Lightweight in-memory backend used by `StubBackend::new()` in unit tests and gallery previews.
#[derive(Default)]
pub struct StubTranslatorBackend {
    installed: Mutex<BTreeSet<String>>,
    sessions: Mutex<HashMap<u64, (String, String)>>,
    fail_downloads: Mutex<HashSet<String>>,
    next_id: AtomicU64,
}

impl StubTranslatorBackend {
    pub fn with_installed(langs: &[&str]) -> Self {
        let installed: BTreeSet<String> = langs.iter().map(|s| canonical_translation_tag(s)).collect();
        Self {
            installed: Mutex::new(installed),
            sessions: Mutex::new(HashMap::new()),
            fail_downloads: Mutex::new(HashSet::new()),
            next_id: AtomicU64::new(1),
        }
    }

    pub fn set_fail_download(&self, lang: &str, fail: bool) {
        let tag = canonical_translation_tag(lang);
        let mut set = self.fail_downloads.lock().unwrap_or_else(|e| e.into_inner());
        if fail {
            set.insert(tag);
        } else {
            set.remove(&tag);
        }
    }
}

impl TranslatorBackend for StubTranslatorBackend {
    fn engine_name(&self) -> String {
        let _ = self.next_id.load(Ordering::Relaxed);
        "On-device Translator".to_string()
    }

    fn models_dir(&self) -> Option<PathBuf> {
        None
    }

    fn detect_language(&self, declared: Option<&str>, text: &str) -> Option<String> {
        detect_language(declared, text)
    }

    fn installed_languages(&self) -> Vec<String> {
        self.installed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .cloned()
            .collect()
    }

    fn target_languages(&self, source_language: &str, candidates: &[String]) -> Vec<TranslationTargetInfo> {
        let src = canonical_translation_tag(source_language);
        if !is_supported_language(&src) {
            return Vec::new();
        }
        let installed = self.installed.lock().unwrap_or_else(|e| e.into_inner());
        candidates
            .iter()
            .filter_map(|cand| {
                let dst = canonical_translation_tag(cand);
                if !is_supported_language(&dst) || is_same_language(&src, &dst) {
                    return None;
                }
                let mut missing = Vec::new();
                if src != "en" && !installed.contains(&src) {
                    missing.push(src.clone());
                }
                if dst != "en" && !installed.contains(&dst) {
                    missing.push(dst.clone());
                }
                Some(TranslationTargetInfo {
                    language: cand.clone(),
                    needs_download: !missing.is_empty(),
                    faster_after_download: false,
                    higher_quality_available: false,
                    downloading: false,
                    languages_to_download: missing,
                })
            })
            .collect()
    }

    fn download_language(&self, language: &str) -> Result<(), String> {
        let tag = canonical_translation_tag(language);
        if !is_supported_language(&tag) {
            return Err(format!("Unsupported language '{language}'"));
        }
        if self
            .fail_downloads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&tag)
        {
            return Err(format!("Simulated download failure for {tag}"));
        }
        if tag != "en" {
            self.installed.lock().unwrap_or_else(|e| e.into_inner()).insert(tag);
        }
        Ok(())
    }

    fn remove_language(&self, language: &str) -> Result<(), String> {
        let tag = canonical_translation_tag(language);
        self.installed.lock().unwrap_or_else(|e| e.into_inner()).remove(&tag);
        Ok(())
    }

    fn create_session(&self, session_id: u64, source_language: &str, target_language: &str, _hq: bool) {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner()).insert(
            session_id,
            (
                canonical_translation_tag(source_language),
                canonical_translation_tag(target_language),
            ),
        );
    }

    fn choose_session_model_again(&self, _session_id: u64, _hq: bool) {}

    fn close_session(&self, session_id: u64) {
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&session_id);
    }

    fn translate_unit(&self, session_id: u64, unit: TranslationUnitData) -> Option<Vec<TranslationRunData>> {
        let (_src, dst) = self
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&session_id)?
            .clone();
        Some(
            unit.runs
                .into_iter()
                .map(|mut run| {
                    if !run.keep_as_is && !run.text.trim().is_empty() {
                        run.text = format!("[{dst}] {}", run.text);
                    }
                    run
                })
                .collect(),
        )
    }
}

// =====================================================================================================================
// Profile persistence (`<profile>/translations.json`)
// =====================================================================================================================

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationProfileData {
    #[serde(default)]
    pub preferred_languages: Vec<String>,
    #[serde(default)]
    pub always_translate_languages: Vec<String>,
    #[serde(default)]
    pub never_translate_languages: Vec<String>,
    #[serde(default)]
    pub never_translate_sites: Vec<String>,
    #[serde(default)]
    pub most_recent_target_languages: Vec<String>,
    #[serde(default)]
    pub has_ever_translated: bool,
}

pub fn load_profile_data(profile_dir: &Path) -> TranslationProfileData {
    let path = profile_dir.join(TRANSLATIONS_STORE_FILE);
    let Ok(bytes) = std::fs::read(path) else {
        return TranslationProfileData::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

pub fn save_profile_data(profile_dir: &Path, data: &TranslationProfileData) {
    let _ = std::fs::create_dir_all(profile_dir);
    let path = profile_dir.join(TRANSLATIONS_STORE_FILE);
    if let Ok(json) = serde_json::to_string_pretty(data) {
        let _ = std::fs::write(path, json);
    }
}

// =====================================================================================================================
// Typed commands & descriptors
// =====================================================================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TranslationAction {
    /// Open or toggle the address-bar translation panel for `tab_id` (active tab if `None`).
    PanelOpen { tab_id: Option<TabId> },
    /// Close the address-bar translation panel.
    PanelClose,
    /// Translate `tab_id` from `source_language` to `target_language`.
    Translate {
        tab_id: Option<TabId>,
        source_language: String,
        target_language: String,
    },
    /// Restore `tab_id` to its original untranslated page.
    ShowOriginal { tab_id: Option<TabId> },
    /// Toggle "Always translate {language}" (applying Firefox's CheckboxPageAction rules when `tab_id` is given).
    ToggleAlwaysLanguage {
        language: String,
        tab_id: Option<TabId>,
        from_settings: bool,
    },
    /// Toggle "Never translate {language}" (applying CheckboxPageAction rules when `tab_id` is given).
    ToggleNeverLanguage {
        language: String,
        tab_id: Option<TabId>,
        from_settings: bool,
    },
    /// Toggle "Never translate this site" for `origin` (applying CheckboxPageAction rules).
    ToggleNeverSite {
        origin: String,
        tab_id: Option<TabId>,
        from_settings: bool,
    },
    /// Set "Always offer to translate" (`browser.translations.automaticallyPopup`).
    SetAutomaticallyPopup { enabled: bool },
    /// Set master translation switch (`browser.translations.enable`).
    SetEnabled { enabled: bool },
    /// Set "Use Higher-Quality Models" (`view_prefer_higher_quality_translation`).
    SetPreferHigherQuality { prefer: bool, tab_id: Option<TabId> },
    /// Download an offline language model pack (`language` BCP-47 tag).
    DownloadLanguage { language: String },
    /// Download all supported offline language model packs.
    DownloadAllLanguages,
    /// Remove a downloaded offline language model pack.
    RemoveLanguage { language: String },
    /// Remove all downloaded offline language model packs.
    RemoveAllLanguages,
    /// Replace the ordered list of preferred website languages (e.g. `["en", "fr"]`).
    SetPreferredLanguages { languages: Vec<String> },
    /// Open Settings → General → Languages & Translations.
    OpenSettings,
}

impl TranslationAction {
    pub fn name(&self) -> &'static str {
        match self {
            Self::PanelOpen { .. } => "translation.panel.open",
            Self::PanelClose => "translation.panel.close",
            Self::Translate { .. } => "translation.translate",
            Self::ShowOriginal { .. } => "translation.show_original",
            Self::ToggleAlwaysLanguage { .. } => "translation.always_translate_language",
            Self::ToggleNeverLanguage { .. } => "translation.never_translate_language",
            Self::ToggleNeverSite { .. } => "translation.never_translate_site",
            Self::SetAutomaticallyPopup { .. } => "translation.set_always_offer",
            Self::SetEnabled { .. } => "translation.set_enabled",
            Self::SetPreferHigherQuality { .. } => "translation.set_prefer_higher_quality",
            Self::DownloadLanguage { .. } => "translation.download_language",
            Self::DownloadAllLanguages => "translation.download_all_languages",
            Self::RemoveLanguage { .. } => "translation.remove_language",
            Self::RemoveAllLanguages => "translation.remove_all_languages",
            Self::SetPreferredLanguages { .. } => "translation.set_preferred_languages",
            Self::OpenSettings => "translation.open_settings",
        }
    }

    pub fn descriptors() -> Vec<CommandDescriptor> {
        vec![
            CommandDescriptor {
                name: "translation.panel.open".to_string(),
                title: "Translate Page…".to_string(),
                description: "Open the full-page translation panel for the active tab".to_string(),
                arguments: vec![ArgumentSchema::new(
                    "tab_id",
                    ArgumentType::TabId,
                    false,
                    "Optional target tab",
                )],
            },
            CommandDescriptor {
                name: "translation.panel.close".to_string(),
                title: "Close Translation Panel".to_string(),
                description: "Close the address bar translation panel".to_string(),
                arguments: Vec::new(),
            },
            CommandDescriptor {
                name: "translation.translate".to_string(),
                title: "Translate Page to Language".to_string(),
                description: "Translate the active page from a source language into a target language".to_string(),
                arguments: vec![
                    ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Optional target tab"),
                    ArgumentSchema::new("source", ArgumentType::String, true, "Source BCP-47 language tag"),
                    ArgumentSchema::new("target", ArgumentType::String, true, "Target BCP-47 language tag"),
                ],
            },
            CommandDescriptor {
                name: "translation.show_original".to_string(),
                title: "Show Original Page".to_string(),
                description: "Restore a translated page to its original language".to_string(),
                arguments: vec![ArgumentSchema::new(
                    "tab_id",
                    ArgumentType::TabId,
                    false,
                    "Optional target tab",
                )],
            },
            CommandDescriptor {
                name: "translation.always_translate_language".to_string(),
                title: "Toggle Always Translate Language".to_string(),
                description: "Add or remove a language from the automatic translation list".to_string(),
                arguments: vec![
                    ArgumentSchema::new("language", ArgumentType::String, true, "BCP-47 language tag"),
                    ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Optional target tab"),
                    ArgumentSchema::new("from_settings", ArgumentType::Bool, false, "Invoked from Settings"),
                ],
            },
            CommandDescriptor {
                name: "translation.never_translate_language".to_string(),
                title: "Toggle Never Translate Language".to_string(),
                description: "Add or remove a language from the never-translate list".to_string(),
                arguments: vec![
                    ArgumentSchema::new("language", ArgumentType::String, true, "BCP-47 language tag"),
                    ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Optional target tab"),
                    ArgumentSchema::new("from_settings", ArgumentType::Bool, false, "Invoked from Settings"),
                ],
            },
            CommandDescriptor {
                name: "translation.never_translate_site".to_string(),
                title: "Toggle Never Translate Site".to_string(),
                description: "Add or remove a site origin from the never-translate sites list".to_string(),
                arguments: vec![
                    ArgumentSchema::new("origin", ArgumentType::String, true, "Site origin URL"),
                    ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Optional target tab"),
                    ArgumentSchema::new("from_settings", ArgumentType::Bool, false, "Invoked from Settings"),
                ],
            },
            CommandDescriptor {
                name: "translation.set_always_offer".to_string(),
                title: "Toggle Always Offer Translation".to_string(),
                description: "Automatically open the translation popup on foreign-language pages".to_string(),
                arguments: vec![ArgumentSchema::new(
                    "enabled",
                    ArgumentType::Bool,
                    true,
                    "Enable auto-offer popup",
                )],
            },
            CommandDescriptor {
                name: "translation.set_enabled".to_string(),
                title: "Enable or Disable Page Translation".to_string(),
                description: "Master switch for full-page translation".to_string(),
                arguments: vec![ArgumentSchema::new(
                    "enabled",
                    ArgumentType::Bool,
                    true,
                    "Enable translations",
                )],
            },
            CommandDescriptor {
                name: "translation.set_prefer_higher_quality".to_string(),
                title: "Toggle Higher-Quality Translation Models".to_string(),
                description: "Prefer higher-quality translation models when multiple models exist".to_string(),
                arguments: vec![
                    ArgumentSchema::new("prefer", ArgumentType::Bool, true, "Prefer higher-quality models"),
                    ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Optional target tab"),
                ],
            },
            CommandDescriptor {
                name: "translation.download_language".to_string(),
                title: "Download Translation Language".to_string(),
                description: "Download an offline translation language model pack".to_string(),
                arguments: vec![ArgumentSchema::new(
                    "language",
                    ArgumentType::String,
                    true,
                    "BCP-47 language tag",
                )],
            },
            CommandDescriptor {
                name: "translation.download_all_languages".to_string(),
                title: "Download All Translation Languages".to_string(),
                description: "Download all offline translation language packs".to_string(),
                arguments: Vec::new(),
            },
            CommandDescriptor {
                name: "translation.remove_language".to_string(),
                title: "Remove Translation Language".to_string(),
                description: "Remove a downloaded offline translation language pack".to_string(),
                arguments: vec![ArgumentSchema::new(
                    "language",
                    ArgumentType::String,
                    true,
                    "BCP-47 language tag",
                )],
            },
            CommandDescriptor {
                name: "translation.remove_all_languages".to_string(),
                title: "Remove All Translation Languages".to_string(),
                description: "Remove all downloaded offline translation language packs".to_string(),
                arguments: Vec::new(),
            },
            CommandDescriptor {
                name: "translation.set_preferred_languages".to_string(),
                title: "Set Preferred Website Languages".to_string(),
                description: "Set ordered preferred languages (comma-separated BCP-47 tags)".to_string(),
                arguments: vec![ArgumentSchema::new(
                    "languages",
                    ArgumentType::String,
                    true,
                    "Comma-separated BCP-47 tags",
                )],
            },
            CommandDescriptor {
                name: "translation.open_settings".to_string(),
                title: "Manage Translation Languages".to_string(),
                description: "Open Settings -> General -> Languages & Translations".to_string(),
                arguments: Vec::new(),
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_normalization_and_display_names() {
        assert_eq!(canonical_translation_tag("fr-CA"), "fr");
        assert_eq!(canonical_translation_tag("zh-CN"), "zh-Hans");
        assert_eq!(canonical_translation_tag("zh_TW"), "zh-Hant");
        assert_eq!(canonical_translation_tag("no"), "nb");
        assert!(is_same_language("pt-BR", "pt-PT"));
        assert!(!is_same_language("zh-Hans", "zh-Hant"));
        assert_eq!(language_display_name("fr-FR"), "French");
        assert_eq!(language_display_name("zh-Hans"), "Chinese (Simplified)");
        assert_eq!(language_badge_code("zh-Hans"), "ZH");
        assert_eq!(language_badge_code("es-MX"), "ES");
    }

    #[test]
    fn language_detector_ignores_short_english_labels() {
        // The gestures QA page: three "Page"s used to read as confident French and pop the translation panel.
        assert_eq!(
            detect_language(None, "Gestures Page 1 Gesture History — Page 1 Go to Page 2"),
            None
        );
        assert_eq!(
            detect_language(
                None,
                "Les pages de ce site sont traduites pour vous dans votre navigateur avec soin."
            ),
            Some("fr".to_string())
        );
        assert_eq!(
            detect_language(None, "This page is a list of the things you can do in the browser."),
            Some("en".to_string())
        );
    }

    #[test]
    fn language_detector_recognizes_scripts_and_latin_languages() {
        assert_eq!(
            detect_language(
                None,
                "Bonjour et bienvenue sur notre site web pour découvrir toutes les nouvelles fonctionnalités."
            ),
            Some("fr".to_string())
        );
        assert_eq!(
            detect_language(
                None,
                "Willkommen auf unserer Webseite über das neue Projekt mit vielen nützlichen Informationen."
            ),
            Some("de".to_string())
        );
        assert_eq!(
            detect_language(
                None,
                "Bienvenido a nuestra página web con información útil sobre los próximos eventos y noticias."
            ),
            Some("es".to_string())
        );
        assert_eq!(
            detect_language(
                None,
                "こんにちは、これは日本語のテストページです。ようこそお越しくださいました。"
            ),
            Some("ja".to_string())
        );
        assert_eq!(
            detect_language(
                None,
                "안녕하세요, 한국어 테스트 페이지에 오신 것을 환영합니다. 반갑습니다."
            ),
            Some("ko".to_string())
        );
        assert_eq!(
            detect_language(None, "欢迎访问我们的简体中文测试页面，这里有很多精彩的内容和功能介绍。"),
            Some("zh-Hans".to_string())
        );
        // Short text falls back to declared_language.
        assert_eq!(detect_language(Some("it-IT"), "Ciao mondo"), Some("it".to_string()));
    }

    #[test]
    fn checkbox_page_action_matches_firefox_truth_table() {
        // Not translated, none checked -> Always translates page
        let c = CheckboxPageAction {
            translations_active: false,
            always_translate_language: false,
            never_translate_language: false,
            never_translate_site: false,
        };
        assert_eq!(
            c.on_always_translate_language(),
            CheckboxPageActionResult::TranslatePage
        );
        assert_eq!(c.on_never_translate_language(), CheckboxPageActionResult::ClosePanel);
        assert_eq!(c.on_never_translate_site(), CheckboxPageActionResult::ClosePanel);

        // Translated with Always ON -> toggling Always restores original
        let c2 = CheckboxPageAction {
            translations_active: true,
            always_translate_language: true,
            never_translate_language: false,
            never_translate_site: false,
        };
        assert_eq!(c2.on_always_translate_language(), CheckboxPageActionResult::RestorePage);
        assert_eq!(c2.on_never_translate_language(), CheckboxPageActionResult::RestorePage);
        assert_eq!(c2.on_never_translate_site(), CheckboxPageActionResult::RestorePage);

        // Not translated, Always ON + Never-site ON -> unchecking Never-site triggers translate!
        let c3 = CheckboxPageAction {
            translations_active: false,
            always_translate_language: true,
            never_translate_language: false,
            never_translate_site: true,
        };
        assert_eq!(c3.on_never_translate_site(), CheckboxPageActionResult::TranslatePage);
    }

    #[test]
    fn panel_does_not_open_by_itself_by_default() {
        let state = TranslationState::default();
        assert!(!state.automatically_popup);
        assert_eq!(
            evaluate_offer(&state, "https://example.fr/news", Some("fr"), false, false),
            TranslationOfferDecision::ShowButtonOnly
        );
    }

    #[test]
    fn offer_evaluation_follows_firefox_rules() {
        // Firefox's rules with its automatic popup on (Settings → Languages, "Always offer to translate").
        let mut state = TranslationState {
            automatically_popup: true,
            ..TranslationState::default()
        };
        // Restricted URL hides button
        assert_eq!(
            evaluate_offer(&state, "about:settings", Some("fr"), false, false),
            TranslationOfferDecision::HideButton
        );
        // User's own language hides button
        assert_eq!(
            evaluate_offer(&state, "https://example.com", Some("en"), false, false),
            TranslationOfferDecision::HideButton
        );
        // Foreign language first visit auto-popups
        assert_eq!(
            evaluate_offer(&state, "https://example.fr/news", Some("fr"), false, false),
            TranslationOfferDecision::AutoPopup
        );
        // Second visit on same host shows button silently
        assert_eq!(
            evaluate_offer(&state, "https://example.fr/other", Some("fr"), true, false),
            TranslationOfferDecision::ShowButtonOnly
        );
        // Always translate triggers automatic translation
        state.always_translate_languages.push("fr".to_string());
        assert_eq!(
            evaluate_offer(&state, "https://example.fr/news", Some("fr"), false, false),
            TranslationOfferDecision::AutoTranslate {
                source_language: "fr".to_string(),
                target_language: "en".to_string(),
            }
        );
        // Never translate site overrides always translate
        state.never_translate_sites.push("https://example.fr".to_string());
        assert_eq!(
            evaluate_offer(&state, "https://example.fr/news", Some("fr"), false, false),
            TranslationOfferDecision::ShowButtonOnly
        );
    }

    #[test]
    fn local_pack_translation_preserves_tokens_case_and_keep_as_is() {
        let mut dict = BTreeMap::new();
        dict.insert("bonjour le monde".to_string(), "hello world".to_string());
        dict.insert("bienvenue".to_string(), "welcome".to_string());
        dict.insert("paris".to_string(), "Paris".to_string());

        let pack_json = serde_json::to_vec(&TranslationPack {
            version: "1".to_string(),
            language: "fr".to_string(),
            display_name: "French".to_string(),
            to_en: dict,
            from_en: BTreeMap::new(),
        })
        .unwrap();

        let dir = std::env::temp_dir().join(format!("zendia-tr-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let payload = Arc::new(pack_json);
        let fetcher: TranslationHttpFetcher = Arc::new(move |url, _max| {
            if url.ends_with("/fr.json") {
                Ok((*payload).clone())
            } else {
                Err("404".to_string())
            }
        });
        let backend = LocalTranslatorBackend::new(
            Some(dir.clone()),
            Some("http://127.0.0.1:9999/models".to_string()),
            Some(fetcher),
        );
        assert!(backend.installed_languages().is_empty());
        backend.download_language("fr").expect("download fr");
        assert_eq!(backend.installed_languages(), vec!["fr".to_string()]);

        backend.create_session(1, "fr", "en", false);
        let unit = TranslationUnitData {
            id: 42,
            runs: vec![
                TranslationRunData {
                    text: "Bonjour le monde!".to_string(),
                    token: 7,
                    keep_as_is: false,
                },
                TranslationRunData {
                    text: "code_token()".to_string(),
                    token: 8,
                    keep_as_is: true,
                },
            ],
        };
        let translated = backend.translate_unit(1, unit).expect("translated");
        assert_eq!(translated.len(), 2);
        assert_eq!(translated[0].text, "Hello world!");
        assert_eq!(translated[0].token, 7);
        assert_eq!(translated[1].text, "code_token()");
        assert!(translated[1].keep_as_is);

        backend.remove_language("fr").expect("remove fr");
        assert!(backend.installed_languages().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_accepts_semver_string_mixed_case_keys_and_long_sentences() {
        let raw = br#"{
            "language": "fr",
            "version": "1.0.0",
            "to_en": {
                "Bonjour tout le monde": "Hello everyone",
                "Cette page est traduite localement sur votre appareil": "This page is translated locally on your device",
                "Les traductions restent priv\u00e9es et rapides": "Translations remain private and fast"
            }
        }"#;
        let pack = TranslationPack::from_json_bytes(raw, "fr").expect("parse semver pack");
        assert_eq!(pack.version, "1.0.0");
        let translated = translate_text_with_dict(
            "Bonjour tout le monde. Cette page est traduite localement sur votre appareil. Les traductions restent privées et rapides.",
            &pack.to_en,
        );
        assert_eq!(
            translated,
            "Hello everyone. This page is translated locally on your device. Translations remain private and fast."
        );
    }
}
