/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Reader View domain model, Firefox-compatible typography/theme settings, reading-time estimator,
//! Read Aloud (Narrate) state, Print "Simplify Page" HTML generator, and typed [`ReaderAction`] commands.
//!
//! Defaults, ranges, formulas, colour presets, and strings match Firefox 160 / old Zendia's
//! `AboutReader.sys.mjs`, `ReaderMode.sys.mjs`, `NarrateControls.sys.mjs`, `Narrator.sys.mjs`,
//! `aboutReader.ftl`, and `narrate.properties`.

use crate::model::TabId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use zendia_automation::{ReaderExtractedBlock, ReaderExtractedRun};

/// Minimum reader font size step (`AboutReader.FONT_SIZE_MIN`).
pub const FONT_SIZE_MIN: u8 = 1;
/// Highest legacy linear font size step (`AboutReader.FONT_SIZE_LEGACY_MAX`).
pub const FONT_SIZE_LEGACY_MAX: u8 = 9;
/// Maximum reader font size step (`AboutReader.FONT_SIZE_MAX`).
pub const FONT_SIZE_MAX: u8 = 15;
/// Default reader font size step (`reader.font_size = 5`, i.e. `20px`).
pub const FONT_SIZE_DEFAULT: u8 = 5;
/// Extended pixel sizes for steps `10..=15` (`AboutReader.FONT_SIZE_EXTENDED_VALUES`).
pub const FONT_SIZE_EXTENDED_VALUES: [u16; 6] = [32, 40, 56, 72, 96, 128];

/// Slider bounds and defaults for layout controls (`AboutReader.DEFAULT_TEXT_LAYOUT`, `greprefs.js`).
pub const SLIDER_MIN: u8 = 1;
pub const SLIDER_MAX: u8 = 9;
pub const CONTENT_WIDTH_DEFAULT: u8 = 3;
pub const LINE_HEIGHT_DEFAULT: u8 = 4;
pub const CHARACTER_SPACING_DEFAULT: u8 = 1;
pub const WORD_SPACING_DEFAULT: u8 = 1;

/// Narrate speed slider bounds and step (`NarrateControls.sys.mjs:118-121`).
pub const NARRATE_RATE_MIN: i32 = -100;
pub const NARRATE_RATE_MAX: i32 = 100;
pub const NARRATE_RATE_STEP: i32 = 5;
pub const NARRATE_RATE_DEFAULT: i32 = 0;

/// Threshold in ms into the current paragraph before "Back" restarts the current paragraph instead of going to the
/// previous paragraph (`Narrator.sys.mjs:7`, `PREV_THRESHOLD`).
pub const NARRATE_PREV_THRESHOLD_MS: u64 = 2000;

/// Throttle window for `Ctrl+Wheel` font-size changes (`AboutReader.sys.mjs:640-644`).
pub const ZOOM_WHEEL_THROTTLE_MS: u64 = 150;

/// Font family choice (`reader.font_type`, `aboutReader.ftl`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReaderFontType {
    #[default]
    SansSerif,
    Serif,
    Monospace,
}

impl ReaderFontType {
    pub const ALL: &'static [Self] = &[Self::SansSerif, Self::Serif, Self::Monospace];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::SansSerif => "sans-serif",
            Self::Serif => "serif",
            Self::Monospace => "monospace",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::SansSerif => "Sans-serif",
            Self::Serif => "Serif",
            Self::Monospace => "Monospace",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "sans-serif" | "sans" | "sans_serif" => Some(Self::SansSerif),
            "serif" => Some(Self::Serif),
            "monospace" | "mono" => Some(Self::Monospace),
            _ => None,
        }
    }
}

/// Font weight choice (`reader.font_weight`, `aboutReader.ftl`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReaderFontWeight {
    Light,
    #[default]
    Regular,
    Bold,
}

impl ReaderFontWeight {
    pub const ALL: &'static [Self] = &[Self::Light, Self::Regular, Self::Bold];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Regular => "regular",
            Self::Bold => "bold",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Regular => "Regular",
            Self::Bold => "Bold",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "light" | "lighter" => Some(Self::Light),
            "regular" | "normal" => Some(Self::Regular),
            "bold" | "bolder" => Some(Self::Bold),
            _ => None,
        }
    }
}

/// Text alignment choice (`reader.text_alignment`, `aboutReader.ftl`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReaderTextAlignment {
    #[default]
    Start,
    Left,
    Center,
    Right,
    Justify,
}

impl ReaderTextAlignment {
    /// Four explicit alignment buttons shown in the Text and layout popover.
    pub const BUTTONS: &'static [Self] = &[Self::Left, Self::Center, Self::Right, Self::Justify];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
            Self::Justify => "justify",
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            Self::Start | Self::Left => "Align text left",
            Self::Center => "Align text center",
            Self::Right => "Align text right",
            Self::Justify => "Justify text",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Start | Self::Left => "align-left",
            Self::Center => "align-center",
            Self::Right => "align-right",
            Self::Justify => "align-justify",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "start" => Some(Self::Start),
            "left" => Some(Self::Left),
            "center" => Some(Self::Center),
            "right" => Some(Self::Right),
            "justify" => Some(Self::Justify),
            _ => None,
        }
    }

    /// Resolves `Start` against `is_rtl` so RTL articles align right by default and LTR articles align left.
    pub fn resolve(self, is_rtl: bool) -> Self {
        match self {
            Self::Start => {
                if is_rtl {
                    Self::Right
                } else {
                    Self::Left
                }
            }
            other => other,
        }
    }
}

/// Reader colour theme (`reader.color_scheme`, `aboutReader.ftl`, `greprefs.js:1351-1352`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReaderColorScheme {
    #[default]
    Auto,
    Light,
    Dark,
    Sepia,
    Contrast,
    Gray,
    Custom,
}

impl ReaderColorScheme {
    /// Preset colour schemes listed on the "Default" tab (`reader.color_scheme.values`).
    pub const PRESETS: &'static [Self] = &[
        Self::Auto,
        Self::Light,
        Self::Dark,
        Self::Sepia,
        Self::Contrast,
        Self::Gray,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Light => "light",
            Self::Dark => "dark",
            Self::Sepia => "sepia",
            Self::Contrast => "contrast",
            Self::Gray => "gray",
            Self::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Light => "Light",
            Self::Dark => "Dark",
            Self::Sepia => "Sepia",
            Self::Contrast => "Contrast",
            Self::Gray => "Gray",
            Self::Custom => "Custom",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Auto => "Auto theme",
            Self::Light => "Light theme",
            Self::Dark => "Dark theme",
            Self::Sepia => "Sepia theme",
            Self::Contrast => "Contrast theme",
            Self::Gray => "Gray theme",
            Self::Custom => "Custom theme",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            "sepia" => Some(Self::Sepia),
            "contrast" => Some(Self::Contrast),
            "gray" | "grey" => Some(Self::Gray),
            "custom" => Some(Self::Custom),
            _ => None,
        }
    }
}

/// Custom colour slots matching `AboutReader.CUSTOM_THEME_COLOR_INPUTS`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CustomColorSlot {
    Foreground,
    Background,
    UnvisitedLinks,
    VisitedLinks,
    SelectionHighlight,
}

impl CustomColorSlot {
    pub const ALL: &'static [Self] = &[
        Self::Foreground,
        Self::Background,
        Self::UnvisitedLinks,
        Self::VisitedLinks,
        Self::SelectionHighlight,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Foreground => "foreground",
            Self::Background => "background",
            Self::UnvisitedLinks => "unvisited-links",
            Self::VisitedLinks => "visited-links",
            Self::SelectionHighlight => "selection-highlight",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Foreground => "Text",
            Self::Background => "Background",
            Self::UnvisitedLinks => "Unvisited links",
            Self::VisitedLinks => "Visited links",
            Self::SelectionHighlight => "Highlighter for read aloud",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "foreground" | "text" => Some(Self::Foreground),
            "background" | "bg" => Some(Self::Background),
            "unvisited-links" | "unvisited_links" | "links" => Some(Self::UnvisitedLinks),
            "visited-links" | "visited_links" => Some(Self::VisitedLinks),
            "selection-highlight" | "selection_highlight" | "highlight" => Some(Self::SelectionHighlight),
            _ => None,
        }
    }
}

/// User-defined custom theme hex colours (`AboutReader.DEFAULT_COLORS`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReaderCustomColors {
    pub foreground: String,
    pub background: String,
    pub unvisited_links: String,
    pub visited_links: String,
    pub selection_highlight: String,
}

impl Default for ReaderCustomColors {
    fn default() -> Self {
        Self {
            foreground: "#14151A".to_string(),
            background: "#FFFFFF".to_string(),
            unvisited_links: "#0060DF".to_string(),
            visited_links: "#321C64".to_string(),
            selection_highlight: "#FFFFCC".to_string(),
        }
    }
}

impl ReaderCustomColors {
    pub fn get(&self, slot: CustomColorSlot) -> &str {
        match slot {
            CustomColorSlot::Foreground => &self.foreground,
            CustomColorSlot::Background => &self.background,
            CustomColorSlot::UnvisitedLinks => &self.unvisited_links,
            CustomColorSlot::VisitedLinks => &self.visited_links,
            CustomColorSlot::SelectionHighlight => &self.selection_highlight,
        }
    }

    pub fn set(&mut self, slot: CustomColorSlot, hex: String) -> bool {
        let Some(norm) = normalize_hex_color(&hex) else {
            return false;
        };
        let target = match slot {
            CustomColorSlot::Foreground => &mut self.foreground,
            CustomColorSlot::Background => &mut self.background,
            CustomColorSlot::UnvisitedLinks => &mut self.unvisited_links,
            CustomColorSlot::VisitedLinks => &mut self.visited_links,
            CustomColorSlot::SelectionHighlight => &mut self.selection_highlight,
        };
        *target = norm;
        true
    }

    pub fn is_modified(&self) -> bool {
        let def = Self::default();
        !self.foreground.eq_ignore_ascii_case(&def.foreground)
            || !self.background.eq_ignore_ascii_case(&def.background)
            || !self.unvisited_links.eq_ignore_ascii_case(&def.unvisited_links)
            || !self.visited_links.eq_ignore_ascii_case(&def.visited_links)
            || !self.selection_highlight.eq_ignore_ascii_case(&def.selection_highlight)
    }
}

/// Validates and normalizes `#RGB` or `#RRGGBB` to uppercase `#RRGGBB`.
pub fn normalize_hex_color(raw: &str) -> Option<String> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() == 3 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        let mut out = String::with_capacity(7);
        out.push('#');
        for ch in hex.chars() {
            let up = ch.to_ascii_uppercase();
            out.push(up);
            out.push(up);
        }
        return Some(out);
    }
    if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(format!("#{}", hex.to_ascii_uppercase()));
    }
    None
}

/// Parses `#RRGGBB` into `(r, g, b)`.
pub fn parse_hex_rgb(raw: &str) -> Option<(u8, u8, u8)> {
    let norm = normalize_hex_color(raw)?;
    let r = u8::from_str_radix(&norm[1..3], 16).ok()?;
    let g = u8::from_str_radix(&norm[3..5], 16).ok()?;
    let b = u8::from_str_radix(&norm[5..7], 16).ok()?;
    Some((r, g, b))
}

/// Persisted Reader View & Narrate settings stored inside [`crate::settings::BrowserSettings`] (`settings.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReaderSettings {
    /// Text size step `1..=15` (`reader.font_size`, default `5` = `20px`).
    pub font_size: u8,
    /// Font family (`reader.font_type`, default `sans-serif`).
    pub font_type: ReaderFontType,
    /// Font weight (`reader.font_weight`, default `regular`).
    pub font_weight: ReaderFontWeight,
    /// Content width step `1..=9` (`reader.content_width`, default `3` = `30em`).
    pub content_width: u8,
    /// Line spacing step `1..=9` (`reader.line_height`, default `4` = `1.6`).
    pub line_height: u8,
    /// Character spacing step `1..=9` (`reader.character_spacing`, default `1` = `0em`).
    pub character_spacing: u8,
    /// Word spacing step `1..=9` (`reader.word_spacing`, default `1` = `0em`).
    pub word_spacing: u8,
    /// Text alignment (`reader.text_alignment`, default `start`).
    pub text_alignment: ReaderTextAlignment,
    /// Active colour scheme (`reader.color_scheme`, default `auto`).
    pub color_scheme: ReaderColorScheme,
    /// Last selected preset scheme before switching to Custom (`AboutReader.lastSelectedTheme`).
    pub last_preset_scheme: ReaderColorScheme,
    /// Custom colour palette (`reader.custom_colors.*`).
    pub custom_colors: ReaderCustomColors,
    /// Read aloud speed `-100..=100` step `5` (`narrate.rate`, default `0` = `1.0x`).
    pub narrate_rate: i32,
    /// Selected Read Aloud voice per language code (`narrate.voice`, `"default": "automatic"`).
    pub narrate_voices: BTreeMap<String, String>,
}

impl Default for ReaderSettings {
    fn default() -> Self {
        let mut narrate_voices = BTreeMap::new();
        narrate_voices.insert("default".to_string(), "automatic".to_string());
        Self {
            font_size: FONT_SIZE_DEFAULT,
            font_type: ReaderFontType::SansSerif,
            font_weight: ReaderFontWeight::Regular,
            content_width: CONTENT_WIDTH_DEFAULT,
            line_height: LINE_HEIGHT_DEFAULT,
            character_spacing: CHARACTER_SPACING_DEFAULT,
            word_spacing: WORD_SPACING_DEFAULT,
            text_alignment: ReaderTextAlignment::Start,
            color_scheme: ReaderColorScheme::Auto,
            last_preset_scheme: ReaderColorScheme::Auto,
            custom_colors: ReaderCustomColors::default(),
            narrate_rate: NARRATE_RATE_DEFAULT,
            narrate_voices,
        }
    }
}

impl ReaderSettings {
    /// Pixel font size matching `AboutReader._setFontSize`.
    pub fn font_size_px(&self) -> f32 {
        font_size_to_px(self.font_size)
    }

    /// Content column width in `em` (`20 + 5 * (content_width - 1)`), matching `AboutReader._setContentWidth`.
    pub fn content_width_em(&self) -> f32 {
        let step = self.content_width.clamp(SLIDER_MIN, SLIDER_MAX);
        20.0 + 5.0 * f32::from(step - 1)
    }

    /// Content column width in logical pixels (capped sensibly so huge font sizes don't force awkward layouts).
    pub fn content_width_px(&self) -> f32 {
        (self.content_width_em() * self.font_size_px()).clamp(320.0, 1280.0)
    }

    /// Unitless line height (`1.0 + 0.2 * (line_height - 1)`), matching `AboutReader._setLineSpacing`.
    pub fn line_height_ratio(&self) -> f32 {
        let step = self.line_height.clamp(SLIDER_MIN, SLIDER_MAX);
        1.0 + 0.2 * f32::from(step - 1)
    }

    /// Letter spacing in `em` (`(character_spacing - 1) * 0.03`), matching `AboutReader._setCharacterSpacing`.
    pub fn letter_spacing_em(&self) -> f32 {
        let step = self.character_spacing.clamp(SLIDER_MIN, SLIDER_MAX);
        f32::from(step - 1) * 0.03
    }

    /// Word spacing in `em` (`(word_spacing - 1) * 0.05`), matching `AboutReader._setWordSpacing`.
    pub fn word_spacing_em(&self) -> f32 {
        let step = self.word_spacing.clamp(SLIDER_MIN, SLIDER_MAX);
        f32::from(step - 1) * 0.05
    }

    /// Speech rate multiplier matching `NarrateControls._convertRate`: `0.5` at `-100`, `1.0` at `0`, `2.0` at `100`.
    pub fn narrate_speed_multiplier(&self) -> f32 {
        narrate_rate_to_multiplier(self.narrate_rate)
    }

    /// Selected voice ID for `lang` (primary language subtag) or `"automatic"`.
    pub fn voice_for_language(&self, lang: Option<&str>) -> String {
        let key = lang
            .and_then(|l| l.split(['-', '_']).next())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_else(|| "default".to_string());
        self.narrate_voices
            .get(&key)
            .or_else(|| self.narrate_voices.get("default"))
            .cloned()
            .unwrap_or_else(|| "automatic".to_string())
    }

    /// Persists `voice_id` for `lang` (or `"default"`).
    pub fn set_voice_for_language(&mut self, lang: Option<&str>, voice_id: String) {
        let key = lang
            .and_then(|l| l.split(['-', '_']).next())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_else(|| "default".to_string());
        self.narrate_voices.insert(key, voice_id);
    }

    /// Resets text and layout controls to Firefox defaults (`AboutReader._resetTextLayout`).
    pub fn reset_text_layout(&mut self) {
        self.font_size = FONT_SIZE_DEFAULT;
        self.font_type = ReaderFontType::SansSerif;
        self.font_weight = ReaderFontWeight::Regular;
        self.content_width = CONTENT_WIDTH_DEFAULT;
        self.line_height = LINE_HEIGHT_DEFAULT;
        self.character_spacing = CHARACTER_SPACING_DEFAULT;
        self.word_spacing = WORD_SPACING_DEFAULT;
        self.text_alignment = ReaderTextAlignment::Start;
    }

    /// Resets custom colours to Firefox defaults (`AboutReader._resetCustomColors`).
    pub fn reset_custom_colors(&mut self) {
        self.custom_colors = ReaderCustomColors::default();
    }
}

/// Converts Firefox reader font-size step (`1..=15`) into pixels (`AboutReader._setFontSize`).
pub fn font_size_to_px(step: u8) -> f32 {
    let clamped = step.clamp(FONT_SIZE_MIN, FONT_SIZE_MAX);
    if clamped > FONT_SIZE_LEGACY_MAX {
        let idx = usize::from(clamped - FONT_SIZE_LEGACY_MAX - 1);
        f32::from(FONT_SIZE_EXTENDED_VALUES[idx])
    } else {
        f32::from(10 + 2 * clamped)
    }
}

/// Converts Firefox narrate integer rate (`-100..=100`) to speed multiplier (`0.5..=2.0`).
pub fn narrate_rate_to_multiplier(rate: i32) -> f32 {
    let clamped = rate.clamp(NARRATE_RATE_MIN, NARRATE_RATE_MAX) as f32;
    let base = (clamped.abs() / 100.0) + 1.0;
    if clamped < 0.0 { 1.0 / base } else { base }
}

/// Resolved RGBA/RGB palette for drawing the Reader View page, derived from Firefox's `aboutReader.css`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedReaderPalette {
    pub background: (u8, u8, u8),
    pub foreground: (u8, u8, u8),
    pub muted: (u8, u8, u8),
    pub link: (u8, u8, u8),
    pub visited_link: (u8, u8, u8),
    pub border: (u8, u8, u8),
    pub code_bg: (u8, u8, u8),
    pub highlight_bg: (u8, u8, u8, u8),
    pub highlight_accent: (u8, u8, u8),
    pub is_dark: bool,
    pub dim_images: bool,
}

/// Resolves the active reader colour scheme into concrete colours matching Firefox 160 (`aboutReader.css`).
pub fn resolve_reader_palette(
    scheme: ReaderColorScheme,
    app_is_dark: bool,
    custom: &ReaderCustomColors,
) -> ResolvedReaderPalette {
    let effective = match scheme {
        ReaderColorScheme::Auto => {
            if app_is_dark {
                ReaderColorScheme::Dark
            } else {
                ReaderColorScheme::Light
            }
        }
        other => other,
    };

    match effective {
        ReaderColorScheme::Light | ReaderColorScheme::Auto => ResolvedReaderPalette {
            background: (255, 255, 255),
            foreground: (21, 20, 26),
            muted: (91, 91, 102),
            link: (0, 97, 224),
            visited_link: (181, 0, 127),
            border: (224, 224, 230),
            code_bg: (244, 244, 248),
            highlight_bg: (0, 97, 224, 46),
            highlight_accent: (0, 97, 224),
            is_dark: false,
            dim_images: false,
        },
        ReaderColorScheme::Dark => ResolvedReaderPalette {
            background: (28, 27, 34),
            foreground: (251, 251, 254),
            muted: (180, 180, 194),
            link: (0, 221, 255),
            visited_link: (230, 117, 253),
            border: (66, 65, 77),
            code_bg: (43, 42, 51),
            highlight_bg: (0, 221, 255, 52),
            highlight_accent: (0, 221, 255),
            is_dark: true,
            dim_images: true,
        },
        ReaderColorScheme::Sepia => ResolvedReaderPalette {
            background: (244, 236, 216),
            foreground: (91, 70, 54),
            muted: (128, 104, 84),
            link: (0, 97, 224),
            visited_link: (181, 0, 127),
            border: (218, 205, 178),
            code_bg: (234, 223, 198),
            highlight_bg: (91, 70, 54, 42),
            highlight_accent: (91, 70, 54),
            is_dark: false,
            dim_images: false,
        },
        ReaderColorScheme::Contrast => ResolvedReaderPalette {
            background: (0, 0, 0),
            foreground: (255, 255, 255),
            muted: (220, 220, 228),
            link: (128, 128, 255),
            visited_link: (214, 180, 253),
            border: (255, 238, 50),
            code_bg: (24, 24, 28),
            highlight_bg: (255, 238, 50, 68),
            highlight_accent: (255, 238, 50),
            is_dark: true,
            dim_images: true,
        },
        ReaderColorScheme::Gray => ResolvedReaderPalette {
            background: (186, 194, 202),
            foreground: (21, 20, 26),
            muted: (64, 66, 74),
            link: (0, 78, 186),
            visited_link: (146, 0, 102),
            border: (146, 154, 162),
            code_bg: (172, 180, 188),
            highlight_bg: (0, 97, 224, 48),
            highlight_accent: (0, 78, 186),
            is_dark: false,
            dim_images: false,
        },
        ReaderColorScheme::Custom => {
            let bg = parse_hex_rgb(&custom.background).unwrap_or((255, 255, 255));
            let fg = parse_hex_rgb(&custom.foreground).unwrap_or((20, 21, 26));
            let link = parse_hex_rgb(&custom.unvisited_links).unwrap_or((0, 96, 223));
            let visited = parse_hex_rgb(&custom.visited_links).unwrap_or((50, 28, 100));
            let hl = parse_hex_rgb(&custom.selection_highlight).unwrap_or((255, 255, 204));
            let luma = 0.2126 * f32::from(bg.0) + 0.7152 * f32::from(bg.1) + 0.0722 * f32::from(bg.2);
            let is_dark = luma < 128.0;
            let mix = |a: (u8, u8, u8), b: (u8, u8, u8), t: f32| -> (u8, u8, u8) {
                (
                    (f32::from(a.0) + (f32::from(b.0) - f32::from(a.0)) * t).round() as u8,
                    (f32::from(a.1) + (f32::from(b.1) - f32::from(a.1)) * t).round() as u8,
                    (f32::from(a.2) + (f32::from(b.2) - f32::from(a.2)) * t).round() as u8,
                )
            };
            ResolvedReaderPalette {
                background: bg,
                foreground: fg,
                muted: mix(fg, bg, 0.35),
                link,
                visited_link: visited,
                border: mix(bg, fg, 0.22),
                code_bg: mix(bg, fg, 0.08),
                highlight_bg: (hl.0, hl.1, hl.2, 210),
                highlight_accent: link,
                is_dark,
                dim_images: false,
            }
        }
    }
}

/// Strips `www.`, `m.`, or `mobile.` subdomains for the article domain header (`AboutReader._stripHost`).
pub fn strip_host(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix("www.") {
        rest
    } else if let Some(rest) = host.strip_prefix("m.") {
        rest
    } else if let Some(rest) = host.strip_prefix("mobile.") {
        rest
    } else {
        host
    }
}

/// Extracts the display host string from an article URL.
pub fn display_domain_for_url(raw_url: &str) -> String {
    if let Ok(parsed) = url::Url::parse(raw_url)
        && let Some(host) = parsed.host_str()
        && !host.is_empty()
    {
        return strip_host(host).to_string();
    }
    raw_url.to_string()
}

/// Per-language characters-per-minute and variance table (`ReaderMode._getReadingSpeedForLanguage`).
pub fn reading_speed_for_language(lang: Option<&str>) -> (f64, f64) {
    let primary = lang
        .and_then(|l| l.split(['-', '_']).next())
        .unwrap_or("en")
        .to_ascii_lowercase();
    match primary.as_str() {
        "ar" => (612.0, 88.0),
        "de" => (920.0, 86.0),
        "es" => (1025.0, 127.0),
        "fi" => (1078.0, 121.0),
        "fr" => (998.0, 126.0),
        "he" | "iw" => (833.0, 130.0),
        "it" => (950.0, 140.0),
        "ja" => (357.0, 56.0),
        "nl" => (978.0, 143.0),
        "pl" => (916.0, 126.0),
        "pt" => (913.0, 145.0),
        "ru" => (986.0, 175.0),
        "sl" => (885.0, 145.0),
        "sv" => (917.0, 156.0),
        "tr" => (1054.0, 156.0),
        "zh" => (255.0, 29.0),
        _ => (987.0, 118.0),
    }
}

/// Computes `(fast_minutes, slow_minutes)` matching `ReaderMode._assignReadTime`.
pub fn estimate_reading_time_mins(char_length: usize, lang: Option<&str>) -> (u32, u32) {
    let (cpm, variance) = reading_speed_for_language(lang);
    let len = char_length as f64;
    if len <= 0.0 {
        return (1, 1);
    }
    let slow = (len / (cpm - variance)).ceil().max(1.0) as u32;
    let fast = (len / (cpm + variance)).ceil().max(1.0) as u32;
    (fast, slow)
}

/// Formats reading time range matching `AboutReader._showContent` (minutes below 120m, hours at 120m+).
pub fn format_reading_time(fast_mins: u32, slow_mins: u32) -> String {
    if slow_mins < 120 {
        if fast_mins == slow_mins {
            if fast_mins == 1 {
                "1 minute".to_string()
            } else {
                format!("{fast_mins} minutes")
            }
        } else {
            format!("{fast_mins}–{slow_mins} minutes")
        }
    } else {
        let fast_h = ((fast_mins as f64) / 60.0).round().max(1.0) as u32;
        let slow_h = ((slow_mins as f64) / 60.0).round().max(1.0) as u32;
        if fast_h == slow_h {
            if fast_h == 1 {
                "1 hour".to_string()
            } else {
                format!("{fast_h} hours")
            }
        } else {
            format!("{fast_h}–{slow_h} hours")
        }
    }
}

/// One speakable paragraph/segment used by Read Aloud (Narrate) and mapped back to its rendered block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NarrateSegment {
    /// Index in the Narrate playback sequence (`0` is the article title if non-empty).
    pub index: usize,
    /// `None` for the header title; `Some((block_idx, sub_idx))` for body blocks / list items / quote paragraphs.
    pub block_ref: Option<(usize, usize)>,
    /// Plain text handed to the TTS backend.
    pub text: String,
}

/// Parsed Reader View article held by the core for an active tab.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaderArticle {
    pub url: String,
    pub display_domain: String,
    pub title: String,
    pub byline: Option<String>,
    pub site_name: Option<String>,
    pub excerpt: Option<String>,
    pub dir: String,
    pub lang: Option<String>,
    pub length: usize,
    pub reading_time_fast_mins: u32,
    pub reading_time_slow_mins: u32,
    pub reading_time_label: String,
    pub content_html: String,
    pub blocks: Vec<ReaderExtractedBlock>,
    pub text_plain_doc: bool,
    pub narrate_segments: Vec<NarrateSegment>,
}

impl ReaderArticle {
    /// Constructs a [`ReaderArticle`] with computed domain, reading time, and Narrate segments.
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        url: String,
        title: String,
        byline: Option<String>,
        site_name: Option<String>,
        excerpt: Option<String>,
        dir: Option<String>,
        lang: Option<String>,
        length: usize,
        content_html: String,
        blocks: Vec<ReaderExtractedBlock>,
        text_plain_doc: bool,
    ) -> Self {
        let display_domain = display_domain_for_url(&url);
        let effective_len = if length > 0 {
            length
        } else {
            estimate_blocks_char_len(&blocks)
        };
        let (fast, slow) = estimate_reading_time_mins(effective_len, lang.as_deref());
        let reading_time_label = format_reading_time(fast, slow);
        let dir = match dir.as_deref() {
            Some("rtl") => "rtl".to_string(),
            _ => "ltr".to_string(),
        };
        let narrate_segments = build_narrate_segments(&title, &blocks);
        Self {
            url,
            display_domain,
            title,
            byline,
            site_name,
            excerpt,
            dir,
            lang,
            length: effective_len,
            reading_time_fast_mins: fast,
            reading_time_slow_mins: slow,
            reading_time_label,
            content_html,
            blocks,
            text_plain_doc,
            narrate_segments,
        }
    }

    pub fn is_rtl(&self) -> bool {
        self.dir.eq_ignore_ascii_case("rtl")
    }
}

fn runs_plain_text(runs: &[ReaderExtractedRun]) -> String {
    let mut out = String::new();
    for run in runs {
        out.push_str(&run.text);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn estimate_blocks_char_len(blocks: &[ReaderExtractedBlock]) -> usize {
    blocks
        .iter()
        .map(|b| match b {
            ReaderExtractedBlock::Heading { runs, .. } | ReaderExtractedBlock::Paragraph { runs } => {
                runs_plain_text(runs).chars().count()
            }
            ReaderExtractedBlock::Blockquote { paragraphs } => {
                paragraphs.iter().map(|p| runs_plain_text(p).chars().count()).sum()
            }
            ReaderExtractedBlock::List { items, .. } => items.iter().map(|i| runs_plain_text(i).chars().count()).sum(),
            ReaderExtractedBlock::CodeBlock { code, .. } => code.chars().count(),
            ReaderExtractedBlock::Image { caption, .. } => caption.as_deref().map_or(0, |c| c.chars().count()),
            ReaderExtractedBlock::Table { headers, rows } => {
                headers.iter().map(|h| h.chars().count()).sum::<usize>()
                    + rows
                        .iter()
                        .flat_map(|r| r.iter())
                        .map(|c| c.chars().count())
                        .sum::<usize>()
            }
            ReaderExtractedBlock::HorizontalRule => 0,
        })
        .sum()
}

/// Builds the ordered list of speakable segments for Narrate (`Narrator._treeWalker` equivalent).
pub fn build_narrate_segments(title: &str, blocks: &[ReaderExtractedBlock]) -> Vec<NarrateSegment> {
    let mut out = Vec::new();
    let title_clean = title.trim();
    if !title_clean.is_empty() {
        out.push(NarrateSegment {
            index: 0,
            block_ref: None,
            text: title_clean.to_string(),
        });
    }
    for (block_idx, block) in blocks.iter().enumerate() {
        match block {
            ReaderExtractedBlock::Heading { runs, .. } | ReaderExtractedBlock::Paragraph { runs } => {
                let text = runs_plain_text(runs);
                if !text.is_empty() {
                    let index = out.len();
                    out.push(NarrateSegment {
                        index,
                        block_ref: Some((block_idx, 0)),
                        text,
                    });
                }
            }
            ReaderExtractedBlock::Blockquote { paragraphs } => {
                for (sub_idx, runs) in paragraphs.iter().enumerate() {
                    let text = runs_plain_text(runs);
                    if !text.is_empty() {
                        let index = out.len();
                        out.push(NarrateSegment {
                            index,
                            block_ref: Some((block_idx, sub_idx)),
                            text,
                        });
                    }
                }
            }
            ReaderExtractedBlock::List { items, .. } => {
                for (sub_idx, runs) in items.iter().enumerate() {
                    let text = runs_plain_text(runs);
                    if !text.is_empty() {
                        let index = out.len();
                        out.push(NarrateSegment {
                            index,
                            block_ref: Some((block_idx, sub_idx)),
                            text,
                        });
                    }
                }
            }
            ReaderExtractedBlock::Image { caption: Some(cap), .. } => {
                let text = cap.trim();
                if !text.is_empty() {
                    let index = out.len();
                    out.push(NarrateSegment {
                        index,
                        block_ref: Some((block_idx, 0)),
                        text: text.to_string(),
                    });
                }
            }
            ReaderExtractedBlock::CodeBlock { .. }
            | ReaderExtractedBlock::Image { caption: None, .. }
            | ReaderExtractedBlock::Table { .. }
            | ReaderExtractedBlock::HorizontalRule => {}
        }
    }
    out
}

/// Playback status of Read Aloud (Narrate) on a reader tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NarratePlaybackState {
    #[default]
    Stopped,
    Speaking,
    Paused,
}

/// Core-owned Read Aloud playback state for one tab's Reader View.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NarrateSession {
    pub state: NarratePlaybackState,
    /// Active segment index in [`ReaderArticle::narrate_segments`].
    pub current_segment: Option<usize>,
    /// Monotonic utterance id used to correlate async [`crate::tts::TtsEvent`] completions.
    pub utterance_id: u64,
    /// Optional status/error message (e.g. when no system voices exist).
    pub error: Option<String>,
}

/// Per-tab Reader View lifecycle status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReaderSessionStatus {
    Loading,
    Ready,
    Error(String),
}

/// Complete core-owned Reader View state for one tab.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReaderTabSession {
    pub tab_id: TabId,
    pub status: ReaderSessionStatus,
    pub article: Option<ReaderArticle>,
    /// Original page `(scroll_x, scroll_y)` saved when entering reader view, restored on close.
    pub original_scroll: (f64, f64),
    /// Reader View vertical scroll offset (`gScrollPositions` equivalent).
    pub reader_scroll_y: f64,
    /// Links clicked while reading in this session (renders visited-link colour).
    pub visited_links: BTreeSet<String>,
    /// Active Read Aloud state for this reader tab.
    pub narrate: NarrateSession,
}

impl ReaderTabSession {
    pub fn loading(tab_id: TabId) -> Self {
        Self {
            tab_id,
            status: ReaderSessionStatus::Loading,
            article: None,
            original_scroll: (0.0, 0.0),
            reader_scroll_y: 0.0,
            visited_links: BTreeSet::new(),
            narrate: NarrateSession::default(),
        }
    }

    pub fn ready(tab_id: TabId, article: ReaderArticle, original_scroll: (f64, f64), reader_scroll_y: f64) -> Self {
        Self {
            tab_id,
            status: ReaderSessionStatus::Ready,
            article: Some(article),
            original_scroll,
            reader_scroll_y,
            visited_links: BTreeSet::new(),
            narrate: NarrateSession::default(),
        }
    }

    pub fn error(tab_id: TabId, message: String, original_scroll: (f64, f64)) -> Self {
        Self {
            tab_id,
            status: ReaderSessionStatus::Error(message),
            article: None,
            original_scroll,
            reader_scroll_y: 0.0,
            visited_links: BTreeSet::new(),
            narrate: NarrateSession::default(),
        }
    }

    /// Returns the currently highlighted `(block_idx, sub_idx)` or `Some(None)` for the title while narrating.
    pub fn highlighted_target(&self) -> Option<Option<(usize, usize)>> {
        if self.narrate.state == NarratePlaybackState::Stopped {
            return None;
        }
        let seg_idx = self.narrate.current_segment?;
        let article = self.article.as_ref()?;
        let seg = article.narrate_segments.get(seg_idx)?;
        Some(seg.block_ref)
    }
}

/// Whether Print's "Simplify page" option is offered (`print.js:197`: `!this.isReader && this.isArticle`).
pub fn can_simplify_for_print(reader_available: bool, reader_active: bool) -> bool {
    !reader_active && reader_available
}

/// Escapes HTML text/attribute content safely for simplified print output.
fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

/// Renders a clean, self-contained, `@media print`-ready simplified HTML document for Print → "Simplify page" and
/// Save Simplified Page.
pub fn render_simplified_print_html(article: &ReaderArticle, settings: &ReaderSettings) -> String {
    let font_family = settings.font_type.as_str();
    let font_size = settings.font_size_px();
    let line_height = settings.line_height_ratio();
    let dir = if article.is_rtl() { "rtl" } else { "ltr" };
    let lang_attr = article
        .lang
        .as_deref()
        .map(|l| format!(" lang=\"{}\"", escape_html(l)))
        .unwrap_or_default();
    let title = escape_html(&article.title);
    let domain = escape_html(&article.display_domain);
    let url = escape_html(&article.url);
    let byline = article
        .byline
        .as_deref()
        .filter(|b| !b.is_empty())
        .map(|b| format!("<p class=\"reader-credits\">{}</p>", escape_html(b)))
        .unwrap_or_default();
    let read_time = escape_html(&article.reading_time_label);

    format!(
        r#"<!DOCTYPE html>
<html dir="{dir}"{lang_attr}>
<head>
<meta charset="utf-8">
<title>{title}</title>
<style>
@page {{ margin: 18mm; }}
body {{
  margin: 0 auto;
  padding: 24px 20px 48px;
  max-width: 42em;
  background: #ffffff;
  color: #15141a;
  font-family: {font_family};
  font-size: {font_size:.0}px;
  line-height: {line_height:.2};
}}
header {{ border-bottom: 1px solid #d7d7db; padding-bottom: 16px; margin-bottom: 24px; }}
.reader-domain {{ color: #0060df; text-decoration: none; font-size: 0.85em; }}
h1 {{ font-size: 1.8em; line-height: 1.25; margin: 10px 0 8px; }}
.reader-credits, .reader-time {{ color: #5b5b66; font-size: 0.85em; margin: 4px 0; }}
img {{ max-width: 100%; height: auto; page-break-inside: avoid; }}
blockquote {{ border-inline-start: 3px solid #5b5b66; margin: 16px 0; padding-inline-start: 16px; }}
pre, code {{ font-family: monospace; background: #f4f4f8; border-radius: 4px; }}
pre {{ padding: 12px 14px; overflow-x: auto; white-space: pre-wrap; }}
table {{ border-collapse: collapse; width: 100%; margin: 16px 0; }}
th, td {{ border: 1px solid #d7d7db; padding: 6px 10px; text-align: start; }}
@media print {{
  body {{ padding: 0; max-width: none; font-size: 11pt; }}
  a {{ color: #15141a; text-decoration: underline; }}
}}
</style>
</head>
<body>
<article dir="{dir}">
  <header>
    <a class="reader-domain" href="{url}">{domain}</a>
    <h1>{title}</h1>
    {byline}
    <p class="reader-time">{read_time}</p>
  </header>
  <main class="reader-content">
    {content}
  </main>
</article>
</body>
</html>
"#,
        content = article.content_html,
    )
}

/// Suggested `.html` filename for saving a simplified article.
pub fn suggested_simplified_filename(article: &ReaderArticle) -> String {
    let base: String = article
        .title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-");
    let trimmed = base.trim_matches(['-', '_']);
    let stem = if trimmed.is_empty() {
        "simplified-article"
    } else {
        trimmed
    };
    let short: String = stem.chars().take(64).collect();
    format!("{short}-simplified.html")
}

/// Typed core commands for Reader View typography, colour schemes, Read Aloud (Narrate), and Simplify Page.
#[derive(Clone, Debug, PartialEq)]
pub enum ReaderAction {
    /// Opens Reader View on `tab_id` (or the active tab).
    Open { tab_id: Option<TabId> },
    /// Closes Reader View on `tab_id` (or the active tab) and restores the page's saved scroll offset.
    Close { tab_id: Option<TabId> },
    /// Sets exact font size step (`1..=15`).
    SetFontSize { size: u8 },
    /// Adjusts font size by `delta` (`+1` or `-1`).
    ChangeFontSize { delta: i8 },
    /// Resets font size to default (`5` = `20px`).
    ResetFontSize,
    /// Sets font family (`sans-serif`, `serif`, `monospace`).
    SetFontType { font_type: ReaderFontType },
    /// Sets font weight (`light`, `regular`, `bold`).
    SetFontWeight { font_weight: ReaderFontWeight },
    /// Sets content width step (`1..=9`).
    SetContentWidth { width: u8 },
    /// Sets line spacing step (`1..=9`).
    SetLineHeight { line_height: u8 },
    /// Sets character spacing step (`1..=9`).
    SetCharacterSpacing { spacing: u8 },
    /// Sets word spacing step (`1..=9`).
    SetWordSpacing { spacing: u8 },
    /// Sets text alignment (`start`, `left`, `center`, `right`, `justify`).
    SetTextAlignment { alignment: ReaderTextAlignment },
    /// Resets all text & layout controls to Firefox defaults.
    ResetTextLayout,
    /// Sets active colour scheme (`auto`, `light`, `dark`, `sepia`, `contrast`, `gray`, `custom`).
    SetColorScheme { scheme: ReaderColorScheme },
    /// Switches between the Default presets tab and Custom colours tab.
    SelectColorTab { custom: bool },
    /// Updates one custom colour slot (`#RRGGBB`).
    SetCustomColor { slot: CustomColorSlot, hex: String },
    /// Resets custom colours to Firefox defaults.
    ResetCustomColors,
    /// Starts or pauses Read Aloud (Narrate) on `tab_id` (or active tab).
    NarrateToggle { tab_id: Option<TabId> },
    /// Starts or resumes Read Aloud from the current/first visible paragraph.
    NarratePlay { tab_id: Option<TabId> },
    /// Pauses Read Aloud while keeping the current paragraph highlighted.
    NarratePause { tab_id: Option<TabId> },
    /// Stops Read Aloud completely and clears the highlight.
    NarrateStop { tab_id: Option<TabId> },
    /// Skips to the next paragraph.
    NarrateNext { tab_id: Option<TabId> },
    /// Skips back (restarts current paragraph after `2000ms`, else jumps to previous paragraph).
    NarratePrev { tab_id: Option<TabId> },
    /// Sets Read Aloud speed (`-100..=100`, step `5`).
    NarrateSetRate { rate: i32 },
    /// Selects a Read Aloud voice ID (`"automatic"` for language default).
    NarrateSetVoice { voice_id: String, lang: Option<String> },
    /// Records the current Reader View vertical scroll offset so re-entering restores it.
    SetScroll { tab_id: Option<TabId>, scroll_y: f64 },
    /// Records a clicked link as visited in the reader session and opens it.
    OpenLink {
        tab_id: Option<TabId>,
        url: String,
        new_tab: bool,
    },
    /// Extracts/renders a simplified print-ready HTML page (`Print → Simplify page` / Save Simplified Page).
    SimplifyPage { tab_id: Option<TabId> },
}

impl ReaderAction {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Open { .. } => "reader.open",
            Self::Close { .. } => "reader.close",
            Self::SetFontSize { .. } => "reader.set_font_size",
            Self::ChangeFontSize { .. } => "reader.change_font_size",
            Self::ResetFontSize => "reader.reset_font_size",
            Self::SetFontType { .. } => "reader.set_font_type",
            Self::SetFontWeight { .. } => "reader.set_font_weight",
            Self::SetContentWidth { .. } => "reader.set_content_width",
            Self::SetLineHeight { .. } => "reader.set_line_height",
            Self::SetCharacterSpacing { .. } => "reader.set_character_spacing",
            Self::SetWordSpacing { .. } => "reader.set_word_spacing",
            Self::SetTextAlignment { .. } => "reader.set_text_alignment",
            Self::ResetTextLayout => "reader.reset_text_layout",
            Self::SetColorScheme { .. } => "reader.set_color_scheme",
            Self::SelectColorTab { .. } => "reader.select_color_tab",
            Self::SetCustomColor { .. } => "reader.set_custom_color",
            Self::ResetCustomColors => "reader.reset_custom_colors",
            Self::NarrateToggle { .. } => "reader.narrate.toggle",
            Self::NarratePlay { .. } => "reader.narrate.play",
            Self::NarratePause { .. } => "reader.narrate.pause",
            Self::NarrateStop { .. } => "reader.narrate.stop",
            Self::NarrateNext { .. } => "reader.narrate.next",
            Self::NarratePrev { .. } => "reader.narrate.prev",
            Self::NarrateSetRate { .. } => "reader.narrate.set_rate",
            Self::NarrateSetVoice { .. } => "reader.narrate.set_voice",
            Self::SetScroll { .. } => "reader.set_scroll",
            Self::OpenLink { .. } => "reader.open_link",
            Self::SimplifyPage { .. } => "reader.simplify_page",
        }
    }

    pub fn from_name_and_args(
        name: &str,
        args: &[(String, String)],
    ) -> Result<Option<Self>, crate::commands::CommandError> {
        use crate::commands::CommandError;
        let find = |key: &str| args.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        let opt_tab = || -> Result<Option<TabId>, CommandError> {
            match find("tab_id") {
                Some(raw) if !raw.trim().is_empty() => {
                    raw.trim()
                        .parse::<u64>()
                        .map(|id| Some(TabId(id)))
                        .map_err(|_| CommandError::InvalidArgument {
                            command: name.to_string(),
                            message: format!("invalid tab_id `{raw}`"),
                        })
                }
                _ => Ok(None),
            }
        };
        let req_str = |key: &str| -> Result<&str, CommandError> {
            find(key).ok_or_else(|| CommandError::InvalidArgument {
                command: name.to_string(),
                message: format!("missing required argument `{key}`"),
            })
        };
        let parse_u8 = |key: &str| -> Result<u8, CommandError> {
            let raw = req_str(key)?;
            raw.trim().parse::<u8>().map_err(|_| CommandError::InvalidArgument {
                command: name.to_string(),
                message: format!("invalid integer `{raw}` for `{key}`"),
            })
        };

        let action = match name {
            "reader.open" => Self::Open { tab_id: opt_tab()? },
            "reader.close" => Self::Close { tab_id: opt_tab()? },
            "reader.set_font_size" => Self::SetFontSize {
                size: parse_u8("size")?,
            },
            "reader.change_font_size" => {
                let raw = req_str("delta")?;
                let delta = raw.trim().parse::<i8>().map_err(|_| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("invalid delta `{raw}`"),
                })?;
                Self::ChangeFontSize { delta }
            }
            "reader.reset_font_size" => Self::ResetFontSize,
            "reader.set_font_type" => {
                let raw = req_str("font_type")?;
                let font_type = ReaderFontType::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("invalid font_type `{raw}`"),
                })?;
                Self::SetFontType { font_type }
            }
            "reader.set_font_weight" => {
                let raw = req_str("font_weight")?;
                let font_weight = ReaderFontWeight::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("invalid font_weight `{raw}`"),
                })?;
                Self::SetFontWeight { font_weight }
            }
            "reader.set_content_width" => Self::SetContentWidth {
                width: parse_u8("width")?,
            },
            "reader.set_line_height" => Self::SetLineHeight {
                line_height: parse_u8("line_height")?,
            },
            "reader.set_character_spacing" => Self::SetCharacterSpacing {
                spacing: parse_u8("spacing")?,
            },
            "reader.set_word_spacing" => Self::SetWordSpacing {
                spacing: parse_u8("spacing")?,
            },
            "reader.set_text_alignment" => {
                let raw = req_str("alignment")?;
                let alignment = ReaderTextAlignment::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("invalid alignment `{raw}`"),
                })?;
                Self::SetTextAlignment { alignment }
            }
            "reader.reset_text_layout" => Self::ResetTextLayout,
            "reader.set_color_scheme" => {
                let raw = req_str("scheme")?;
                let scheme = ReaderColorScheme::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("invalid colour scheme `{raw}`"),
                })?;
                Self::SetColorScheme { scheme }
            }
            "reader.select_color_tab" => {
                let custom = find("custom").is_some_and(|v| matches!(v, "true" | "1" | "custom"));
                Self::SelectColorTab { custom }
            }
            "reader.set_custom_color" => {
                let slot_raw = req_str("slot")?;
                let slot = CustomColorSlot::parse(slot_raw).ok_or_else(|| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("invalid colour slot `{slot_raw}`"),
                })?;
                let hex = req_str("hex")?.to_string();
                Self::SetCustomColor { slot, hex }
            }
            "reader.reset_custom_colors" => Self::ResetCustomColors,
            "reader.narrate.toggle" => Self::NarrateToggle { tab_id: opt_tab()? },
            "reader.narrate.play" => Self::NarratePlay { tab_id: opt_tab()? },
            "reader.narrate.pause" => Self::NarratePause { tab_id: opt_tab()? },
            "reader.narrate.stop" => Self::NarrateStop { tab_id: opt_tab()? },
            "reader.narrate.next" => Self::NarrateNext { tab_id: opt_tab()? },
            "reader.narrate.prev" => Self::NarratePrev { tab_id: opt_tab()? },
            "reader.narrate.set_rate" => {
                let raw = req_str("rate")?;
                let rate = raw.trim().parse::<i32>().map_err(|_| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("invalid rate `{raw}`"),
                })?;
                Self::NarrateSetRate { rate }
            }
            "reader.narrate.set_voice" => Self::NarrateSetVoice {
                voice_id: req_str("voice_id")?.to_string(),
                lang: find("lang").map(str::to_string),
            },
            "reader.set_scroll" => {
                let raw = req_str("scroll_y")?;
                let scroll_y = raw.trim().parse::<f64>().map_err(|_| CommandError::InvalidArgument {
                    command: name.to_string(),
                    message: format!("invalid scroll_y `{raw}`"),
                })?;
                Self::SetScroll {
                    tab_id: opt_tab()?,
                    scroll_y,
                }
            }
            "reader.open_link" => Self::OpenLink {
                tab_id: opt_tab()?,
                url: req_str("url")?.to_string(),
                new_tab: find("new_tab").is_some_and(|v| v == "true" || v == "1"),
            },
            "reader.simplify_page" => Self::SimplifyPage { tab_id: opt_tab()? },
            _ => return Ok(None),
        };
        Ok(Some(action))
    }

    pub fn descriptors() -> Vec<crate::commands::CommandDescriptor> {
        use crate::commands::{ArgumentSchema, ArgumentType, CommandDescriptor};
        let d = |name: &str, title: &str, description: &str, arguments: Vec<ArgumentSchema>| CommandDescriptor {
            name: name.to_string(),
            title: title.to_string(),
            description: description.to_string(),
            arguments,
        };
        vec![
            d(
                "reader.open",
                "Enter Reader View",
                "Extract and display the active page in Reader View",
                vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
            ),
            d(
                "reader.close",
                "Close Reader View",
                "Close Reader View and return to the original page",
                vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
            ),
            d(
                "reader.set_font_size",
                "Reader: Set Text Size",
                "Set Reader View text size step (1–15)",
                vec![ArgumentSchema::new(
                    "size",
                    ArgumentType::Integer,
                    true,
                    "Size step (1–15)",
                )],
            ),
            d(
                "reader.change_font_size",
                "Reader: Adjust Text Size",
                "Increase or decrease Reader View text size",
                vec![ArgumentSchema::new(
                    "delta",
                    ArgumentType::Integer,
                    true,
                    "Signed step delta",
                )],
            ),
            d(
                "reader.reset_font_size",
                "Reader: Reset Text Size",
                "Reset Reader View text size to default (20 px)",
                Vec::new(),
            ),
            d(
                "reader.set_font_type",
                "Reader: Set Font Family",
                "Choose Sans-serif, Serif, or Monospace for Reader View",
                vec![ArgumentSchema::new(
                    "font_type",
                    ArgumentType::String,
                    true,
                    "sans-serif, serif, or monospace",
                )],
            ),
            d(
                "reader.set_font_weight",
                "Reader: Set Font Weight",
                "Choose Light, Regular, or Bold font weight for Reader View",
                vec![ArgumentSchema::new(
                    "font_weight",
                    ArgumentType::String,
                    true,
                    "light, regular, or bold",
                )],
            ),
            d(
                "reader.set_content_width",
                "Reader: Set Content Width",
                "Set Reader View column width step (1–9)",
                vec![ArgumentSchema::new(
                    "width",
                    ArgumentType::Integer,
                    true,
                    "Width step (1–9)",
                )],
            ),
            d(
                "reader.set_line_height",
                "Reader: Set Line Spacing",
                "Set Reader View line spacing step (1–9)",
                vec![ArgumentSchema::new(
                    "line_height",
                    ArgumentType::Integer,
                    true,
                    "Line height step (1–9)",
                )],
            ),
            d(
                "reader.set_character_spacing",
                "Reader: Set Character Spacing",
                "Set Reader View character spacing step (1–9)",
                vec![ArgumentSchema::new(
                    "spacing",
                    ArgumentType::Integer,
                    true,
                    "Character spacing step (1–9)",
                )],
            ),
            d(
                "reader.set_word_spacing",
                "Reader: Set Word Spacing",
                "Set Reader View word spacing step (1–9)",
                vec![ArgumentSchema::new(
                    "spacing",
                    ArgumentType::Integer,
                    true,
                    "Word spacing step (1–9)",
                )],
            ),
            d(
                "reader.set_text_alignment",
                "Reader: Set Text Alignment",
                "Align Reader View text left, center, right, or justified",
                vec![ArgumentSchema::new(
                    "alignment",
                    ArgumentType::String,
                    true,
                    "start, left, center, right, or justify",
                )],
            ),
            d(
                "reader.reset_text_layout",
                "Reader: Reset Text and Layout",
                "Reset all Reader View typography and layout controls to defaults",
                Vec::new(),
            ),
            d(
                "reader.set_color_scheme",
                "Reader: Set Colour Theme",
                "Choose Auto, Light, Dark, Sepia, Contrast, Gray, or Custom theme for Reader View",
                vec![ArgumentSchema::new("scheme", ArgumentType::String, true, "Theme name")],
            ),
            d(
                "reader.select_color_tab",
                "Reader: Switch Theme Tab",
                "Switch between preset and custom Reader View colours",
                vec![ArgumentSchema::new(
                    "custom",
                    ArgumentType::Bool,
                    true,
                    "Select Custom tab",
                )],
            ),
            d(
                "reader.set_custom_color",
                "Reader: Set Custom Colour",
                "Set a custom colour slot in Reader View",
                vec![
                    ArgumentSchema::new("slot", ArgumentType::String, true, "Colour slot"),
                    ArgumentSchema::new("hex", ArgumentType::String, true, "Hex colour (#RRGGBB)"),
                ],
            ),
            d(
                "reader.reset_custom_colors",
                "Reader: Reset Custom Colours",
                "Reset Reader View custom colours to defaults",
                Vec::new(),
            ),
            d(
                "reader.narrate.toggle",
                "Reader: Read Aloud (Play/Pause)",
                "Start or pause Read Aloud narration in Reader View",
                vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
            ),
            d(
                "reader.narrate.play",
                "Reader: Start Read Aloud",
                "Start or resume Read Aloud narration",
                vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
            ),
            d(
                "reader.narrate.pause",
                "Reader: Pause Read Aloud",
                "Pause Read Aloud narration",
                vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
            ),
            d(
                "reader.narrate.stop",
                "Reader: Stop Read Aloud",
                "Stop Read Aloud narration and clear the highlight",
                vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
            ),
            d(
                "reader.narrate.next",
                "Reader: Next Paragraph",
                "Skip Read Aloud forward to the next paragraph",
                vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
            ),
            d(
                "reader.narrate.prev",
                "Reader: Previous Paragraph",
                "Skip Read Aloud back to the start of the current or previous paragraph",
                vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
            ),
            d(
                "reader.narrate.set_rate",
                "Reader: Set Read Aloud Speed",
                "Set Read Aloud speed (-100 to 100)",
                vec![ArgumentSchema::new(
                    "rate",
                    ArgumentType::Integer,
                    true,
                    "Speed (-100..100)",
                )],
            ),
            d(
                "reader.narrate.set_voice",
                "Reader: Set Read Aloud Voice",
                "Select a Read Aloud synthesis voice",
                vec![
                    ArgumentSchema::new("voice_id", ArgumentType::String, true, "Voice identifier or automatic"),
                    ArgumentSchema::new("lang", ArgumentType::String, false, "Language tag"),
                ],
            ),
            d(
                "reader.set_scroll",
                "Reader: Record Scroll Offset",
                "Save Reader View scroll offset for this tab",
                vec![
                    ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab"),
                    ArgumentSchema::new("scroll_y", ArgumentType::Float, true, "Scroll offset in pixels"),
                ],
            ),
            d(
                "reader.open_link",
                "Reader: Open Article Link",
                "Open a link from Reader View and record it as visited",
                vec![
                    ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab"),
                    ArgumentSchema::new("url", ArgumentType::String, true, "Link URL"),
                    ArgumentSchema::new("new_tab", ArgumentType::Bool, false, "Open in a new tab"),
                ],
            ),
            d(
                "reader.simplify_page",
                "Save Simplified Page",
                "Extract a clean print-ready simplified version of the article",
                vec![ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Target tab")],
            ),
        ]
    }
}

/// Sample English article with rich typography blocks + inline SVG diagram for gallery fixtures and unit tests.
pub fn sample_article_english() -> ReaderArticle {
    use base64::Engine as _;

    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="640" height="240" viewBox="0 0 640 240">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0%" stop-color="#1e293b"/>
      <stop offset="100%" stop-color="#334155"/>
    </linearGradient>
  </defs>
  <rect width="640" height="240" rx="14" fill="url(#bg)"/>
  <circle cx="150" cy="120" r="52" fill="#82aaff" fill-opacity="0.28" stroke="#82aaff" stroke-width="3"/>
  <circle cx="320" cy="120" r="52" fill="#c3e88d" fill-opacity="0.28" stroke="#c3e88d" stroke-width="3"/>
  <circle cx="490" cy="120" r="52" fill="#ffc777" fill-opacity="0.28" stroke="#ffc777" stroke-width="3"/>
  <path d="M206 120H264M376 120H434" stroke="#e2e8f0" stroke-width="2.5" stroke-linecap="round"/>
  <text x="150" y="125" text-anchor="middle" fill="#f8fafc" font-family="sans-serif" font-size="14" font-weight="600">Parse</text>
  <text x="320" y="125" text-anchor="middle" fill="#f8fafc" font-family="sans-serif" font-size="14" font-weight="600">Format</text>
  <text x="490" y="125" text-anchor="middle" fill="#f8fafc" font-family="sans-serif" font-size="14" font-weight="600">Narrate</text>
</svg>"##;
    let svg_b64 = base64::engine::general_purpose::STANDARD.encode(svg.as_bytes());

    let run = |text: &str| ReaderExtractedRun {
        text: text.to_string(),
        ..Default::default()
    };

    let blocks = vec![
        ReaderExtractedBlock::Paragraph {
            runs: vec![
                run("Long-form reading on the web is often interrupted by sticky banners, autoplay widgets, and crowded sidebars. "),
                ReaderExtractedRun {
                    text: "Reader View".to_string(),
                    bold: true,
                    ..Default::default()
                },
                run(" extracts the main body of an article with Mozilla Readability so you can read comfortably with typography, spacing, and colour schemes tuned to your eyes."),
            ],
        },
        ReaderExtractedBlock::Heading {
            level: 2,
            runs: vec![run("Typography That Adapts to the Reader")],
        },
        ReaderExtractedBlock::Paragraph {
            runs: vec![
                run("Switching between "),
                ReaderExtractedRun {
                    text: "Sans-serif".to_string(),
                    italic: true,
                    ..Default::default()
                },
                run(", "),
                ReaderExtractedRun {
                    text: "Serif".to_string(),
                    italic: true,
                    ..Default::default()
                },
                run(", and "),
                ReaderExtractedRun {
                    text: "Monospace".to_string(),
                    code: true,
                    ..Default::default()
                },
                run(" takes one click, and every adjustment to text size, measure, line height, and character or word spacing persists automatically. Follow "),
                ReaderExtractedRun {
                    text: "the typography specification".to_string(),
                    link: Some("https://example.org/typography".to_string()),
                    ..Default::default()
                },
                run(" for details."),
            ],
        },
        ReaderExtractedBlock::Image {
            src: "https://example.org/assets/reader-pipeline.svg".to_string(),
            alt: "Three-stage Reader View pipeline: Parse, Format, Narrate".to_string(),
            caption: Some("Figure 1: Readability extraction, Liquid Glass typography controls, and Read Aloud narration.".to_string()),
            width: 640,
            height: 240,
            data_base64: Some(svg_b64),
            mime: Some("image/svg+xml".to_string()),
        },
        ReaderExtractedBlock::Blockquote {
            paragraphs: vec![vec![run(
                "Good typography is invisible until it is missing: generous line height, calm contrast, and a comfortable line measure let the ideas take centre stage.",
            )]],
        },
        ReaderExtractedBlock::List {
            ordered: false,
            start: 1,
            items: vec![
                vec![run("Six preset colour schemes — Auto, Light, Dark, Sepia, Contrast, and Gray — plus a full Custom palette.")],
                vec![run("Read Aloud narration with adjustable speed, voice selection, skip controls, and live paragraph highlighting.")],
                vec![run("Closing Reader View returns immediately to the original page at the exact scroll position you left.")],
            ],
        },
        ReaderExtractedBlock::CodeBlock {
            code: "const article = new Readability(document.cloneNode(true)).parse();\nconsole.log(article.title, article.length);".to_string(),
            language: Some("javascript".to_string()),
        },
        ReaderExtractedBlock::Table {
            headers: vec!["Control".to_string(), "Default".to_string(), "Range".to_string()],
            rows: vec![
                vec!["Text size".to_string(), "20 px (step 5)".to_string(), "12 px – 128 px".to_string()],
                vec!["Content width".to_string(), "30 em (step 3)".to_string(), "20 em – 60 em".to_string()],
                vec!["Line spacing".to_string(), "1.6 em (step 4)".to_string(), "1.0 em – 2.6 em".to_string()],
            ],
        },
    ];

    ReaderArticle::build(
        "https://www.example.org/articles/calm-reading-on-the-web".to_string(),
        "Designing Calm, Distraction-Free Reading on the Modern Web".to_string(),
        Some("By Ada Lovelace & Grace Hopper".to_string()),
        Some("Example Journal".to_string()),
        Some(
            "How Readability extraction and tailored typography make long-form articles effortless to read."
                .to_string(),
        ),
        Some("ltr".to_string()),
        Some("en".to_string()),
        2850,
        "<p>Long-form reading on the web is often interrupted by sticky banners.</p>".to_string(),
        blocks,
        false,
    )
}

/// Sample RTL Arabic article for gallery fixtures and RTL tests.
pub fn sample_article_rtl() -> ReaderArticle {
    let run = |text: &str| ReaderExtractedRun {
        text: text.to_string(),
        ..Default::default()
    };
    let blocks = vec![
        ReaderExtractedBlock::Paragraph {
            runs: vec![run(
                "يوفر وضع القراءة تجربة قراءة هادئة وخالية من المشتتات على الويب الحديث، مع دعم كامل للنصوص المكتوبة من اليمين إلى اليسار وتخصيص كامل للخطوط والألوان وتباعد الأسطر.",
            )],
        },
        ReaderExtractedBlock::Heading {
            level: 2,
            runs: vec![run("تنسيق مريح للنصوص العربية")],
        },
        ReaderExtractedBlock::Paragraph {
            runs: vec![run(
                "عند فتح مقال باللغة العربية أو العبرية أو الفارسية، يكتشف المتصفح اتجاه النص تلقائياً ويضبط المحاذاة الافتراضية إلى اليمين مع عكس شريط الأدوات العائم ليظل مريحاً للعين.",
            )],
        },
        ReaderExtractedBlock::Blockquote {
            paragraphs: vec![vec![run(
                "الوضوح في الطباعة والتباين المدروس يجعل القراءة الطويلة متعة حقيقية في كل الأوقات.",
            )]],
        },
    ];
    ReaderArticle::build(
        "https://www.arabic.example.org/articles/calm-reading".to_string(),
        "القراءة الهادئة وتصميم النصوص العربية على الويب".to_string(),
        Some("بقلم فريق التصميم".to_string()),
        Some("مجلة الويب".to_string()),
        None,
        Some("rtl".to_string()),
        Some("ar".to_string()),
        1420,
        "<p>يوفر وضع القراءة تجربة قراءة هادئة.</p>".to_string(),
        blocks,
        false,
    )
}

/// Sample system voices for gallery Narrate fixtures.
pub fn sample_tts_voices() -> Vec<crate::tts::TtsVoice> {
    vec![
        crate::tts::TtsVoice {
            id: "english-us".to_string(),
            name: "English (United States)".to_string(),
            lang: "en-US".to_string(),
            is_default: true,
        },
        crate::tts::TtsVoice {
            id: "english-gb".to_string(),
            name: "English (United Kingdom)".to_string(),
            lang: "en-GB".to_string(),
            is_default: false,
        },
        crate::tts::TtsVoice {
            id: "arabic".to_string(),
            name: "Arabic".to_string(),
            lang: "ar".to_string(),
            is_default: false,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_size_steps_match_firefox_formula() {
        assert_eq!(font_size_to_px(1), 12.0);
        assert_eq!(font_size_to_px(5), 20.0);
        assert_eq!(font_size_to_px(9), 28.0);
        assert_eq!(font_size_to_px(10), 32.0);
        assert_eq!(font_size_to_px(11), 40.0);
        assert_eq!(font_size_to_px(12), 56.0);
        assert_eq!(font_size_to_px(13), 72.0);
        assert_eq!(font_size_to_px(14), 96.0);
        assert_eq!(font_size_to_px(15), 128.0);
        // Out-of-bounds steps clamp cleanly.
        assert_eq!(font_size_to_px(0), 12.0);
        assert_eq!(font_size_to_px(99), 128.0);
    }

    #[test]
    fn layout_formulas_and_defaults_match_firefox() {
        let s = ReaderSettings::default();
        assert_eq!(s.font_size, 5);
        assert_eq!(s.font_size_px(), 20.0);
        assert_eq!(s.font_type, ReaderFontType::SansSerif);
        assert_eq!(s.font_weight, ReaderFontWeight::Regular);
        assert_eq!(s.content_width, 3);
        assert!((s.content_width_em() - 30.0).abs() < 0.001);
        assert_eq!(s.line_height, 4);
        assert!((s.line_height_ratio() - 1.6).abs() < 0.001);
        assert_eq!(s.character_spacing, 1);
        assert!((s.letter_spacing_em() - 0.0).abs() < 0.001);
        assert_eq!(s.word_spacing, 1);
        assert!((s.word_spacing_em() - 0.0).abs() < 0.001);
        assert_eq!(s.text_alignment, ReaderTextAlignment::Start);
        assert_eq!(s.color_scheme, ReaderColorScheme::Auto);

        let max_s = ReaderSettings {
            content_width: 9,
            line_height: 9,
            character_spacing: 9,
            word_spacing: 9,
            ..Default::default()
        };
        assert!((max_s.content_width_em() - 60.0).abs() < 0.001);
        assert!((max_s.line_height_ratio() - 2.6).abs() < 0.001);
        assert!((max_s.letter_spacing_em() - 0.24).abs() < 0.001);
        assert!((max_s.word_spacing_em() - 0.40).abs() < 0.001);
    }

    #[test]
    fn narrate_speed_multiplier_matches_firefox_formula() {
        assert!((narrate_rate_to_multiplier(-100) - 0.5).abs() < 0.001);
        assert!((narrate_rate_to_multiplier(0) - 1.0).abs() < 0.001);
        assert!((narrate_rate_to_multiplier(100) - 2.0).abs() < 0.001);
        assert!((narrate_rate_to_multiplier(50) - 1.5).abs() < 0.001);
    }

    #[test]
    fn reading_time_and_host_stripping_match_firefox() {
        assert_eq!(strip_host("www.example.org"), "example.org");
        assert_eq!(strip_host("m.wikipedia.org"), "wikipedia.org");
        assert_eq!(strip_host("mobile.nytimes.com"), "nytimes.com");
        assert_eq!(strip_host("blog.example.org"), "blog.example.org");

        // English: cpm=987, variance=118 => low=869, high=1105.
        // 2850 chars => fast=ceil(2850/1105)=3, slow=ceil(2850/869)=4 => "3–4 minutes".
        let (fast, slow) = estimate_reading_time_mins(2850, Some("en"));
        assert_eq!((fast, slow), (3, 4));
        assert_eq!(format_reading_time(fast, slow), "3–4 minutes");
        assert_eq!(format_reading_time(1, 1), "1 minute");
        assert_eq!(format_reading_time(120, 180), "2–3 hours");

        // Japanese reads fewer characters per minute (cpm=357).
        let (ja_fast, ja_slow) = estimate_reading_time_mins(1000, Some("ja-JP"));
        assert!(ja_slow > slow || ja_fast >= 3);
    }

    #[test]
    fn simplify_page_rules_and_html_output() {
        assert!(can_simplify_for_print(true, false));
        assert!(!can_simplify_for_print(true, true));
        assert!(!can_simplify_for_print(false, false));

        let article = sample_article_english();
        let html = render_simplified_print_html(&article, &ReaderSettings::default());
        assert!(html.contains("@media print"));
        assert!(html.contains(&article.title));
        assert!(html.contains("example.org"));
        assert!(html.contains("3–4 minutes"));

        let rtl = sample_article_rtl();
        let rtl_html = render_simplified_print_html(&rtl, &ReaderSettings::default());
        assert!(rtl_html.contains("dir=\"rtl\""));
        assert!(rtl_html.contains("lang=\"ar\""));
    }

    #[test]
    fn custom_colors_validation_and_palette_resolution() {
        let mut custom = ReaderCustomColors::default();
        assert!(!custom.is_modified());
        assert!(custom.set(CustomColorSlot::Background, "#102030".to_string()));
        assert!(custom.is_modified());
        assert!(!custom.set(CustomColorSlot::Background, "not-a-color".to_string()));

        let pal = resolve_reader_palette(ReaderColorScheme::Custom, false, &custom);
        assert_eq!(pal.background, (0x10, 0x20, 0x30));
        assert!(pal.is_dark);

        let sepia = resolve_reader_palette(ReaderColorScheme::Sepia, true, &custom);
        assert_eq!(sepia.background, (244, 236, 216));
        assert_eq!(sepia.foreground, (91, 70, 54));

        let auto_dark = resolve_reader_palette(ReaderColorScheme::Auto, true, &custom);
        let auto_light = resolve_reader_palette(ReaderColorScheme::Auto, false, &custom);
        assert!(auto_dark.is_dark);
        assert!(!auto_light.is_dark);
    }

    #[test]
    fn narrate_segments_cover_title_headings_paragraphs_quotes_lists_and_captions() {
        let article = sample_article_english();
        assert!(!article.narrate_segments.is_empty());
        assert_eq!(article.narrate_segments[0].block_ref, None);
        assert_eq!(article.narrate_segments[0].text, article.title);
        // Should include body paragraphs, heading, image caption, blockquote, and list items.
        assert!(article.narrate_segments.len() >= 7);
    }
}
