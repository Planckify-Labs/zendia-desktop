/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Full Firefox Remote Debugging Protocol (RDP) session client for Zendia's native docked Developer Tools.
//!
//! Connects directly to Ladybird's built-in `LibDevTools::DevToolsServer` TCP socket (`127.0.0.1:<port>`) on a
//! dedicated background thread and maintains a live snapshot across all seven native panels:
//! - **Inspector:** DOM tree, live mutations, Element Picker (`WalkerActor.pick`), DOM editing (`setOuterHTML`,
//!   `modifyAttributes`, `editTagName`, `setNodeValue`, `duplicateNode`, `insertAdjacentHTML`, `removeNode`),
//!   applied & computed CSS, box model, Flexbox/Grid highlighters, and used fonts.
//! - **Console:** Live `console-message`/`error-message` stream with stack traces, expandable `ObjectActor` grips,
//!   context-aware `evaluateJSAsync` (including paused debugger frames), and `ConsoleActor.autocomplete`.
//! - **Debugger:** `ThreadActor`, `SourceActor`, `BreakpointListActor`, `DebuggerFrameActor`, `EnvironmentActor`,
//!   and `ThreadConfigurationActor` (sources, breakable lines, breakpoints, pause/resume/step, call stack, scopes).
//! - **Network:** Requests, status, headers, postData, response body, and `getEventTimings` waterfall breakdown.
//! - **Style Editor:** `StyleSheetsActor` listing and source viewing (`getText`).
//! - **Storage:** `CookiesActor`, `StorageActor` (`localStorage`/`sessionStorage`), and `IndexedDBActor` with full
//!   add, edit, delete, clear, and IndexedDB drill-down.
//! - **Accessibility:** `ParentAccessibilityActor`, `AccessibilityActor`, `AccessibilityWalkerActor`, and
//!   `AccessibilityNodeActor` tree, hydration properties, and jump-to-DOM-node.

use crate::devtools_network::{read_rdp_packet, write_rdp_packet};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{self, BufReader, Read};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const CONNECT_MAX_ATTEMPTS: usize = 12;
const CONNECT_RETRY_DELAY: Duration = Duration::from_millis(85);
const POLL_TIMEOUT: Duration = Duration::from_millis(30);
const MAX_CONSOLE_ENTRIES: usize = 600;
const MAX_NETWORK_ENTRIES: usize = 500;
const MAX_BODY_PREVIEW_CHARS: usize = 96 * 1024;

/// Connection lifecycle state of the native docked DevTools RDP session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DevToolsConnectionState {
    #[default]
    Disconnected,
    Connecting,
    Connected,
    Error(String),
}

/// One serialized DOM node from `WalkerActor`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DomNode {
    pub actor: String,
    pub node_type: u16,
    pub node_name: String,
    pub display_name: String,
    pub node_value: Option<String>,
    pub short_value: Option<String>,
    pub attrs: Vec<(String, String)>,
    pub num_children: usize,
    pub parent: Option<String>,
    pub is_displayed: bool,
    pub is_shadow_root: bool,
}

impl DomNode {
    pub fn from_rdp(val: &Value) -> Option<Self> {
        let actor = val.get("actor").and_then(Value::as_str)?.to_string();
        let node_type = val.get("nodeType").and_then(Value::as_u64).unwrap_or(1) as u16;
        let node_name = val
            .get("nodeName")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let display_name = val
            .get("displayName")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| node_name.to_ascii_lowercase());
        let node_value = val.get("nodeValue").and_then(Value::as_str).map(ToString::to_string);
        let short_value = val.get("shortValue").and_then(Value::as_str).map(ToString::to_string);
        let attrs = val
            .get("attrs")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| {
                        let name = a.get("name").and_then(Value::as_str)?.to_string();
                        let value = a.get("value").and_then(Value::as_str).unwrap_or_default().to_string();
                        Some((name, value))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let num_children = val.get("numChildren").and_then(Value::as_u64).unwrap_or(0) as usize;
        let parent = val.get("parent").and_then(Value::as_str).map(ToString::to_string);
        let is_displayed = val.get("isDisplayed").and_then(Value::as_bool).unwrap_or(true);
        let is_shadow_root = val.get("isShadowRoot").and_then(Value::as_bool).unwrap_or(false);
        Some(Self {
            actor,
            node_type,
            node_name,
            display_name,
            node_value,
            short_value,
            attrs,
            num_children,
            parent,
            is_displayed,
            is_shadow_root,
        })
    }

    pub fn summary(&self) -> String {
        match self.node_type {
            3 => {
                let text = self
                    .short_value
                    .as_deref()
                    .or(self.node_value.as_deref())
                    .unwrap_or("")
                    .trim();
                if text.is_empty() {
                    "\"\"".to_string()
                } else {
                    let preview: String = text.chars().take(64).collect();
                    if text.chars().count() > 64 {
                        format!("\"{preview}…\"")
                    } else {
                        format!("\"{preview}\"")
                    }
                }
            }
            8 => {
                let text = self
                    .short_value
                    .as_deref()
                    .or(self.node_value.as_deref())
                    .unwrap_or("")
                    .trim();
                format!("<!-- {} -->", text.chars().take(52).collect::<String>())
            }
            9 => "#document".to_string(),
            10 => format!("<!DOCTYPE {}>", self.node_name),
            _ => {
                let mut out = format!("<{}", self.display_name);
                for (k, v) in self.attrs.iter().take(4) {
                    let val: String = v.chars().take(36).collect();
                    out.push_str(&format!(" {k}=\"{val}\""));
                }
                if self.attrs.len() > 4 {
                    out.push_str(" …");
                }
                out.push('>');
                out
            }
        }
    }

    /// Builds a short CSS-like breadcrumb label (`div#app.hero-card`).
    pub fn breadcrumb_label(&self) -> String {
        match self.node_type {
            9 => "#document".to_string(),
            3 => "#text".to_string(),
            8 => "<!-- -->".to_string(),
            _ => {
                let mut out = self.display_name.clone();
                if let Some((_, id)) = self.attrs.iter().find(|(k, _)| k == "id")
                    && !id.is_empty()
                {
                    out.push('#');
                    out.push_str(id);
                }
                if let Some((_, cls)) = self.attrs.iter().find(|(k, _)| k == "class") {
                    for part in cls.split_whitespace().take(2) {
                        out.push('.');
                        out.push_str(part);
                    }
                }
                out
            }
        }
    }

    /// Returns the element's current inline `style` attribute value, if any.
    pub fn inline_style_attr(&self) -> &str {
        self.attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("style"))
            .map(|(_, v)| v.as_str())
            .unwrap_or("")
    }
}

/// One CSS declaration inside an applied rule.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CssDeclaration {
    pub name: String,
    pub value: String,
    pub important: bool,
    pub valid: bool,
}

/// One CSS style rule applied to the selected DOM element.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppliedStyleRule {
    pub actor: String,
    pub selector: String,
    pub source: String,
    pub is_inline: bool,
    pub is_system: bool,
    pub inherited_from: Option<String>,
    pub declarations: Vec<CssDeclaration>,
}

/// Box-model metrics returned by `PageStyleActor::getLayout`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoxModelLayout {
    pub width: String,
    pub height: String,
    pub display: String,
    pub position: String,
    pub box_sizing: String,
    pub float: String,
    pub line_height: String,
    pub z_index: String,
    pub margin: [String; 4],
    pub border: [String; 4],
    pub padding: [String; 4],
}

/// Used font face returned by `PageStyleActor::getUsedFontFaces`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsedFontFace {
    pub name: String,
    pub css_family: String,
    pub weight: String,
    pub style: String,
}

/// Flexbox/Grid container entry discovered by `LayoutInspectorActor`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LayoutOverlayItem {
    pub actor: String,
    pub node_actor: String,
    pub label: String,
    pub kind: &'static str, // "flex" | "grid"
    pub active: bool,
}

/// Severity / origin of a Console entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConsoleLevel {
    #[default]
    Log,
    Info,
    Warn,
    Error,
    Debug,
    Input,
    Result,
}

impl ConsoleLevel {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "warn" | "warning" => Self::Warn,
            "error" | "exception" | "assert" | "logpointerror" => Self::Error,
            "info" => Self::Info,
            "debug" | "trace" => Self::Debug,
            _ => Self::Log,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Log => "log",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
            Self::Debug => "debug",
            Self::Input => "›",
            Self::Result => "←",
        }
    }
}

/// One frame in a console error/trace stack trace.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StackFrame {
    pub function_name: String,
    pub filename: String,
    pub line: u32,
    pub column: u32,
}

/// A serialized JS property returned by `ObjectActor::prototypeAndProperties`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ObjectProperty {
    pub name: String,
    pub preview: String,
    pub object_actor: Option<String>,
    pub is_prototype: bool,
}

/// One line in the DevTools Console panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsoleEntry {
    pub id: u64,
    pub level: ConsoleLevel,
    pub text: String,
    pub source: Option<String>,
    pub object_actors: Vec<(String, String)>, // (actor, preview label)
    pub stacktrace: Vec<StackFrame>,
}

/// JavaScript source reported by `SourceActor` / `ThreadActor::sources`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DebugSource {
    pub actor: String,
    pub url: String,
    pub display_name: String,
    pub introduction_type: String,
    pub is_inline: bool,
    pub start_line: u32,
}

/// Active breakpoint in `BreakpointListActor`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DebugBreakpoint {
    pub source_actor: String,
    pub source_url: String,
    pub line: u32,
}

/// One call stack frame returned by `ThreadActor::frames`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DebugFrame {
    pub actor: String,
    pub display_name: String,
    pub source_actor: String,
    pub line: u32,
    pub column: u32,
}

/// One lexical scope returned by `DebuggerFrameActor::getEnvironment`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DebugScope {
    pub title: String,
    pub bindings: Vec<ObjectProperty>,
}

/// Step/resume limit for `ThreadActor::resume`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumeLimit {
    Continue,
    StepOver,
    StepInto,
    StepOut,
}

impl ResumeLimit {
    pub fn rdp_type(self) -> Option<&'static str> {
        match self {
            Self::Continue => None,
            Self::StepOver => Some("next"),
            Self::StepInto => Some("step"),
            Self::StepOut => Some("finish"),
        }
    }
}

/// Timing phases returned by `NetworkEventActor::getEventTimings`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetworkTimings {
    pub blocked: i64,
    pub dns: i64,
    pub connect: i64,
    pub ssl: i64,
    pub send: i64,
    pub wait: i64,
    pub receive: i64,
    pub total_time: i64,
}

/// One captured network request in the DevTools Network panel.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NetworkEntry {
    pub actor: String,
    pub resource_id: u64,
    pub started_ms: i64,
    pub method: String,
    pub url: String,
    pub status: u16,
    pub status_text: String,
    pub mime_type: String,
    pub cause_type: String,
    pub is_xhr: bool,
    pub content_size: u64,
    pub transferred_size: u64,
    pub total_time_ms: u64,
    pub from_cache: bool,
    pub done: bool,
    pub request_headers: Vec<(String, String)>,
    pub response_headers: Vec<(String, String)>,
    pub request_body: Option<String>,
    pub response_body: Option<String>,
    pub response_is_base64: bool,
    pub timings: Option<NetworkTimings>,
    pub details_loaded: bool,
}

impl NetworkEntry {
    /// Classifies the request into Firefox Network Monitor's category pills.
    pub fn category(&self) -> &'static str {
        let mime = self.mime_type.to_ascii_lowercase();
        let cause = self.cause_type.to_ascii_lowercase();
        if self.is_xhr || cause == "xhr" || cause == "fetch" || mime.contains("json") {
            "xhr"
        } else if mime.contains("html") || cause == "document" {
            "html"
        } else if mime.contains("css") || cause == "stylesheet" || cause == "style" {
            "css"
        } else if mime.contains("javascript") || mime.contains("ecmascript") || cause == "script" {
            "js"
        } else if mime.starts_with("image/") || cause == "img" || cause == "image" {
            "images"
        } else if mime.starts_with("video/") || mime.starts_with("audio/") || cause == "media" {
            "media"
        } else if mime.contains("font") || cause == "font" {
            "fonts"
        } else {
            "other"
        }
    }

    /// Formats a ready-to-paste `curl` command matching Firefox's "Copy as cURL".
    pub fn to_curl(&self) -> String {
        let mut out = format!("curl '{}' -X {}", self.url.replace('\'', "'\\''"), self.method);
        for (k, v) in &self.request_headers {
            out.push_str(&format!(
                " -H '{}: {}'",
                k.replace('\'', "'\\''"),
                v.replace('\'', "'\\''")
            ));
        }
        if let Some(ref body) = self.request_body
            && !body.is_empty()
        {
            out.push_str(&format!(" --data-raw '{}'", body.replace('\'', "'\\''")));
        }
        out
    }
}

/// One stylesheet reported by `FrameActor` (`"stylesheet"` resource).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StyleSheetInfo {
    pub resource_id: String,
    pub href: Option<String>,
    pub title: Option<String>,
    pub display_name: String,
    pub rule_count: usize,
    pub system: bool,
    pub disabled: bool,
}

/// Kind of browser storage inspected in the Storage panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StorageKind {
    Cookies,
    LocalStorage,
    SessionStorage,
    IndexedDb,
}

impl StorageKind {
    pub const ALL: &'static [Self] = &[Self::Cookies, Self::LocalStorage, Self::SessionStorage, Self::IndexedDb];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cookies => "Cookies",
            Self::LocalStorage => "Local Storage",
            Self::SessionStorage => "Session Storage",
            Self::IndexedDb => "IndexedDB",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Cookies => "Cookies",
            Self::LocalStorage => "Local",
            Self::SessionStorage => "Session",
            Self::IndexedDb => "IDB",
        }
    }

    pub fn from_resource_key(key: &str) -> Option<Self> {
        match key {
            "cookies" => Some(Self::Cookies),
            "local-storage" => Some(Self::LocalStorage),
            "session-storage" => Some(Self::SessionStorage),
            "indexed-db" => Some(Self::IndexedDb),
            _ => None,
        }
    }
}

/// One key/value (or cookie / IndexedDB) row inside a Storage store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StorageEntry {
    pub name: String,
    pub value: String,
    pub extra: String,
    pub host: String,
    pub unique_key: String,
    pub domain: String,
    pub path: String,
    pub is_secure: bool,
    pub is_http_only: bool,
    pub same_site: String,
    pub size: usize,
    pub idb_subpath: Option<String>,
}

/// One node in the Accessibility Tree (`AccessibilityNodeActor`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct A11yNode {
    pub actor: String,
    pub role: String,
    pub name: String,
    pub child_count: u32,
    pub parent: Option<String>,
}

/// Hydrated properties for the selected `AccessibilityNodeActor`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct A11yNodeProperties {
    pub actor: String,
    pub role: String,
    pub name: String,
    pub description: String,
    pub value: String,
    pub dom_node_type: u16,
    pub index_in_parent: i32,
    pub states: Vec<String>,
    pub relations: Vec<(String, String)>,
}

/// Complete live state snapshot rendered by the docked DevTools UI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DevToolsSnapshot {
    pub connection: DevToolsConnectionState,
    pub port: Option<u16>,
    pub view_id: Option<u64>,
    pub target_url: String,
    pub target_title: String,
    pub persist_logs: bool,

    // Inspector
    pub picker_active: bool,
    pub last_inspected_seq: u64,
    pub root_actor: Option<String>,
    pub nodes: HashMap<String, DomNode>,
    pub children: HashMap<String, Vec<String>>,
    pub expanded: HashSet<String>,
    pub selected_node: Option<String>,
    pub applied_rules: Vec<AppliedStyleRule>,
    pub computed_styles: Vec<(String, String)>,
    pub box_model: Option<BoxModelLayout>,
    pub used_fonts: Vec<UsedFontFace>,
    pub layout_overlays: Vec<LayoutOverlayItem>,
    pub outer_html_cache: Option<(String, String)>, // (node_actor, html)
    pub status_toast: Option<String>,

    // Console
    pub console_entries: Vec<ConsoleEntry>,
    pub expanded_objects: HashMap<String, Vec<ObjectProperty>>,
    pub autocomplete_matches: Vec<String>,

    // Debugger
    pub sources: Vec<DebugSource>,
    pub selected_source: Option<String>,
    pub source_texts: HashMap<String, String>,
    pub breakable_lines: HashMap<String, HashSet<u32>>,
    pub breakpoints: Vec<DebugBreakpoint>,
    pub debug_paused: bool,
    pub debug_pause_reason: String,
    pub debug_frames: Vec<DebugFrame>,
    pub selected_frame_actor: Option<String>,
    pub debug_scopes: Vec<DebugScope>,
    pub pause_on_exceptions: bool,
    pub ignore_caught_exceptions: bool,

    // Network
    pub network_entries: Vec<NetworkEntry>,
    pub selected_network_actor: Option<String>,

    // Style Editor
    pub stylesheets: Vec<StyleSheetInfo>,
    pub selected_stylesheet: Option<String>,
    pub stylesheet_texts: HashMap<String, String>,

    // Storage
    pub storage_hosts: BTreeMap<StorageKind, Vec<String>>,
    pub storage_items: BTreeMap<(StorageKind, String), Vec<StorageEntry>>,
    pub idb_current_path: Option<(String, String)>, // (host, json path)

    // Accessibility
    pub a11y_enabled: bool,
    pub a11y_roots: Vec<String>,
    pub a11y_nodes: HashMap<String, A11yNode>,
    pub a11y_children: HashMap<String, Vec<String>>,
    pub a11y_expanded: HashSet<String>,
    pub selected_a11y_node: Option<String>,
    pub selected_a11y_props: Option<A11yNodeProperties>,
}

impl DevToolsSnapshot {
    /// Returns the ancestor chain from root down to `selected_node` for the Inspector breadcrumbs bar.
    pub fn selected_breadcrumbs(&self) -> Vec<(String, String)> {
        let mut chain = Vec::new();
        let mut cur = self.selected_node.clone();
        let mut guard = 0;
        while let Some(actor) = cur {
            if guard > 64 {
                break;
            }
            guard += 1;
            let Some(node) = self.nodes.get(&actor) else {
                break;
            };
            if node.node_type != 9 {
                chain.push((actor, node.breadcrumb_label()));
            }
            cur = node.parent.clone();
        }
        chain.reverse();
        chain
    }

    /// Produces a deterministic, richly populated snapshot for `zendia-gallery` previews across all 7 panels.
    pub fn sample_for_gallery() -> Self {
        let mut nodes = HashMap::new();
        let mut children = HashMap::new();
        let mut expanded = HashSet::new();

        let mk = |actor: &str, name: &str, attrs: &[(&str, &str)], num_children: usize, parent: Option<&str>| DomNode {
            actor: actor.to_string(),
            node_type: if name == "#document" {
                9
            } else if name == "#text" {
                3
            } else {
                1
            },
            node_name: name.to_ascii_uppercase(),
            display_name: name.to_string(),
            node_value: (name == "#text").then(|| "Welcome to Zendia".to_string()),
            short_value: (name == "#text").then(|| "Welcome to Zendia".to_string()),
            attrs: attrs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
            num_children,
            parent: parent.map(ToString::to_string),
            is_displayed: true,
            is_shadow_root: false,
        };

        nodes.insert("node-doc".into(), mk("node-doc", "#document", &[], 1, None));
        nodes.insert(
            "node-html".into(),
            mk("node-html", "html", &[("lang", "en")], 2, Some("node-doc")),
        );
        nodes.insert("node-head".into(), mk("node-head", "head", &[], 2, Some("node-html")));
        nodes.insert(
            "node-body".into(),
            mk("node-body", "body", &[("class", "theme-dark")], 2, Some("node-html")),
        );
        nodes.insert(
            "node-main".into(),
            mk(
                "node-main",
                "main",
                &[("id", "app"), ("class", "hero-card"), ("style", "gap: 16px;")],
                2,
                Some("node-body"),
            ),
        );
        nodes.insert(
            "node-h1".into(),
            mk("node-h1", "h1", &[("class", "title")], 1, Some("node-main")),
        );
        nodes.insert("node-txt".into(), mk("node-txt", "#text", &[], 0, Some("node-h1")));
        nodes.insert(
            "node-nav".into(),
            mk("node-nav", "nav", &[("aria-label", "Primary")], 0, Some("node-body")),
        );

        children.insert("node-doc".into(), vec!["node-html".into()]);
        children.insert("node-html".into(), vec!["node-head".into(), "node-body".into()]);
        children.insert("node-body".into(), vec!["node-main".into(), "node-nav".into()]);
        children.insert("node-main".into(), vec!["node-h1".into()]);
        children.insert("node-h1".into(), vec!["node-txt".into()]);
        for a in ["node-doc", "node-html", "node-body", "node-main", "node-h1"] {
            expanded.insert(a.into());
        }

        let mut storage_hosts = BTreeMap::new();
        storage_hosts.insert(StorageKind::Cookies, vec!["https://ladybird.org".into()]);
        storage_hosts.insert(StorageKind::LocalStorage, vec!["https://ladybird.org".into()]);
        storage_hosts.insert(StorageKind::SessionStorage, vec!["https://ladybird.org".into()]);

        let mut storage_items = BTreeMap::new();
        storage_items.insert(
            (StorageKind::Cookies, "https://ladybird.org".into()),
            vec![
                StorageEntry {
                    name: "session_id".into(),
                    value: "lb_9f8a1c72e4".into(),
                    extra: "/ · Secure · HttpOnly · Lax".into(),
                    host: "https://ladybird.org".into(),
                    unique_key: "session_id".into(),
                    domain: "ladybird.org".into(),
                    path: "/".into(),
                    is_secure: true,
                    is_http_only: true,
                    same_site: "Lax".into(),
                    size: 23,
                    idb_subpath: None,
                },
                StorageEntry {
                    name: "theme".into(),
                    value: "dark".into(),
                    extra: "/ · Lax".into(),
                    host: "https://ladybird.org".into(),
                    unique_key: "theme".into(),
                    domain: "ladybird.org".into(),
                    path: "/".into(),
                    is_secure: false,
                    is_http_only: false,
                    same_site: "Lax".into(),
                    size: 9,
                    idb_subpath: None,
                },
            ],
        );
        storage_items.insert(
            (StorageKind::LocalStorage, "https://ladybird.org".into()),
            vec![StorageEntry {
                name: "zendia.sidebar.width".into(),
                value: "240".into(),
                host: "https://ladybird.org".into(),
                unique_key: "zendia.sidebar.width".into(),
                ..Default::default()
            }],
        );

        let mut source_texts = HashMap::new();
        source_texts.insert(
            "src-1".into(),
            "function initHero(el) {\n  const title = el.querySelector('h1');\n  if (!title) return;\n  title.dataset.ready = 'true';\n  console.info('Hero mounted:', title.textContent);\n}\n\ninitHero(document.getElementById('app'));\n".into(),
        );
        let mut breakable_lines = HashMap::new();
        breakable_lines.insert("src-1".into(), [2, 3, 4, 5, 8].into_iter().collect());

        let mut stylesheet_texts = HashMap::new();
        stylesheet_texts.insert(
            "sheet-1".into(),
            ":root {\n  color-scheme: dark;\n  --accent: #7aa2f7;\n}\n\nmain#app.hero-card {\n  display: flex;\n  flex-direction: column;\n  gap: 16px;\n  padding: 24px;\n  border-radius: 14px;\n}\n".into(),
        );

        let mut a11y_nodes = HashMap::new();
        a11y_nodes.insert(
            "a11y-doc".into(),
            A11yNode {
                actor: "a11y-doc".into(),
                role: "document".into(),
                name: "Ladybird Browser".into(),
                child_count: 2,
                parent: None,
            },
        );
        a11y_nodes.insert(
            "a11y-h1".into(),
            A11yNode {
                actor: "a11y-h1".into(),
                role: "heading".into(),
                name: "Welcome to Zendia".into(),
                child_count: 0,
                parent: Some("a11y-doc".into()),
            },
        );
        a11y_nodes.insert(
            "a11y-nav".into(),
            A11yNode {
                actor: "a11y-nav".into(),
                role: "navigation".into(),
                name: "Primary".into(),
                child_count: 0,
                parent: Some("a11y-doc".into()),
            },
        );
        let mut a11y_children = HashMap::new();
        a11y_children.insert("a11y-doc".into(), vec!["a11y-h1".into(), "a11y-nav".into()]);
        let mut a11y_expanded = HashSet::new();
        a11y_expanded.insert("a11y-doc".into());

        Self {
            connection: DevToolsConnectionState::Connected,
            port: Some(6000),
            view_id: Some(1),
            target_url: "https://ladybird.org/".into(),
            target_title: "Ladybird Browser".into(),
            root_actor: Some("node-doc".into()),
            nodes,
            children,
            expanded,
            selected_node: Some("node-main".into()),
            applied_rules: vec![
                AppliedStyleRule {
                    actor: "rule-inline".into(),
                    selector: "element".into(),
                    source: "inline".into(),
                    is_inline: true,
                    is_system: false,
                    inherited_from: None,
                    declarations: vec![CssDeclaration {
                        name: "gap".into(),
                        value: "16px".into(),
                        important: false,
                        valid: true,
                    }],
                },
                AppliedStyleRule {
                    actor: "rule-1".into(),
                    selector: "main#app.hero-card".into(),
                    source: "styles.css:42".into(),
                    is_inline: false,
                    is_system: false,
                    inherited_from: None,
                    declarations: vec![
                        CssDeclaration {
                            name: "display".into(),
                            value: "flex".into(),
                            important: false,
                            valid: true,
                        },
                        CssDeclaration {
                            name: "flex-direction".into(),
                            value: "column".into(),
                            important: false,
                            valid: true,
                        },
                        CssDeclaration {
                            name: "padding".into(),
                            value: "24px".into(),
                            important: false,
                            valid: true,
                        },
                        CssDeclaration {
                            name: "border-radius".into(),
                            value: "14px".into(),
                            important: false,
                            valid: true,
                        },
                    ],
                },
                AppliedStyleRule {
                    actor: "rule-2".into(),
                    selector: "body.theme-dark".into(),
                    source: "styles.css:8".into(),
                    is_inline: false,
                    is_system: false,
                    inherited_from: Some("body.theme-dark".into()),
                    declarations: vec![
                        CssDeclaration {
                            name: "color".into(),
                            value: "#c0caf5".into(),
                            important: false,
                            valid: true,
                        },
                        CssDeclaration {
                            name: "font-family".into(),
                            value: "Inter, system-ui, sans-serif".into(),
                            important: false,
                            valid: true,
                        },
                    ],
                },
            ],
            computed_styles: vec![
                ("display".into(), "flex".into()),
                ("width".into(), "840px".into()),
                ("height".into(), "420px".into()),
                ("color".into(), "rgb(192, 202, 245)".into()),
                ("font-size".into(), "15px".into()),
                ("padding-top".into(), "24px".into()),
            ],
            box_model: Some(BoxModelLayout {
                width: "840".into(),
                height: "420".into(),
                display: "flex".into(),
                position: "relative".into(),
                box_sizing: "border-box".into(),
                float: "none".into(),
                line_height: "22px".into(),
                z_index: "auto".into(),
                margin: ["0px".into(), "auto".into(), "24px".into(), "auto".into()],
                border: ["1px".into(), "1px".into(), "1px".into(), "1px".into()],
                padding: ["24px".into(), "24px".into(), "24px".into(), "24px".into()],
            }),
            used_fonts: vec![UsedFontFace {
                name: "Inter Regular".into(),
                css_family: "Inter".into(),
                weight: "400".into(),
                style: "normal".into(),
            }],
            layout_overlays: vec![LayoutOverlayItem {
                actor: "flex-1".into(),
                node_actor: "node-main".into(),
                label: "main#app.hero-card".into(),
                kind: "flex",
                active: false,
            }],
            console_entries: vec![
                ConsoleEntry {
                    id: 1,
                    level: ConsoleLevel::Info,
                    text: "Ladybird DevTools RDP attached (port 6000)".into(),
                    source: Some("main.js:12".into()),
                    object_actors: Vec::new(),
                    stacktrace: Vec::new(),
                },
                ConsoleEntry {
                    id: 2,
                    level: ConsoleLevel::Warn,
                    text: "Slow layout pass took 18.4ms on #app".into(),
                    source: Some("renderer.js:88".into()),
                    object_actors: Vec::new(),
                    stacktrace: Vec::new(),
                },
                ConsoleEntry {
                    id: 3,
                    level: ConsoleLevel::Input,
                    text: "document.title".into(),
                    source: None,
                    object_actors: Vec::new(),
                    stacktrace: Vec::new(),
                },
                ConsoleEntry {
                    id: 4,
                    level: ConsoleLevel::Result,
                    text: "\"Ladybird Browser\"".into(),
                    source: None,
                    object_actors: Vec::new(),
                    stacktrace: Vec::new(),
                },
                ConsoleEntry {
                    id: 5,
                    level: ConsoleLevel::Error,
                    text: "TypeError: Cannot read properties of null (reading 'focus')".into(),
                    source: Some("app.js:204".into()),
                    object_actors: Vec::new(),
                    stacktrace: vec![StackFrame {
                        function_name: "focusToolbar".into(),
                        filename: "app.js".into(),
                        line: 204,
                        column: 18,
                    }],
                },
            ],
            sources: vec![DebugSource {
                actor: "src-1".into(),
                url: "https://ladybird.org/assets/main.js".into(),
                display_name: "main.js".into(),
                introduction_type: "scriptElement".into(),
                is_inline: false,
                start_line: 1,
            }],
            selected_source: Some("src-1".into()),
            source_texts,
            breakable_lines,
            breakpoints: vec![DebugBreakpoint {
                source_actor: "src-1".into(),
                source_url: "https://ladybird.org/assets/main.js".into(),
                line: 4,
            }],
            debug_paused: true,
            debug_pause_reason: "breakpoint".into(),
            debug_frames: vec![DebugFrame {
                actor: "frame-1".into(),
                display_name: "initHero".into(),
                source_actor: "src-1".into(),
                line: 4,
                column: 3,
            }],
            selected_frame_actor: Some("frame-1".into()),
            debug_scopes: vec![DebugScope {
                title: "Function (initHero)".into(),
                bindings: vec![ObjectProperty {
                    name: "title".into(),
                    preview: "<h1>".into(),
                    object_actor: None,
                    is_prototype: false,
                }],
            }],
            network_entries: vec![
                NetworkEntry {
                    actor: "net-1".into(),
                    resource_id: 1,
                    started_ms: 1000,
                    method: "GET".into(),
                    url: "https://ladybird.org/".into(),
                    status: 200,
                    status_text: "OK".into(),
                    mime_type: "text/html".into(),
                    cause_type: "document".into(),
                    content_size: 18_432,
                    transferred_size: 6_120,
                    total_time_ms: 42,
                    from_cache: false,
                    done: true,
                    request_headers: vec![("accept".into(), "text/html".into())],
                    response_headers: vec![("content-type".into(), "text/html; charset=utf-8".into())],
                    request_body: None,
                    response_body: Some("<!doctype html><html><body>...</body></html>".into()),
                    timings: Some(NetworkTimings {
                        blocked: 2,
                        dns: 5,
                        connect: 10,
                        ssl: 8,
                        send: 1,
                        wait: 12,
                        receive: 4,
                        total_time: 42,
                    }),
                    details_loaded: true,
                    ..Default::default()
                },
                NetworkEntry {
                    actor: "net-2".into(),
                    resource_id: 2,
                    started_ms: 1045,
                    method: "GET".into(),
                    url: "https://ladybird.org/assets/styles.css".into(),
                    status: 200,
                    status_text: "OK".into(),
                    mime_type: "text/css".into(),
                    cause_type: "style".into(),
                    content_size: 9_120,
                    transferred_size: 0,
                    total_time_ms: 14,
                    from_cache: true,
                    done: true,
                    ..Default::default()
                },
                NetworkEntry {
                    actor: "net-3".into(),
                    resource_id: 3,
                    started_ms: 1062,
                    method: "POST".into(),
                    url: "https://ladybird.org/api/v1/search".into(),
                    status: 404,
                    status_text: "Not Found".into(),
                    mime_type: "application/json".into(),
                    cause_type: "fetch".into(),
                    is_xhr: true,
                    content_size: 142,
                    transferred_size: 142,
                    total_time_ms: 68,
                    from_cache: false,
                    done: true,
                    ..Default::default()
                },
            ],
            selected_network_actor: Some("net-1".into()),
            stylesheets: vec![StyleSheetInfo {
                resource_id: "sheet-1".into(),
                href: Some("https://ladybird.org/assets/styles.css".into()),
                title: None,
                display_name: "styles.css".into(),
                rule_count: 14,
                system: false,
                disabled: false,
            }],
            selected_stylesheet: Some("sheet-1".into()),
            stylesheet_texts,
            storage_hosts,
            storage_items,
            a11y_enabled: true,
            a11y_roots: vec!["a11y-doc".into()],
            a11y_nodes,
            a11y_children,
            a11y_expanded,
            selected_a11y_node: Some("a11y-h1".into()),
            selected_a11y_props: Some(A11yNodeProperties {
                actor: "a11y-h1".into(),
                role: "heading".into(),
                name: "Welcome to Zendia".into(),
                description: String::new(),
                value: String::new(),
                dom_node_type: 1,
                index_in_parent: 0,
                states: Vec::new(),
                relations: Vec::new(),
            }),
            ..Default::default()
        }
    }
}

/// Interactive commands sent from the Freya DevTools UI to the background RDP worker.
#[derive(Clone, Debug)]
pub enum DevToolsClientCommand {
    Attach {
        port: u16,
        view_id: u64,
    },
    Detach,
    SetPersistLogs(bool),

    // Inspector
    TogglePicker,
    CancelPicker,
    ToggleNode {
        actor: String,
    },
    SelectNode {
        actor: String,
    },
    HoverNode {
        actor: Option<String>,
    },
    RefreshDom,
    QuerySelector {
        selector: String,
    },
    RequestOuterHtml {
        actor: String,
    },
    SetOuterHtml {
        actor: String,
        html: String,
    },
    ModifyAttributes {
        actor: String,
        modifications: Vec<(String, Option<String>)>,
    },
    EditTagName {
        actor: String,
        tag_name: String,
    },
    SetNodeValue {
        actor: String,
        value: String,
    },
    DuplicateNode {
        actor: String,
    },
    AddChildElement {
        actor: String,
    },
    RemoveNode {
        actor: String,
    },
    ToggleLayoutOverlay {
        node_actor: String,
        kind: &'static str,
    },

    // Console
    EvalJs {
        expression: String,
        frame_actor: Option<String>,
    },
    Autocomplete {
        text: String,
        cursor: usize,
    },
    ExpandObject {
        actor: String,
    },
    ClearConsole,

    // Debugger
    SelectSource {
        actor: String,
    },
    ToggleBreakpoint {
        source_actor: String,
        source_url: String,
        line: u32,
    },
    DebuggerResume {
        limit: ResumeLimit,
    },
    DebuggerPause,
    SelectDebugFrame {
        frame_actor: String,
    },
    SetPauseOnExceptions {
        pause: bool,
        ignore_caught: bool,
    },

    // Network
    SelectNetwork {
        actor: String,
    },
    ClearNetwork,

    // Style Editor
    SelectStyleSheet {
        resource_id: String,
    },

    // Storage
    RefreshStorage,
    AddStorageItem {
        kind: StorageKind,
        host: String,
        name: String,
        value: String,
    },
    EditStorageItem {
        kind: StorageKind,
        host: String,
        field: String,
        key: String,
        old_value: String,
        new_value: String,
    },
    RemoveStorageItem {
        kind: StorageKind,
        host: String,
        name: String,
    },
    ClearStorage {
        kind: StorageKind,
        host: String,
    },
    OpenIndexedDbPath {
        host: String,
        path: Option<String>,
    },

    // Accessibility
    EnableAccessibility,
    ToggleA11yNode {
        actor: String,
    },
    SelectA11yNode {
        actor: String,
    },
    InspectA11yDomNode {
        actor: String,
    },
}

type YieldHook = Arc<dyn Fn() + Send + Sync>;

/// Thread-safe handle driving the background Firefox RDP worker for native docked DevTools.
pub struct DevToolsSessionController {
    snapshot: Arc<Mutex<DevToolsSnapshot>>,
    version: Arc<AtomicU64>,
    ready_for_inspect: Arc<AtomicBool>,
    cmd_tx: Mutex<Option<mpsc::Sender<DevToolsClientCommand>>>,
    on_claim_socket: Mutex<Option<YieldHook>>,
    on_release_socket: Mutex<Option<YieldHook>>,
}

impl Default for DevToolsSessionController {
    fn default() -> Self {
        Self::new()
    }
}

impl DevToolsSessionController {
    pub fn new() -> Self {
        Self {
            snapshot: Arc::new(Mutex::new(DevToolsSnapshot::default())),
            version: Arc::new(AtomicU64::new(0)),
            ready_for_inspect: Arc::new(AtomicBool::new(false)),
            cmd_tx: Mutex::new(None),
            on_claim_socket: Mutex::new(None),
            on_release_socket: Mutex::new(None),
        }
    }

    pub fn set_socket_hooks(&self, on_claim: YieldHook, on_release: YieldHook) {
        *self.on_claim_socket.lock().unwrap_or_else(|e| e.into_inner()) = Some(on_claim);
        *self.on_release_socket.lock().unwrap_or_else(|e| e.into_inner()) = Some(on_release);
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    pub fn is_ready_for_inspect(&self) -> bool {
        self.ready_for_inspect.load(Ordering::Relaxed)
    }

    pub fn snapshot(&self) -> DevToolsSnapshot {
        self.snapshot.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn attach(&self, port: u16, view_id: u64) {
        self.ready_for_inspect.store(false, Ordering::Relaxed);
        if let Some(cb) = self.on_claim_socket.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            cb();
        }
        self.send(DevToolsClientCommand::Attach { port, view_id });
    }

    pub fn detach(&self) {
        self.ready_for_inspect.store(false, Ordering::Relaxed);
        if let Some(tx) = self.cmd_tx.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            let _ = tx.send(DevToolsClientCommand::Detach);
        }
        if let Some(cb) = self.on_release_socket.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            cb();
        }
    }

    pub fn send(&self, cmd: DevToolsClientCommand) {
        let tx = self.ensure_worker();
        let _ = tx.send(cmd);
    }

    fn ensure_worker(&self) -> mpsc::Sender<DevToolsClientCommand> {
        let mut guard = self.cmd_tx.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref tx) = *guard {
            return tx.clone();
        }
        let (tx, rx) = mpsc::channel();
        let snapshot = Arc::clone(&self.snapshot);
        let version = Arc::clone(&self.version);
        let ready = Arc::clone(&self.ready_for_inspect);
        let _ = thread::Builder::new()
            .name("zendia-devtools-dock".to_string())
            .spawn(move || {
                let mut worker = DockRdpWorker::new(snapshot, version, ready);
                worker.run(rx);
            });
        *guard = Some(tx.clone());
        tx
    }
}

#[derive(Clone, Debug)]
enum PendingReply {
    GetRoot,
    GetTab,
    GetWatcher,
    GetBreakpointList,
    GetThreadConfig,
    WatchTargets,
    WatchResources,
    ListFrames,
    GetWalker,
    GetPageStyle,
    GetHighlighter {
        kind: &'static str,
    },
    GetLayoutInspector,
    WatchRootNodeAck,
    WalkerChildren {
        parent_actor: String,
        auto_depth: u8,
    },
    WalkerMutations,
    WalkerQuerySelector,
    WalkerOuterHtml {
        node_actor: String,
    },
    WalkerDomMutated {
        parent_actor: Option<String>,
    },
    WalkerPick,
    WalkerNodeFromRef,
    WalkerNodeFromA11y,
    AppliedStyles {
        node_actor: String,
    },
    ComputedStyles {
        node_actor: String,
    },
    BoxModel {
        node_actor: String,
    },
    UsedFonts {
        node_actor: String,
    },
    CurrentFlexbox {
        node_actor: String,
    },
    CurrentGrid {
        node_actor: String,
    },
    Highlight,
    EvalJsAck,
    Autocomplete,
    ObjectProps {
        actor: String,
    },
    ThreadAttach,
    ThreadSources,
    ThreadFrames,
    ThreadAction,
    SourceText {
        actor: String,
    },
    SourceBreakableLines {
        actor: String,
    },
    BreakpointMutate,
    FrameEnvironment,
    NetRequestHeaders {
        net_actor: String,
    },
    NetResponseHeaders {
        net_actor: String,
    },
    NetRequestPostData {
        net_actor: String,
    },
    NetResponseContent {
        net_actor: String,
    },
    NetEventTimings {
        net_actor: String,
    },
    StyleSheetText {
        resource_id: String,
    },
    StorageObjects {
        kind: StorageKind,
        host: String,
    },
    StorageAddFollowup {
        kind: StorageKind,
        host: String,
        name: String,
        value: String,
    },
    StorageMutate {
        kind: StorageKind,
        host: String,
    },
    ParentA11yEnable,
    A11yGetWalker,
    A11yWalkerChildren,
    A11yNodeChildren {
        parent_actor: String,
    },
    A11yNodeHydrate {
        actor: String,
    },
    A11yNodeRelations {
        actor: String,
    },
}

struct RdpSocket {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

impl RdpSocket {
    fn connect_with_retry(port: u16) -> io::Result<Self> {
        let mut last_err = None;
        for attempt in 0..CONNECT_MAX_ATTEMPTS {
            match Self::connect_once(port) {
                Ok(sock) => return Ok(sock),
                Err(err) => {
                    last_err = Some(err);
                    if attempt + 1 < CONNECT_MAX_ATTEMPTS {
                        thread::sleep(CONNECT_RETRY_DELAY);
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "connect failed")))
    }

    fn connect_once(port: u16) -> io::Result<Self> {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(CONNECT_TIMEOUT))?;
        stream.set_write_timeout(Some(CONNECT_TIMEOUT))?;
        let writer = stream.try_clone()?;
        let mut reader = BufReader::new(stream);
        let _greeting = read_rdp_packet(&mut reader)?;
        reader.get_ref().set_read_timeout(Some(POLL_TIMEOUT))?;
        Ok(Self { reader, writer })
    }

    fn send(&mut self, packet: &Value) -> io::Result<()> {
        write_rdp_packet(&mut self.writer, packet)
    }

    fn try_read(&mut self) -> io::Result<Option<Value>> {
        let mut first = [0u8; 1];
        match self.reader.read_exact(&mut first) {
            Ok(()) => {}
            Err(err) if matches!(err.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                return Ok(None);
            }
            Err(err) => return Err(err),
        }
        let _ = self.reader.get_ref().set_read_timeout(Some(CONNECT_TIMEOUT));
        let mut prefix = Vec::with_capacity(16);
        let mut cur = first[0];
        loop {
            if cur == b':' {
                break;
            }
            if !cur.is_ascii_digit() || prefix.len() >= 12 {
                let _ = self.reader.get_ref().set_read_timeout(Some(POLL_TIMEOUT));
                return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid RDP framing"));
            }
            prefix.push(cur);
            let mut b = [0u8; 1];
            self.reader.read_exact(&mut b)?;
            cur = b[0];
        }
        let len: usize = std::str::from_utf8(&prefix)
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid RDP length"))?;
        if len == 0 || len > 32 * 1024 * 1024 {
            let _ = self.reader.get_ref().set_read_timeout(Some(POLL_TIMEOUT));
            return Err(io::Error::new(io::ErrorKind::InvalidData, "RDP length out of bounds"));
        }
        let mut buf = vec![0u8; len];
        let res = self.reader.read_exact(&mut buf);
        let _ = self.reader.get_ref().set_read_timeout(Some(POLL_TIMEOUT));
        res?;
        serde_json::from_slice(&buf)
            .map(Some)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}

struct DockRdpWorker {
    snapshot: Arc<Mutex<DevToolsSnapshot>>,
    version: Arc<AtomicU64>,
    ready_for_inspect: Arc<AtomicBool>,
    socket: Option<RdpSocket>,
    attached_port: Option<u16>,
    attached_view_id: Option<u64>,
    persist_logs: bool,

    // Actors
    parent_a11y_actor: Option<String>,
    watcher_actor: Option<String>,
    breakpoint_list_actor: Option<String>,
    thread_config_actor: Option<String>,
    frame_actor: Option<String>,
    inspector_actor: Option<String>,
    walker_actor: Option<String>,
    page_style_actor: Option<String>,
    layout_inspector_actor: Option<String>,
    highlighter_actor: Option<String>,
    flex_highlighter_actor: Option<String>,
    grid_highlighter_actor: Option<String>,
    console_actor: Option<String>,
    thread_actor: Option<String>,
    stylesheets_actor: Option<String>,
    a11y_actor: Option<String>,
    a11y_walker_actor: Option<String>,
    storage_actors: HashMap<StorageKind, String>,

    replies: HashMap<String, VecDeque<PendingReply>>,
    net_by_resource: HashMap<u64, String>,
    active_flex_node: Option<String>,
    active_grid_node: Option<String>,
    next_console_id: u64,
}

impl DockRdpWorker {
    fn new(
        snapshot: Arc<Mutex<DevToolsSnapshot>>,
        version: Arc<AtomicU64>,
        ready_for_inspect: Arc<AtomicBool>,
    ) -> Self {
        Self {
            snapshot,
            version,
            ready_for_inspect,
            socket: None,
            attached_port: None,
            attached_view_id: None,
            persist_logs: false,
            parent_a11y_actor: None,
            watcher_actor: None,
            breakpoint_list_actor: None,
            thread_config_actor: None,
            frame_actor: None,
            inspector_actor: None,
            walker_actor: None,
            page_style_actor: None,
            layout_inspector_actor: None,
            highlighter_actor: None,
            flex_highlighter_actor: None,
            grid_highlighter_actor: None,
            console_actor: None,
            thread_actor: None,
            stylesheets_actor: None,
            a11y_actor: None,
            a11y_walker_actor: None,
            storage_actors: HashMap::new(),
            replies: HashMap::new(),
            net_by_resource: HashMap::new(),
            active_flex_node: None,
            active_grid_node: None,
            next_console_id: 1,
        }
    }

    fn mutate_snapshot(&self, f: impl FnOnce(&mut DevToolsSnapshot)) {
        {
            let mut snap = self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut snap);
        }
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    fn run(&mut self, rx: mpsc::Receiver<DevToolsClientCommand>) {
        loop {
            let mut disconnected = false;
            loop {
                let cmd = if self.socket.is_some() {
                    rx.try_recv().ok()
                } else {
                    match rx.recv_timeout(Duration::from_millis(60)) {
                        Ok(c) => Some(c),
                        Err(mpsc::RecvTimeoutError::Timeout) => None,
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            disconnected = true;
                            None
                        }
                    }
                };
                let Some(cmd) = cmd else { break };
                self.handle_cmd(cmd);
            }
            if disconnected {
                self.disconnect_state(DevToolsConnectionState::Disconnected);
                break;
            }
            if let Some(sock) = self.socket.as_mut() {
                match sock.try_read() {
                    Ok(Some(packet)) => self.handle_packet(packet),
                    Ok(None) => {}
                    Err(err) => {
                        self.disconnect_state(DevToolsConnectionState::Error(format!("RDP disconnected: {err}")));
                    }
                }
            }
        }
    }

    fn clear_target_actors(&mut self) {
        self.frame_actor = None;
        self.inspector_actor = None;
        self.walker_actor = None;
        self.page_style_actor = None;
        self.layout_inspector_actor = None;
        self.highlighter_actor = None;
        self.flex_highlighter_actor = None;
        self.grid_highlighter_actor = None;
        self.console_actor = None;
        self.thread_actor = None;
        self.stylesheets_actor = None;
        self.a11y_actor = None;
        self.a11y_walker_actor = None;
        self.active_flex_node = None;
        self.active_grid_node = None;
        self.ready_for_inspect.store(false, Ordering::Relaxed);
    }

    fn clear_all_actors(&mut self) {
        self.clear_target_actors();
        self.parent_a11y_actor = None;
        self.watcher_actor = None;
        self.breakpoint_list_actor = None;
        self.thread_config_actor = None;
        self.storage_actors.clear();
        self.replies.clear();
        self.net_by_resource.clear();
    }

    fn disconnect_state(&mut self, state: DevToolsConnectionState) {
        self.socket = None;
        self.attached_port = None;
        self.attached_view_id = None;
        self.clear_all_actors();
        self.mutate_snapshot(|snap| {
            snap.connection = state;
            snap.picker_active = false;
        });
    }

    fn send_req(&mut self, actor: &str, reply: PendingReply, packet: Value) -> bool {
        let Some(sock) = self.socket.as_mut() else {
            return false;
        };
        if let Err(err) = sock.send(&packet) {
            self.disconnect_state(DevToolsConnectionState::Error(format!("RDP write error: {err}")));
            return false;
        }
        self.replies.entry(actor.to_string()).or_default().push_back(reply);
        true
    }

    fn handle_cmd(&mut self, cmd: DevToolsClientCommand) {
        match cmd {
            DevToolsClientCommand::Attach { port, view_id } => {
                if self.socket.is_some() && self.attached_port == Some(port) && self.attached_view_id == Some(view_id) {
                    return;
                }
                self.disconnect_state(DevToolsConnectionState::Connecting);
                let persist = self.persist_logs;
                self.mutate_snapshot(|snap| {
                    *snap = DevToolsSnapshot {
                        connection: DevToolsConnectionState::Connecting,
                        port: Some(port),
                        view_id: Some(view_id),
                        persist_logs: persist,
                        ..DevToolsSnapshot::default()
                    };
                });
                match RdpSocket::connect_with_retry(port) {
                    Ok(sock) => {
                        self.socket = Some(sock);
                        self.attached_port = Some(port);
                        self.attached_view_id = Some(view_id);
                        self.send_req(
                            "root",
                            PendingReply::GetRoot,
                            json!({ "to": "root", "type": "getRoot" }),
                        );
                        self.send_req(
                            "root",
                            PendingReply::GetTab,
                            json!({ "to": "root", "type": "getTab", "browserId": view_id }),
                        );
                    }
                    Err(err) => {
                        self.disconnect_state(DevToolsConnectionState::Error(format!("Connect :{port} failed: {err}")));
                    }
                }
            }
            DevToolsClientCommand::Detach => {
                self.disconnect_state(DevToolsConnectionState::Disconnected);
            }
            DevToolsClientCommand::SetPersistLogs(persist) => {
                self.persist_logs = persist;
                self.mutate_snapshot(|snap| snap.persist_logs = persist);
            }
            DevToolsClientCommand::TogglePicker => {
                let active = self.snapshot.lock().unwrap_or_else(|e| e.into_inner()).picker_active;
                if let Some(walker) = self.walker_actor.clone() {
                    if active {
                        self.send_req(
                            &walker,
                            PendingReply::WalkerPick,
                            json!({ "to": walker, "type": "cancelPick" }),
                        );
                        self.mutate_snapshot(|snap| snap.picker_active = false);
                    } else {
                        self.send_req(
                            &walker,
                            PendingReply::WalkerPick,
                            json!({ "to": walker, "type": "pick" }),
                        );
                        self.mutate_snapshot(|snap| snap.picker_active = true);
                    }
                }
            }
            DevToolsClientCommand::CancelPicker => {
                if let Some(walker) = self.walker_actor.clone() {
                    self.send_req(
                        &walker,
                        PendingReply::WalkerPick,
                        json!({ "to": walker, "type": "cancelPick" }),
                    );
                }
                self.mutate_snapshot(|snap| snap.picker_active = false);
            }
            DevToolsClientCommand::ToggleNode { actor } => {
                let will_expand = {
                    let mut snap = self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
                    if snap.expanded.contains(&actor) {
                        snap.expanded.remove(&actor);
                        false
                    } else {
                        snap.expanded.insert(actor.clone());
                        true
                    }
                };
                self.version.fetch_add(1, Ordering::Relaxed);
                if will_expand {
                    self.request_children(&actor, 0);
                }
            }
            DevToolsClientCommand::SelectNode { actor } => {
                self.select_dom_node(&actor);
            }
            DevToolsClientCommand::HoverNode { actor } => {
                if let Some(hl) = self.highlighter_actor.clone() {
                    match actor {
                        Some(node) => {
                            self.send_req(
                                &hl,
                                PendingReply::Highlight,
                                json!({ "to": hl, "type": "show", "node": node }),
                            );
                        }
                        None => {
                            self.send_req(&hl, PendingReply::Highlight, json!({ "to": hl, "type": "hide" }));
                        }
                    }
                }
            }
            DevToolsClientCommand::RefreshDom => {
                let root = self
                    .snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .root_actor
                    .clone();
                if let Some(root) = root {
                    self.request_children(&root, 2);
                }
            }
            DevToolsClientCommand::QuerySelector { selector } => {
                let trimmed = selector.trim().to_string();
                if trimmed.is_empty() {
                    return;
                }
                let root = self
                    .snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .root_actor
                    .clone();
                if let (Some(walker), Some(root)) = (self.walker_actor.clone(), root) {
                    self.send_req(
                        &walker,
                        PendingReply::WalkerQuerySelector,
                        json!({ "to": walker, "type": "querySelector", "node": root, "selector": trimmed }),
                    );
                }
            }
            DevToolsClientCommand::RequestOuterHtml { actor } => {
                if let Some(walker) = self.walker_actor.clone() {
                    self.send_req(
                        &walker,
                        PendingReply::WalkerOuterHtml {
                            node_actor: actor.clone(),
                        },
                        json!({ "to": walker, "type": "outerHTML", "node": actor }),
                    );
                }
            }
            DevToolsClientCommand::SetOuterHtml { actor, html } => {
                let parent = self
                    .snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .nodes
                    .get(&actor)
                    .and_then(|n| n.parent.clone());
                if let Some(walker) = self.walker_actor.clone() {
                    self.send_req(
                        &walker,
                        PendingReply::WalkerDomMutated { parent_actor: parent },
                        json!({ "to": walker, "type": "setOuterHTML", "node": actor, "value": html }),
                    );
                }
            }
            DevToolsClientCommand::ModifyAttributes { actor, modifications } => {
                let mods: Vec<Value> = modifications
                    .into_iter()
                    .map(|(name, val)| match val {
                        Some(v) => json!({ "attributeName": name, "newValue": v }),
                        None => json!({ "attributeName": name }),
                    })
                    .collect();
                let parent = self
                    .snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .nodes
                    .get(&actor)
                    .and_then(|n| n.parent.clone());
                self.send_req(
                    &actor,
                    PendingReply::WalkerDomMutated { parent_actor: parent },
                    json!({ "to": actor, "type": "modifyAttributes", "modifications": mods }),
                );
            }
            DevToolsClientCommand::EditTagName { actor, tag_name } => {
                let parent = self
                    .snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .nodes
                    .get(&actor)
                    .and_then(|n| n.parent.clone());
                if let Some(walker) = self.walker_actor.clone() {
                    self.send_req(
                        &walker,
                        PendingReply::WalkerDomMutated { parent_actor: parent },
                        json!({ "to": walker, "type": "editTagName", "node": actor, "tagName": tag_name }),
                    );
                }
            }
            DevToolsClientCommand::SetNodeValue { actor, value } => {
                let parent = self
                    .snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .nodes
                    .get(&actor)
                    .and_then(|n| n.parent.clone());
                self.send_req(
                    &actor,
                    PendingReply::WalkerDomMutated { parent_actor: parent },
                    json!({ "to": actor, "type": "setNodeValue", "value": value }),
                );
            }
            DevToolsClientCommand::DuplicateNode { actor } => {
                let parent = self
                    .snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .nodes
                    .get(&actor)
                    .and_then(|n| n.parent.clone());
                if let Some(walker) = self.walker_actor.clone() {
                    self.send_req(
                        &walker,
                        PendingReply::WalkerDomMutated { parent_actor: parent },
                        json!({ "to": walker, "type": "duplicateNode", "node": actor }),
                    );
                }
            }
            DevToolsClientCommand::AddChildElement { actor } => {
                if let Some(walker) = self.walker_actor.clone() {
                    self.send_req(
                        &walker,
                        PendingReply::WalkerDomMutated {
                            parent_actor: Some(actor.clone()),
                        },
                        json!({ "to": walker, "type": "insertAdjacentHTML", "node": actor }),
                    );
                }
            }
            DevToolsClientCommand::RemoveNode { actor } => {
                let parent = self
                    .snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .nodes
                    .get(&actor)
                    .and_then(|n| n.parent.clone());
                if let Some(walker) = self.walker_actor.clone() {
                    self.send_req(
                        &walker,
                        PendingReply::WalkerDomMutated { parent_actor: parent },
                        json!({ "to": walker, "type": "removeNode", "node": actor }),
                    );
                }
            }
            DevToolsClientCommand::ToggleLayoutOverlay { node_actor, kind } => {
                let hl_actor = if kind == "flex" {
                    self.flex_highlighter_actor.clone()
                } else {
                    self.grid_highlighter_actor.clone()
                };
                if let Some(hl) = hl_actor {
                    let active_slot = if kind == "flex" {
                        &mut self.active_flex_node
                    } else {
                        &mut self.active_grid_node
                    };
                    let turn_off = active_slot.as_deref() == Some(node_actor.as_str());
                    if turn_off {
                        *active_slot = None;
                        self.send_req(&hl, PendingReply::Highlight, json!({ "to": hl, "type": "hide" }));
                    } else {
                        *active_slot = Some(node_actor.clone());
                        self.send_req(
                            &hl,
                            PendingReply::Highlight,
                            json!({ "to": hl, "type": "show", "node": node_actor }),
                        );
                    }
                    let af = self.active_flex_node.clone();
                    let ag = self.active_grid_node.clone();
                    self.mutate_snapshot(|snap| {
                        for item in &mut snap.layout_overlays {
                            item.active = if item.kind == "flex" {
                                af.as_deref() == Some(item.node_actor.as_str())
                            } else {
                                ag.as_deref() == Some(item.node_actor.as_str())
                            };
                        }
                    });
                }
            }
            DevToolsClientCommand::EvalJs {
                expression,
                frame_actor,
            } => {
                let expr = expression.trim().to_string();
                if expr.is_empty() {
                    return;
                }
                self.push_console(ConsoleLevel::Input, expr.clone(), None, Vec::new(), Vec::new());
                self.mutate_snapshot(|snap| snap.autocomplete_matches.clear());
                if let Some(console) = self.console_actor.clone() {
                    let mut req = json!({ "to": console, "type": "evaluateJSAsync", "text": expr });
                    if let Some(fa) = frame_actor {
                        req["frameActor"] = json!(fa);
                    }
                    self.send_req(&console, PendingReply::EvalJsAck, req);
                }
            }
            DevToolsClientCommand::Autocomplete { text, cursor } => {
                if text.trim().is_empty() {
                    self.mutate_snapshot(|snap| snap.autocomplete_matches.clear());
                    return;
                }
                if let Some(console) = self.console_actor.clone() {
                    self.send_req(
                        &console,
                        PendingReply::Autocomplete,
                        json!({ "to": console, "type": "autocomplete", "text": text, "cursor": cursor }),
                    );
                }
            }
            DevToolsClientCommand::ExpandObject { actor } => {
                self.send_req(
                    &actor,
                    PendingReply::ObjectProps { actor: actor.clone() },
                    json!({ "to": actor, "type": "prototypeAndProperties" }),
                );
            }
            DevToolsClientCommand::ClearConsole => {
                self.mutate_snapshot(|snap| snap.console_entries.clear());
            }
            DevToolsClientCommand::SelectSource { actor } => {
                self.mutate_snapshot(|snap| snap.selected_source = Some(actor.clone()));
                let has_text = self
                    .snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .source_texts
                    .contains_key(&actor);
                if !has_text {
                    self.send_req(
                        &actor,
                        PendingReply::SourceText { actor: actor.clone() },
                        json!({ "to": actor, "type": "source" }),
                    );
                    self.send_req(
                        &actor,
                        PendingReply::SourceBreakableLines { actor: actor.clone() },
                        json!({ "to": actor, "type": "getBreakableLines" }),
                    );
                }
            }
            DevToolsClientCommand::ToggleBreakpoint {
                source_actor,
                source_url,
                line,
            } => {
                let exists = self
                    .snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .breakpoints
                    .iter()
                    .any(|b| {
                        (b.source_actor == source_actor || (!source_url.is_empty() && b.source_url == source_url))
                            && b.line == line
                    });
                if let Some(bp_actor) = self.breakpoint_list_actor.clone() {
                    let mut loc = json!({ "line": line });
                    if !source_url.is_empty() {
                        loc["sourceUrl"] = json!(source_url);
                    } else {
                        loc["sourceId"] = json!(source_actor);
                    }
                    let req_type = if exists { "removeBreakpoint" } else { "setBreakpoint" };
                    self.send_req(
                        &bp_actor,
                        PendingReply::BreakpointMutate,
                        json!({ "to": bp_actor, "type": req_type, "location": loc, "options": {} }),
                    );
                    self.mutate_snapshot(|snap| {
                        if exists {
                            snap.breakpoints.retain(|b| {
                                !((b.source_actor == source_actor
                                    || (!source_url.is_empty() && b.source_url == source_url))
                                    && b.line == line)
                            });
                        } else {
                            snap.breakpoints.push(DebugBreakpoint {
                                source_actor,
                                source_url,
                                line,
                            });
                        }
                    });
                }
            }
            DevToolsClientCommand::DebuggerResume { limit } => {
                if let Some(thread) = self.thread_actor.clone() {
                    let mut req = json!({ "to": thread, "type": "resume" });
                    if let Some(lim) = limit.rdp_type() {
                        req["resumeLimit"] = json!({ "type": lim });
                    }
                    self.send_req(&thread, PendingReply::ThreadAction, req);
                }
            }
            DevToolsClientCommand::DebuggerPause => {
                if let Some(thread) = self.thread_actor.clone() {
                    self.send_req(
                        &thread,
                        PendingReply::ThreadAction,
                        json!({ "to": thread, "type": "interrupt", "when": "onNext" }),
                    );
                }
            }
            DevToolsClientCommand::SelectDebugFrame { frame_actor } => {
                self.mutate_snapshot(|snap| snap.selected_frame_actor = Some(frame_actor.clone()));
                self.send_req(
                    &frame_actor,
                    PendingReply::FrameEnvironment,
                    json!({ "to": frame_actor, "type": "getEnvironment" }),
                );
            }
            DevToolsClientCommand::SetPauseOnExceptions { pause, ignore_caught } => {
                self.mutate_snapshot(|snap| {
                    snap.pause_on_exceptions = pause;
                    snap.ignore_caught_exceptions = ignore_caught;
                });
                if let Some(cfg) = self.thread_config_actor.clone() {
                    self.send_req(
                        &cfg,
                        PendingReply::ThreadAction,
                        json!({
                            "to": cfg,
                            "type": "updateConfiguration",
                            "configuration": {
                                "pauseOnExceptions": pause,
                                "ignoreCaughtExceptions": ignore_caught,
                                "shouldPauseOnDebuggerStatement": true,
                            }
                        }),
                    );
                }
            }
            DevToolsClientCommand::SelectNetwork { actor } => {
                self.mutate_snapshot(|snap| snap.selected_network_actor = Some(actor.clone()));
                let already = self
                    .snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .network_entries
                    .iter()
                    .find(|e| e.actor == actor)
                    .is_some_and(|e| e.details_loaded);
                if !already {
                    self.fetch_network_details(&actor);
                }
            }
            DevToolsClientCommand::ClearNetwork => {
                self.mutate_snapshot(|snap| {
                    snap.network_entries.clear();
                    snap.selected_network_actor = None;
                });
            }
            DevToolsClientCommand::SelectStyleSheet { resource_id } => {
                self.mutate_snapshot(|snap| snap.selected_stylesheet = Some(resource_id.clone()));
                let has = self
                    .snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .stylesheet_texts
                    .contains_key(&resource_id);
                if !has && let Some(ss) = self.stylesheets_actor.clone() {
                    self.send_req(
                        &ss,
                        PendingReply::StyleSheetText {
                            resource_id: resource_id.clone(),
                        },
                        json!({ "to": ss, "type": "getText", "resourceId": resource_id }),
                    );
                }
            }
            DevToolsClientCommand::RefreshStorage => {
                let hosts = self
                    .snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .storage_hosts
                    .clone();
                for (kind, host_list) in hosts {
                    for host in host_list {
                        self.fetch_storage_objects(kind, &host, None);
                    }
                }
            }
            DevToolsClientCommand::AddStorageItem {
                kind,
                host,
                name,
                value,
            } => {
                if let Some(actor) = self.storage_actors.get(&kind).cloned() {
                    self.send_req(
                        &actor,
                        PendingReply::StorageAddFollowup {
                            kind,
                            host: host.clone(),
                            name: name.clone(),
                            value,
                        },
                        json!({ "to": actor, "type": "addItem", "guid": name, "host": host }),
                    );
                }
            }
            DevToolsClientCommand::EditStorageItem {
                kind,
                host,
                field,
                key,
                old_value,
                new_value,
            } => {
                if let Some(actor) = self.storage_actors.get(&kind).cloned() {
                    let data = if kind == StorageKind::Cookies {
                        json!({
                            "field": field,
                            "newValue": new_value,
                            "oldValue": old_value,
                            "items": { "uniqueKey": key, "host": host }
                        })
                    } else {
                        json!({
                            "host": host,
                            "field": field,
                            "oldValue": old_value,
                            "items": {
                                "name": if field == "name" { new_value.clone() } else { key },
                                "value": new_value
                            }
                        })
                    };
                    self.send_req(
                        &actor,
                        PendingReply::StorageMutate { kind, host },
                        json!({ "to": actor, "type": "editItem", "data": data }),
                    );
                }
            }
            DevToolsClientCommand::RemoveStorageItem { kind, host, name } => {
                if let Some(actor) = self.storage_actors.get(&kind).cloned() {
                    self.send_req(
                        &actor,
                        PendingReply::StorageMutate {
                            kind,
                            host: host.clone(),
                        },
                        json!({ "to": actor, "type": "removeItem", "host": host, "name": name }),
                    );
                }
            }
            DevToolsClientCommand::ClearStorage { kind, host } => {
                if let Some(actor) = self.storage_actors.get(&kind).cloned() {
                    self.send_req(
                        &actor,
                        PendingReply::StorageMutate {
                            kind,
                            host: host.clone(),
                        },
                        json!({ "to": actor, "type": "removeAll", "host": host }),
                    );
                }
            }
            DevToolsClientCommand::OpenIndexedDbPath { host, path } => {
                self.mutate_snapshot(|snap| {
                    snap.idb_current_path = path.clone().map(|p| (host.clone(), p));
                });
                self.fetch_storage_objects(StorageKind::IndexedDb, &host, path.as_deref());
            }
            DevToolsClientCommand::EnableAccessibility => {
                if let Some(pa) = self.parent_a11y_actor.clone() {
                    self.send_req(
                        &pa,
                        PendingReply::ParentA11yEnable,
                        json!({ "to": pa, "type": "enable" }),
                    );
                }
                if let Some(a11y) = self.a11y_actor.clone() {
                    self.send_req(
                        &a11y,
                        PendingReply::A11yGetWalker,
                        json!({ "to": a11y, "type": "getWalker" }),
                    );
                }
            }
            DevToolsClientCommand::ToggleA11yNode { actor } => {
                let will_expand = {
                    let mut snap = self.snapshot.lock().unwrap_or_else(|e| e.into_inner());
                    if snap.a11y_expanded.contains(&actor) {
                        snap.a11y_expanded.remove(&actor);
                        false
                    } else {
                        snap.a11y_expanded.insert(actor.clone());
                        true
                    }
                };
                self.version.fetch_add(1, Ordering::Relaxed);
                if will_expand {
                    self.send_req(
                        &actor,
                        PendingReply::A11yNodeChildren {
                            parent_actor: actor.clone(),
                        },
                        json!({ "to": actor, "type": "children" }),
                    );
                }
            }
            DevToolsClientCommand::SelectA11yNode { actor } => {
                self.mutate_snapshot(|snap| snap.selected_a11y_node = Some(actor.clone()));
                self.send_req(
                    &actor,
                    PendingReply::A11yNodeHydrate { actor: actor.clone() },
                    json!({ "to": actor, "type": "hydrate" }),
                );
                self.send_req(
                    &actor,
                    PendingReply::A11yNodeRelations { actor: actor.clone() },
                    json!({ "to": actor, "type": "getRelations" }),
                );
            }
            DevToolsClientCommand::InspectA11yDomNode { actor } => {
                if let Some(walker) = self.walker_actor.clone() {
                    self.send_req(
                        &walker,
                        PendingReply::WalkerNodeFromA11y,
                        json!({
                            "to": walker,
                            "type": "getNodeFromActor",
                            "actorID": actor,
                            "path": ["rawAccessible", "DOMNode"]
                        }),
                    );
                }
            }
        }
    }

    fn select_dom_node(&mut self, actor: &str) {
        self.mutate_snapshot(|snap| {
            snap.selected_node = Some(actor.to_string());
            snap.applied_rules.clear();
            snap.computed_styles.clear();
            snap.box_model = None;
            snap.used_fonts.clear();
            snap.layout_overlays.clear();
        });
        if let Some(ps) = self.page_style_actor.clone() {
            self.send_req(
                &ps,
                PendingReply::AppliedStyles {
                    node_actor: actor.to_string(),
                },
                json!({ "to": ps, "type": "getApplied", "node": actor, "inherited": true, "matchedSelectors": true }),
            );
            self.send_req(
                &ps,
                PendingReply::ComputedStyles {
                    node_actor: actor.to_string(),
                },
                json!({ "to": ps, "type": "getComputed", "node": actor }),
            );
            self.send_req(
                &ps,
                PendingReply::BoxModel {
                    node_actor: actor.to_string(),
                },
                json!({ "to": ps, "type": "getLayout", "node": actor }),
            );
            self.send_req(
                &ps,
                PendingReply::UsedFonts {
                    node_actor: actor.to_string(),
                },
                json!({ "to": ps, "type": "getUsedFontFaces", "node": actor }),
            );
        }
        if let Some(li) = self.layout_inspector_actor.clone() {
            self.send_req(
                &li,
                PendingReply::CurrentFlexbox {
                    node_actor: actor.to_string(),
                },
                json!({ "to": li, "type": "getCurrentFlexbox", "node": actor }),
            );
            self.send_req(
                &li,
                PendingReply::CurrentGrid {
                    node_actor: actor.to_string(),
                },
                json!({ "to": li, "type": "getCurrentGrid", "node": actor }),
            );
        }
    }

    fn request_children(&mut self, parent_actor: &str, auto_depth: u8) {
        if let Some(walker) = self.walker_actor.clone() {
            self.send_req(
                &walker,
                PendingReply::WalkerChildren {
                    parent_actor: parent_actor.to_string(),
                    auto_depth,
                },
                json!({ "to": walker, "type": "children", "node": parent_actor }),
            );
        }
    }

    fn fetch_network_details(&mut self, net_actor: &str) {
        self.send_req(
            net_actor,
            PendingReply::NetRequestHeaders {
                net_actor: net_actor.to_string(),
            },
            json!({ "to": net_actor, "type": "getRequestHeaders" }),
        );
        self.send_req(
            net_actor,
            PendingReply::NetResponseHeaders {
                net_actor: net_actor.to_string(),
            },
            json!({ "to": net_actor, "type": "getResponseHeaders" }),
        );
        self.send_req(
            net_actor,
            PendingReply::NetRequestPostData {
                net_actor: net_actor.to_string(),
            },
            json!({ "to": net_actor, "type": "getRequestPostData" }),
        );
        self.send_req(
            net_actor,
            PendingReply::NetResponseContent {
                net_actor: net_actor.to_string(),
            },
            json!({ "to": net_actor, "type": "getResponseContent" }),
        );
        self.send_req(
            net_actor,
            PendingReply::NetEventTimings {
                net_actor: net_actor.to_string(),
            },
            json!({ "to": net_actor, "type": "getEventTimings" }),
        );
    }

    fn fetch_storage_objects(&mut self, kind: StorageKind, host: &str, idb_name: Option<&str>) {
        if let Some(actor) = self.storage_actors.get(&kind).cloned() {
            let mut req = json!({
                "to": actor,
                "type": "getStoreObjects",
                "host": host,
                "options": { "offset": 0, "size": 50 }
            });
            if let Some(name) = idb_name {
                req["names"] = json!([name]);
            }
            self.send_req(
                &actor,
                PendingReply::StorageObjects {
                    kind,
                    host: host.to_string(),
                },
                req,
            );
        }
    }

    fn push_console(
        &mut self,
        level: ConsoleLevel,
        text: String,
        source: Option<String>,
        object_actors: Vec<(String, String)>,
        stacktrace: Vec<StackFrame>,
    ) {
        let id = self.next_console_id;
        self.next_console_id += 1;
        self.mutate_snapshot(|snap| {
            snap.console_entries.push(ConsoleEntry {
                id,
                level,
                text,
                source,
                object_actors,
                stacktrace,
            });
            if snap.console_entries.len() > MAX_CONSOLE_ENTRIES {
                let drop_n = snap.console_entries.len() - MAX_CONSOLE_ENTRIES;
                snap.console_entries.drain(0..drop_n);
            }
        });
    }

    fn handle_packet(&mut self, packet: Value) {
        let from = packet
            .get("from")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        // Handle unprompted events first (they carry a "type" field and do not consume reply queue slots,
        // EXCEPT watchRootNode's initial `root-available` and ParentAccessibilityActor's `canBeDisabledChange`
        // which are followed immediately by an empty `{}` reply!).
        if let Some(ev_type) = packet.get("type").and_then(Value::as_str) {
            match ev_type {
                "target-available-form" => {
                    if let Some(target) = packet.get("target") {
                        self.handle_target_available(target);
                    }
                    return;
                }
                "target-destroyed-form" => {
                    self.clear_target_actors();
                    let persist = self.persist_logs;
                    self.mutate_snapshot(|snap| {
                        snap.root_actor = None;
                        snap.nodes.clear();
                        snap.children.clear();
                        snap.expanded.clear();
                        snap.selected_node = None;
                        snap.applied_rules.clear();
                        snap.computed_styles.clear();
                        snap.box_model = None;
                        snap.used_fonts.clear();
                        snap.layout_overlays.clear();
                        snap.stylesheets.clear();
                        snap.stylesheet_texts.clear();
                        snap.selected_stylesheet = None;
                        snap.sources.clear();
                        snap.source_texts.clear();
                        snap.breakable_lines.clear();
                        snap.debug_paused = false;
                        snap.debug_frames.clear();
                        snap.debug_scopes.clear();
                        if !persist {
                            snap.console_entries.clear();
                            snap.network_entries.clear();
                            snap.selected_network_actor = None;
                        }
                    });
                    return;
                }
                "resources-available-array" => {
                    self.handle_resources_available(&packet);
                    return;
                }
                "resources-updated-array" => {
                    self.handle_resources_updated(&packet);
                    return;
                }
                "evaluationResult" => {
                    self.handle_evaluation_result(&packet);
                    return;
                }
                "newMutations" => {
                    if let Some(walker) = self.walker_actor.clone() {
                        self.send_req(
                            &walker,
                            PendingReply::WalkerMutations,
                            json!({ "to": walker, "type": "getMutations" }),
                        );
                    }
                    return;
                }
                "root-available" => {
                    if let Some(node_val) = packet.get("node")
                        && let Some(node) = DomNode::from_rdp(node_val)
                    {
                        let root_actor = node.actor.clone();
                        self.mutate_snapshot(|snap| {
                            snap.root_actor = Some(root_actor.clone());
                            snap.nodes.insert(root_actor.clone(), node);
                            snap.expanded.insert(root_actor.clone());
                        });
                        self.request_children(&root_actor, 2);
                    }
                    return;
                }
                "root-destroyed" => {
                    self.mutate_snapshot(|snap| {
                        snap.root_actor = None;
                        snap.nodes.clear();
                        snap.children.clear();
                        snap.expanded.clear();
                        snap.selected_node = None;
                    });
                    return;
                }
                "pickerNodeHovered" | "pickerNodePreviewed" => {
                    if let Some(node_obj) = packet.get("node") {
                        self.ingest_disconnected_node(node_obj, false, false);
                    }
                    return;
                }
                "pickerNodePicked" => {
                    self.mutate_snapshot(|snap| snap.picker_active = false);
                    if let Some(node_obj) = packet.get("node") {
                        self.ingest_disconnected_node(node_obj, true, true);
                    }
                    return;
                }
                "pickerNodeCanceled" => {
                    self.mutate_snapshot(|snap| snap.picker_active = false);
                    return;
                }
                "inspectObject" => {
                    if let Some(dom_ref) = packet.pointer("/objectActor/contentDomReference")
                        && let Some(walker) = self.walker_actor.clone()
                    {
                        self.send_req(
                            &walker,
                            PendingReply::WalkerNodeFromRef,
                            json!({
                                "to": walker,
                                "type": "getNodeActorFromContentDomReference",
                                "contentDomReference": dom_ref
                            }),
                        );
                    }
                    return;
                }
                "storesUpdate" | "storesCleared" => {
                    self.handle_cmd(DevToolsClientCommand::RefreshStorage);
                    return;
                }
                "init" => {
                    if self.a11y_actor.as_deref() == Some(from.as_str()) {
                        self.mutate_snapshot(|snap| snap.a11y_enabled = true);
                        self.send_req(
                            &from,
                            PendingReply::A11yGetWalker,
                            json!({ "to": from, "type": "getWalker" }),
                        );
                    }
                    return;
                }
                "frameUpdate" | "tabListChanged" | "canBeDisabledChange" | "audited" => return,
                _ => {}
            }
        }

        let pending = self.replies.get_mut(&from).and_then(VecDeque::pop_front);
        let Some(reply) = pending else {
            return;
        };

        if let Some(err) = packet.get("error").and_then(Value::as_str) {
            let msg = packet.get("message").and_then(Value::as_str).unwrap_or(err);
            match reply {
                PendingReply::GetTab => {
                    self.disconnect_state(DevToolsConnectionState::Error(msg.to_string()));
                }
                PendingReply::WalkerQuerySelector => {
                    self.mutate_snapshot(|snap| snap.status_toast = Some(format!("No match: {msg}")));
                }
                _ => {}
            }
            return;
        }

        match reply {
            PendingReply::GetRoot => {
                self.parent_a11y_actor = packet
                    .get("parentAccessibilityActor")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
            }
            PendingReply::GetTab => {
                let Some(tab) = packet.get("tab") else {
                    self.disconnect_state(DevToolsConnectionState::Error(
                        "Active tab not found in DevTools".into(),
                    ));
                    return;
                };
                let Some(tab_actor) = tab.get("actor").and_then(Value::as_str).map(ToString::to_string) else {
                    return;
                };
                let url = tab.get("url").and_then(Value::as_str).unwrap_or_default().to_string();
                let title = tab.get("title").and_then(Value::as_str).unwrap_or_default().to_string();
                self.mutate_snapshot(|snap| {
                    snap.connection = DevToolsConnectionState::Connected;
                    snap.target_url = url;
                    snap.target_title = title;
                });
                self.send_req(
                    &tab_actor,
                    PendingReply::GetWatcher,
                    json!({ "to": tab_actor, "type": "getWatcher" }),
                );
            }
            PendingReply::GetWatcher => {
                let Some(watcher) = packet.get("actor").and_then(Value::as_str).map(ToString::to_string) else {
                    return;
                };
                self.watcher_actor = Some(watcher.clone());
                self.send_req(
                    &watcher,
                    PendingReply::GetBreakpointList,
                    json!({ "to": watcher, "type": "getBreakpointListActor" }),
                );
                self.send_req(
                    &watcher,
                    PendingReply::GetThreadConfig,
                    json!({ "to": watcher, "type": "getThreadConfigurationActor" }),
                );
                self.send_req(
                    &watcher,
                    PendingReply::WatchTargets,
                    json!({ "to": watcher, "type": "watchTargets", "targetType": "frame" }),
                );
                self.send_req(
                    &watcher,
                    PendingReply::WatchResources,
                    json!({
                        "to": watcher,
                        "type": "watchResources",
                        "resourceTypes": [
                            "console-message",
                            "error-message",
                            "network-event",
                            "cookies",
                            "local-storage",
                            "session-storage",
                            "indexed-db",
                            "source",
                            "thread-state",
                            "document-event"
                        ]
                    }),
                );
            }
            PendingReply::GetBreakpointList => {
                self.breakpoint_list_actor = packet
                    .get("breakpointList")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
            }
            PendingReply::GetThreadConfig => {
                self.thread_config_actor = packet
                    .pointer("/configuration/actor")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
            }
            PendingReply::WatchTargets | PendingReply::WatchResources | PendingReply::ListFrames => {}
            PendingReply::GetWalker => {
                if let Some(walker_obj) = packet.get("walker")
                    && let Some(walker_actor) = walker_obj.get("actor").and_then(Value::as_str).map(ToString::to_string)
                {
                    self.walker_actor = Some(walker_actor.clone());
                    if let Some(root_val) = walker_obj.get("root")
                        && let Some(root) = DomNode::from_rdp(root_val)
                    {
                        let root_actor = root.actor.clone();
                        self.mutate_snapshot(|snap| {
                            snap.root_actor = Some(root_actor.clone());
                            snap.nodes.insert(root_actor.clone(), root);
                            snap.expanded.insert(root_actor.clone());
                        });
                        self.request_children(&root_actor, 2);
                    }
                    self.send_req(
                        &walker_actor,
                        PendingReply::WatchRootNodeAck,
                        json!({ "to": walker_actor, "type": "watchRootNode" }),
                    );
                    self.send_req(
                        &walker_actor,
                        PendingReply::GetLayoutInspector,
                        json!({ "to": walker_actor, "type": "getLayoutInspector" }),
                    );
                }
            }
            PendingReply::WatchRootNodeAck => {
                self.ready_for_inspect.store(true, Ordering::Relaxed);
                self.version.fetch_add(1, Ordering::Relaxed);
            }
            PendingReply::GetLayoutInspector => {
                self.layout_inspector_actor = packet
                    .pointer("/actor/actor")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
            }
            PendingReply::GetPageStyle => {
                self.page_style_actor = packet
                    .pointer("/pageStyle/actor")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
            }
            PendingReply::GetHighlighter { kind } => {
                let actor = packet
                    .pointer("/highlighter/actor")
                    .and_then(Value::as_str)
                    .map(ToString::to_string);
                match kind {
                    "flex" => self.flex_highlighter_actor = actor,
                    "grid" => self.grid_highlighter_actor = actor,
                    _ => self.highlighter_actor = actor,
                }
            }
            PendingReply::WalkerChildren {
                parent_actor,
                auto_depth,
            } => {
                let mut child_ids = Vec::new();
                let mut auto_expand = Vec::new();
                let mut auto_select = None;
                if let Some(arr) = packet.get("nodes").and_then(Value::as_array) {
                    self.mutate_snapshot(|snap| {
                        for item in arr {
                            let Some(mut node) = DomNode::from_rdp(item) else {
                                continue;
                            };
                            if node.parent.is_none() {
                                node.parent = Some(parent_actor.clone());
                            }
                            let id = node.actor.clone();
                            let lower = node.display_name.to_ascii_lowercase();
                            if auto_depth > 0 && node.num_children > 0 && matches!(lower.as_str(), "html" | "body") {
                                snap.expanded.insert(id.clone());
                                auto_expand.push(id.clone());
                            }
                            if snap.selected_node.is_none() && lower == "body" {
                                auto_select = Some(id.clone());
                            }
                            snap.nodes.insert(id.clone(), node);
                            child_ids.push(id);
                        }
                        snap.children.insert(parent_actor.clone(), child_ids);
                    });
                }
                for next in auto_expand {
                    self.request_children(&next, auto_depth.saturating_sub(1));
                }
                if let Some(sel) = auto_select {
                    self.select_dom_node(&sel);
                }
            }
            PendingReply::WalkerMutations => {
                let mut refresh_parents = HashSet::new();
                if let Some(muts) = packet.get("mutations").and_then(Value::as_array) {
                    self.mutate_snapshot(|snap| {
                        for m in muts {
                            let Some(target) = m.get("target").and_then(Value::as_str) else {
                                continue;
                            };
                            match m.get("type").and_then(Value::as_str).unwrap_or_default() {
                                "attributes" => {
                                    if let Some(node) = snap.nodes.get_mut(target)
                                        && let Some(attr) = m.get("attributeName").and_then(Value::as_str)
                                    {
                                        node.attrs.retain(|(k, _)| k != attr);
                                        if let Some(v) = m.get("newValue").and_then(Value::as_str) {
                                            node.attrs.push((attr.to_string(), v.to_string()));
                                        }
                                    }
                                }
                                "characterData" => {
                                    if let Some(node) = snap.nodes.get_mut(target)
                                        && let Some(v) = m.get("newValue").and_then(Value::as_str)
                                    {
                                        node.node_value = Some(v.to_string());
                                        node.short_value = Some(v.to_string());
                                    }
                                }
                                "childList" if snap.expanded.contains(target) => {
                                    refresh_parents.insert(target.to_string());
                                }
                                _ => {}
                            }
                        }
                    });
                }
                for p in refresh_parents {
                    self.request_children(&p, 0);
                }
            }
            PendingReply::WalkerQuerySelector => {
                if packet.get("node").is_some_and(|v| !v.is_null()) {
                    self.ingest_disconnected_node(&packet, true, false);
                }
            }
            PendingReply::WalkerOuterHtml { node_actor } => {
                if let Some(val) = packet.get("value").and_then(Value::as_str) {
                    self.mutate_snapshot(|snap| {
                        snap.outer_html_cache = Some((node_actor, val.to_string()));
                    });
                }
            }
            PendingReply::WalkerDomMutated { parent_actor } => {
                let refresh = parent_actor.or_else(|| {
                    self.snapshot
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .root_actor
                        .clone()
                });
                if let Some(p) = refresh {
                    self.request_children(&p, 0);
                }
                let sel = self
                    .snapshot
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .selected_node
                    .clone();
                if let Some(s) = sel {
                    self.select_dom_node(&s);
                }
            }
            PendingReply::WalkerNodeFromRef => {
                if let Some(nf) = packet.get("nodeFront")
                    && !nf.is_null()
                {
                    self.ingest_disconnected_node(nf, true, true);
                }
            }
            PendingReply::WalkerNodeFromA11y => {
                if let Some(nf) = packet.get("node")
                    && !nf.is_null()
                {
                    self.ingest_disconnected_node(nf, true, true);
                }
            }
            PendingReply::AppliedStyles { node_actor } => {
                let rules = parse_applied_rules(&packet, &self.snapshot);
                self.mutate_snapshot(|snap| {
                    if snap.selected_node.as_deref() == Some(node_actor.as_str()) {
                        snap.applied_rules = rules;
                    }
                });
            }
            PendingReply::ComputedStyles { node_actor } => {
                let mut computed = Vec::new();
                if let Some(obj) = packet.get("computed").and_then(Value::as_object) {
                    for (k, v) in obj {
                        let val = v.get("value").and_then(Value::as_str).unwrap_or_default();
                        if !val.is_empty() {
                            computed.push((k.clone(), val.to_string()));
                        }
                    }
                }
                computed.sort_by(|a, b| a.0.cmp(&b.0));
                self.mutate_snapshot(|snap| {
                    if snap.selected_node.as_deref() == Some(node_actor.as_str()) {
                        snap.computed_styles = computed;
                    }
                });
            }
            PendingReply::BoxModel { node_actor } => {
                let bm = parse_box_model(&packet);
                self.mutate_snapshot(|snap| {
                    if snap.selected_node.as_deref() == Some(node_actor.as_str()) {
                        snap.box_model = Some(bm);
                    }
                });
            }
            PendingReply::UsedFonts { node_actor } => {
                let mut fonts = Vec::new();
                if let Some(arr) = packet.get("fontFaces").and_then(Value::as_array) {
                    for f in arr {
                        fonts.push(UsedFontFace {
                            name: f.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
                            css_family: f
                                .get("CSSFamilyName")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            weight: f
                                .get("weight")
                                .and_then(Value::as_i64)
                                .map(|w| w.to_string())
                                .unwrap_or_default(),
                            style: f.get("style").and_then(Value::as_str).unwrap_or_default().to_string(),
                        });
                    }
                }
                self.mutate_snapshot(|snap| {
                    if snap.selected_node.as_deref() == Some(node_actor.as_str()) {
                        snap.used_fonts = fonts;
                    }
                });
            }
            PendingReply::CurrentFlexbox { node_actor } => {
                if let Some(fb) = packet.get("flexbox")
                    && !fb.is_null()
                    && let Some(actor) = fb.get("actor").and_then(Value::as_str)
                {
                    let container = fb
                        .get("containerNodeActorID")
                        .and_then(Value::as_str)
                        .unwrap_or(&node_actor)
                        .to_string();
                    let label = self
                        .snapshot
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .nodes
                        .get(&container)
                        .map(DomNode::breadcrumb_label)
                        .unwrap_or_else(|| container.clone());
                    let active = self.active_flex_node.as_deref() == Some(container.as_str());
                    self.mutate_snapshot(|snap| {
                        snap.layout_overlays
                            .retain(|o| !(o.kind == "flex" && o.node_actor == container));
                        snap.layout_overlays.push(LayoutOverlayItem {
                            actor: actor.to_string(),
                            node_actor: container,
                            label,
                            kind: "flex",
                            active,
                        });
                    });
                }
            }
            PendingReply::CurrentGrid { node_actor } => {
                if let Some(g) = packet.get("grid")
                    && !g.is_null()
                    && let Some(actor) = g.get("actor").and_then(Value::as_str)
                {
                    let container = g
                        .get("containerNodeActorID")
                        .and_then(Value::as_str)
                        .unwrap_or(&node_actor)
                        .to_string();
                    let label = self
                        .snapshot
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .nodes
                        .get(&container)
                        .map(DomNode::breadcrumb_label)
                        .unwrap_or_else(|| container.clone());
                    let active = self.active_grid_node.as_deref() == Some(container.as_str());
                    self.mutate_snapshot(|snap| {
                        snap.layout_overlays
                            .retain(|o| !(o.kind == "grid" && o.node_actor == container));
                        snap.layout_overlays.push(LayoutOverlayItem {
                            actor: actor.to_string(),
                            node_actor: container,
                            label,
                            kind: "grid",
                            active,
                        });
                    });
                }
            }
            PendingReply::Autocomplete => {
                let matches: Vec<String> = packet
                    .get("matches")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .take(10)
                            .map(ToString::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                self.mutate_snapshot(|snap| snap.autocomplete_matches = matches);
            }
            PendingReply::ObjectProps { actor } => {
                let mut props = Vec::new();
                if let Some(own) = packet.get("ownProperties").and_then(Value::as_object) {
                    for (k, desc) in own {
                        let val = desc.get("value").or_else(|| desc.get("get")).unwrap_or(&Value::Null);
                        let (preview, child_actor) = format_grip_with_actor(val);
                        props.push(ObjectProperty {
                            name: k.clone(),
                            preview,
                            object_actor: child_actor,
                            is_prototype: false,
                        });
                    }
                }
                if let Some(proto) = packet.get("prototype")
                    && !proto.is_null()
                {
                    let (preview, child_actor) = format_grip_with_actor(proto);
                    props.push(ObjectProperty {
                        name: "[[Prototype]]".into(),
                        preview,
                        object_actor: child_actor,
                        is_prototype: true,
                    });
                }
                self.mutate_snapshot(|snap| {
                    snap.expanded_objects.insert(actor, props);
                });
            }
            PendingReply::ThreadSources => {
                if let Some(arr) = packet.get("sources").and_then(Value::as_array) {
                    for s in arr {
                        self.ingest_source(s);
                    }
                }
            }
            PendingReply::ThreadFrames => {
                let mut frames = Vec::new();
                if let Some(arr) = packet.get("frames").and_then(Value::as_array) {
                    for f in arr {
                        let Some(actor) = f.get("actor").and_then(Value::as_str) else {
                            continue;
                        };
                        let display_name = f
                            .get("displayName")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .unwrap_or("(anonymous)")
                            .to_string();
                        let source_actor = f
                            .pointer("/where/actor")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        let line = f.pointer("/where/line").and_then(Value::as_u64).unwrap_or(1) as u32;
                        let column = f.pointer("/where/column").and_then(Value::as_u64).unwrap_or(0) as u32;
                        frames.push(DebugFrame {
                            actor: actor.to_string(),
                            display_name,
                            source_actor,
                            line,
                            column,
                        });
                    }
                }
                let first = frames.first().cloned();
                self.mutate_snapshot(|snap| {
                    snap.debug_frames = frames;
                    snap.selected_frame_actor = first.as_ref().map(|f| f.actor.clone());
                });
                if let Some(f) = first {
                    if !f.source_actor.is_empty() {
                        self.handle_cmd(DevToolsClientCommand::SelectSource { actor: f.source_actor });
                    }
                    self.send_req(
                        &f.actor,
                        PendingReply::FrameEnvironment,
                        json!({ "to": f.actor, "type": "getEnvironment" }),
                    );
                }
            }
            PendingReply::SourceText { actor } => {
                if let Some(src) = packet.get("source").and_then(Value::as_str) {
                    self.mutate_snapshot(|snap| {
                        snap.source_texts.insert(actor, src.to_string());
                    });
                }
            }
            PendingReply::SourceBreakableLines { actor } => {
                let set: HashSet<u32> = packet
                    .get("lines")
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(Value::as_u64).map(|l| l as u32).collect())
                    .unwrap_or_default();
                self.mutate_snapshot(|snap| {
                    snap.breakable_lines.insert(actor, set);
                });
            }
            PendingReply::FrameEnvironment => {
                let scopes = parse_environment_chain(&packet);
                self.mutate_snapshot(|snap| snap.debug_scopes = scopes);
            }
            PendingReply::NetRequestHeaders { net_actor } => {
                let headers = parse_headers(&packet);
                self.mutate_snapshot(|snap| {
                    if let Some(e) = snap.network_entries.iter_mut().find(|e| e.actor == net_actor) {
                        e.request_headers = headers;
                        e.details_loaded = true;
                    }
                });
            }
            PendingReply::NetResponseHeaders { net_actor } => {
                let headers = parse_headers(&packet);
                self.mutate_snapshot(|snap| {
                    if let Some(e) = snap.network_entries.iter_mut().find(|e| e.actor == net_actor) {
                        e.response_headers = headers;
                    }
                });
            }
            PendingReply::NetRequestPostData { net_actor } => {
                let body = packet
                    .pointer("/postData/text")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(MAX_BODY_PREVIEW_CHARS).collect());
                self.mutate_snapshot(|snap| {
                    if let Some(e) = snap.network_entries.iter_mut().find(|e| e.actor == net_actor) {
                        e.request_body = body;
                    }
                });
            }
            PendingReply::NetResponseContent { net_actor } => {
                let text = packet
                    .pointer("/content/text")
                    .and_then(Value::as_str)
                    .map(|s| s.chars().take(MAX_BODY_PREVIEW_CHARS).collect::<String>());
                let is_b64 = packet.pointer("/content/encoding").and_then(Value::as_str) == Some("base64");
                self.mutate_snapshot(|snap| {
                    if let Some(e) = snap.network_entries.iter_mut().find(|e| e.actor == net_actor) {
                        e.response_body = text;
                        e.response_is_base64 = is_b64;
                        e.details_loaded = true;
                    }
                });
            }
            PendingReply::NetEventTimings { net_actor } => {
                let t = packet.get("timings").unwrap_or(&Value::Null);
                let timings = NetworkTimings {
                    blocked: t.get("blocked").and_then(Value::as_i64).unwrap_or(0),
                    dns: t.get("dns").and_then(Value::as_i64).unwrap_or(0),
                    connect: t.get("connect").and_then(Value::as_i64).unwrap_or(0),
                    ssl: t.get("ssl").and_then(Value::as_i64).unwrap_or(0),
                    send: t.get("send").and_then(Value::as_i64).unwrap_or(0),
                    wait: t.get("wait").and_then(Value::as_i64).unwrap_or(0),
                    receive: t.get("receive").and_then(Value::as_i64).unwrap_or(0),
                    total_time: packet.get("totalTime").and_then(Value::as_i64).unwrap_or(0),
                };
                self.mutate_snapshot(|snap| {
                    if let Some(e) = snap.network_entries.iter_mut().find(|e| e.actor == net_actor) {
                        e.timings = Some(timings);
                    }
                });
            }
            PendingReply::StyleSheetText { resource_id } => {
                if let Some(text) = packet.get("text").and_then(Value::as_str) {
                    self.mutate_snapshot(|snap| {
                        snap.stylesheet_texts.insert(resource_id, text.to_string());
                    });
                }
            }
            PendingReply::StorageObjects { kind, host } => {
                let items = parse_storage_objects(kind, &host, &packet);
                self.mutate_snapshot(|snap| {
                    snap.storage_items.insert((kind, host), items);
                });
            }
            PendingReply::StorageAddFollowup {
                kind,
                host,
                name,
                value,
            } => {
                if !value.is_empty() && value != "value" {
                    self.handle_cmd(DevToolsClientCommand::EditStorageItem {
                        kind,
                        host: host.clone(),
                        field: "value".into(),
                        key: name,
                        old_value: "value".into(),
                        new_value: value,
                    });
                } else {
                    self.fetch_storage_objects(kind, &host, None);
                }
            }
            PendingReply::StorageMutate { kind, host } => {
                let idb_path = if kind == StorageKind::IndexedDb {
                    self.snapshot
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .idb_current_path
                        .as_ref()
                        .filter(|(h, _)| h == &host)
                        .map(|(_, p)| p.clone())
                } else {
                    None
                };
                self.fetch_storage_objects(kind, &host, idb_path.as_deref());
            }
            PendingReply::ParentA11yEnable => {
                self.mutate_snapshot(|snap| snap.a11y_enabled = true);
            }
            PendingReply::A11yGetWalker => {
                if let Some(walker) = packet
                    .pointer("/walker/actor")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                {
                    self.a11y_walker_actor = Some(walker.clone());
                    self.mutate_snapshot(|snap| snap.a11y_enabled = true);
                    self.send_req(
                        &walker,
                        PendingReply::A11yWalkerChildren,
                        json!({ "to": walker, "type": "children" }),
                    );
                }
            }
            PendingReply::A11yWalkerChildren => {
                let mut roots = Vec::new();
                if let Some(arr) = packet.get("children").and_then(Value::as_array) {
                    self.mutate_snapshot(|snap| {
                        for item in arr {
                            if let Some(node) = parse_a11y_node(item, None) {
                                roots.push(node.actor.clone());
                                snap.a11y_nodes.insert(node.actor.clone(), node);
                            }
                        }
                        snap.a11y_roots = roots.clone();
                    });
                }
                for root in roots {
                    self.mutate_snapshot(|snap| {
                        snap.a11y_expanded.insert(root.clone());
                    });
                    self.send_req(
                        &root,
                        PendingReply::A11yNodeChildren {
                            parent_actor: root.clone(),
                        },
                        json!({ "to": root, "type": "children" }),
                    );
                }
            }
            PendingReply::A11yNodeChildren { parent_actor } => {
                let mut kids = Vec::new();
                if let Some(arr) = packet.get("children").and_then(Value::as_array) {
                    self.mutate_snapshot(|snap| {
                        for item in arr {
                            if let Some(node) = parse_a11y_node(item, Some(&parent_actor)) {
                                kids.push(node.actor.clone());
                                snap.a11y_nodes.insert(node.actor.clone(), node);
                            }
                        }
                        snap.a11y_children.insert(parent_actor, kids);
                    });
                }
            }
            PendingReply::A11yNodeHydrate { actor } => {
                let p = packet.get("properties").unwrap_or(&Value::Null);
                self.mutate_snapshot(|snap| {
                    let base = snap.a11y_nodes.get(&actor).cloned().unwrap_or_default();
                    let entry = snap.selected_a11y_props.get_or_insert_with(|| A11yNodeProperties {
                        actor: actor.clone(),
                        role: base.role.clone(),
                        name: base.name.clone(),
                        ..Default::default()
                    });
                    entry.actor = actor;
                    entry.role = base.role;
                    entry.name = base.name;
                    entry.description = p
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    entry.value = p.get("value").and_then(Value::as_str).unwrap_or_default().to_string();
                    entry.dom_node_type = p.get("domNodeType").and_then(Value::as_u64).unwrap_or(0) as u16;
                    entry.index_in_parent = p.get("indexInParent").and_then(Value::as_i64).unwrap_or(-1) as i32;
                    entry.states = p
                        .get("states")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_str).map(ToString::to_string).collect())
                        .unwrap_or_default();
                });
            }
            PendingReply::A11yNodeRelations { actor } => {
                let mut rels = Vec::new();
                if let Some(arr) = packet.get("relations").and_then(Value::as_array) {
                    for r in arr {
                        let rtype = r.get("type").and_then(Value::as_str).unwrap_or_default();
                        if let Some(targets) = r.get("targets").and_then(Value::as_array) {
                            for t in targets {
                                let role = t.get("role").and_then(Value::as_str).unwrap_or_default();
                                let name = t.get("name").and_then(Value::as_str).unwrap_or_default();
                                rels.push((rtype.to_string(), format!("{role} \"{name}\"")));
                            }
                        }
                    }
                }
                self.mutate_snapshot(|snap| {
                    if let Some(props) = snap.selected_a11y_props.as_mut()
                        && props.actor == actor
                    {
                        props.relations = rels;
                    }
                });
            }
            PendingReply::Highlight
            | PendingReply::EvalJsAck
            | PendingReply::WalkerPick
            | PendingReply::ThreadAttach
            | PendingReply::ThreadAction
            | PendingReply::BreakpointMutate => {}
        }
    }

    fn handle_target_available(&mut self, target: &Value) {
        if let Some(frame) = target.get("actor").and_then(Value::as_str).map(ToString::to_string) {
            self.frame_actor = Some(frame.clone());
            // Flush deferred post-navigation document events per LibDevTools FrameActor.
            self.send_req(
                &frame,
                PendingReply::ListFrames,
                json!({ "to": frame, "type": "listFrames" }),
            );
        }
        if let Some(url) = target.get("url").and_then(Value::as_str) {
            let title = target
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let url = url.to_string();
            self.mutate_snapshot(|snap| {
                snap.target_url = url;
                snap.target_title = title;
            });
        }
        if let Some(console) = target.get("consoleActor").and_then(Value::as_str) {
            self.console_actor = Some(console.to_string());
        }
        if let Some(ss) = target.get("styleSheetsActor").and_then(Value::as_str) {
            self.stylesheets_actor = Some(ss.to_string());
        }
        if let Some(a11y) = target.get("accessibilityActor").and_then(Value::as_str) {
            self.a11y_actor = Some(a11y.to_string());
        }
        if let Some(thread) = target
            .get("threadActor")
            .and_then(Value::as_str)
            .map(ToString::to_string)
        {
            self.thread_actor = Some(thread.clone());
            self.send_req(
                &thread,
                PendingReply::ThreadAttach,
                json!({ "to": thread, "type": "attach" }),
            );
            self.send_req(
                &thread,
                PendingReply::ThreadSources,
                json!({ "to": thread, "type": "sources" }),
            );
        }
        if let Some(inspector) = target
            .get("inspectorActor")
            .and_then(Value::as_str)
            .map(ToString::to_string)
        {
            self.inspector_actor = Some(inspector.clone());
            self.send_req(
                &inspector,
                PendingReply::GetWalker,
                json!({ "to": inspector, "type": "getWalker" }),
            );
            self.send_req(
                &inspector,
                PendingReply::GetPageStyle,
                json!({ "to": inspector, "type": "getPageStyle" }),
            );
            self.send_req(
                &inspector,
                PendingReply::GetHighlighter { kind: "box" },
                json!({ "to": inspector, "type": "getHighlighterByType", "typeName": "BoxModelHighlighter" }),
            );
            self.send_req(
                &inspector,
                PendingReply::GetHighlighter { kind: "flex" },
                json!({ "to": inspector, "type": "getHighlighterByType", "typeName": "FlexboxHighlighter" }),
            );
            self.send_req(
                &inspector,
                PendingReply::GetHighlighter { kind: "grid" },
                json!({ "to": inspector, "type": "getHighlighterByType", "typeName": "CssGridHighlighter" }),
            );
        }
    }

    fn ingest_disconnected_node(&mut self, val: &Value, select: bool, bump_inspect_seq: bool) {
        let mut selected_actor = None;
        let mut parents_to_link = Vec::new();
        self.mutate_snapshot(|snap| {
            if let Some(parents) = val.get("newParents").and_then(Value::as_array) {
                for p in parents {
                    if let Some(node) = DomNode::from_rdp(p) {
                        let id = node.actor.clone();
                        snap.expanded.insert(id.clone());
                        parents_to_link.push(id.clone());
                        snap.nodes.insert(id, node);
                    }
                }
            }
            if let Some(node_val) = val.get("node")
                && let Some(node) = DomNode::from_rdp(node_val)
            {
                let id = node.actor.clone();
                if let Some(p) = node.parent.clone() {
                    snap.expanded.insert(p.clone());
                    parents_to_link.push(p);
                }
                snap.nodes.insert(id.clone(), node);
                selected_actor = Some(id);
            }
            if bump_inspect_seq {
                snap.last_inspected_seq = snap.last_inspected_seq.saturating_add(1);
            }
        });
        for p in parents_to_link {
            let missing = !self
                .snapshot
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .children
                .contains_key(&p);
            if missing {
                self.request_children(&p, 0);
            }
        }
        if let Some(actor) = selected_actor {
            // Walk up known parents and expand every ancestor so the node is visible in the DOM tree.
            self.mutate_snapshot(|snap| {
                let mut cur = snap.nodes.get(&actor).and_then(|n| n.parent.clone());
                let mut guard = 0;
                while let Some(p) = cur {
                    if guard > 64 {
                        break;
                    }
                    guard += 1;
                    snap.expanded.insert(p.clone());
                    cur = snap.nodes.get(&p).and_then(|n| n.parent.clone());
                }
            });
            if select {
                self.select_dom_node(&actor);
            }
        }
    }

    fn ingest_source(&mut self, item: &Value) {
        let Some(actor) = item.get("actor").and_then(Value::as_str) else {
            return;
        };
        let url = item.get("url").and_then(Value::as_str).unwrap_or_default().to_string();
        let is_inline = item.get("isInlineSource").and_then(Value::as_bool).unwrap_or(false);
        let display_name = if url.is_empty() {
            format!(
                "(inline #{})",
                item.get("sourceStartLine").and_then(Value::as_u64).unwrap_or(1)
            )
        } else {
            url.rsplit('/')
                .find(|s| !s.is_empty())
                .unwrap_or(&url)
                .split('?')
                .next()
                .unwrap_or(&url)
                .to_string()
        };
        let src = DebugSource {
            actor: actor.to_string(),
            url,
            display_name,
            introduction_type: item
                .get("introductionType")
                .and_then(Value::as_str)
                .unwrap_or("script")
                .to_string(),
            is_inline,
            start_line: item.get("sourceStartLine").and_then(Value::as_u64).unwrap_or(1) as u32,
        };
        let mut auto_select = None;
        self.mutate_snapshot(|snap| {
            if !snap.sources.iter().any(|s| s.actor == src.actor) {
                if snap.selected_source.is_none() {
                    auto_select = Some(src.actor.clone());
                }
                snap.sources.push(src);
            }
        });
        if let Some(a) = auto_select {
            self.handle_cmd(DevToolsClientCommand::SelectSource { actor: a });
        }
    }

    fn handle_resources_available(&mut self, packet: &Value) {
        let Some(groups) = packet.get("array").and_then(Value::as_array) else {
            return;
        };
        for group in groups {
            let Some(pair) = group.as_array() else { continue };
            let Some(kind_str) = pair.first().and_then(Value::as_str) else {
                continue;
            };
            let Some(items) = pair.get(1).and_then(Value::as_array) else {
                continue;
            };
            match kind_str {
                "console-message" => {
                    for item in items {
                        let level = ConsoleLevel::parse(item.get("level").and_then(Value::as_str).unwrap_or("log"));
                        let mut parts = Vec::new();
                        let mut obj_actors = Vec::new();
                        if let Some(args) = item.get("arguments").and_then(Value::as_array) {
                            for arg in args {
                                let (txt, actor) = format_grip_with_actor(arg);
                                if let Some(a) = actor {
                                    obj_actors.push((a, txt.clone()));
                                }
                                parts.push(txt);
                            }
                        }
                        let text = parts.join(" ");
                        let filename = item.get("filename").and_then(Value::as_str).unwrap_or_default();
                        let line = item.get("lineNumber").and_then(Value::as_u64).unwrap_or(0);
                        let source = if filename.is_empty() {
                            None
                        } else {
                            let short = filename.rsplit('/').next().unwrap_or(filename);
                            Some(if line > 0 {
                                format!("{short}:{line}")
                            } else {
                                short.to_string()
                            })
                        };
                        let stacktrace = parse_stacktrace(item.get("stacktrace"));
                        self.push_console(level, text, source, obj_actors, stacktrace);
                    }
                }
                "error-message" => {
                    for item in items {
                        let err = item.get("pageError").unwrap_or(item);
                        let msg = err
                            .pointer("/exception/preview/message")
                            .or_else(|| err.get("errorMessage"))
                            .and_then(Value::as_str)
                            .unwrap_or("Uncaught error")
                            .to_string();
                        let name = err
                            .pointer("/exception/preview/name")
                            .and_then(Value::as_str)
                            .unwrap_or("Error");
                        let text = if msg.starts_with(name) {
                            msg
                        } else {
                            format!("{name}: {msg}")
                        };
                        let stack_str = err.pointer("/exception/preview/stack").and_then(Value::as_str);
                        let stacktrace = stack_str.map(parse_stack_string).unwrap_or_default();
                        self.push_console(ConsoleLevel::Error, text, None, Vec::new(), stacktrace);
                    }
                }
                "network-event" => {
                    for item in items {
                        let Some(actor) = item.get("actor").and_then(Value::as_str) else {
                            continue;
                        };
                        let resource_id = item.get("resourceId").and_then(Value::as_u64).unwrap_or(0);
                        self.net_by_resource.insert(resource_id, actor.to_string());
                        let entry = NetworkEntry {
                            actor: actor.to_string(),
                            resource_id,
                            started_ms: item.get("timeStamp").and_then(Value::as_i64).unwrap_or(0),
                            method: item.get("method").and_then(Value::as_str).unwrap_or("GET").to_string(),
                            url: item.get("url").and_then(Value::as_str).unwrap_or_default().to_string(),
                            cause_type: item
                                .pointer("/cause/type")
                                .and_then(Value::as_str)
                                .unwrap_or("other")
                                .to_string(),
                            is_xhr: item.get("isXHR").and_then(Value::as_bool).unwrap_or(false),
                            from_cache: item.get("fromCache").and_then(Value::as_bool).unwrap_or(false),
                            ..Default::default()
                        };
                        self.mutate_snapshot(|snap| {
                            if let Some(existing) = snap.network_entries.iter_mut().find(|e| e.actor == entry.actor) {
                                *existing = entry;
                            } else {
                                snap.network_entries.push(entry);
                                if snap.network_entries.len() > MAX_NETWORK_ENTRIES {
                                    let drop_n = snap.network_entries.len() - MAX_NETWORK_ENTRIES;
                                    snap.network_entries.drain(0..drop_n);
                                }
                            }
                        });
                    }
                }
                "stylesheet" => {
                    let mut first_sheet = None;
                    for item in items {
                        let Some(rid) = item.get("resourceId").and_then(Value::as_str) else {
                            continue;
                        };
                        let href = item.get("href").and_then(Value::as_str).map(ToString::to_string);
                        let title = item.get("title").and_then(Value::as_str).map(ToString::to_string);
                        let display_name = href
                            .as_deref()
                            .and_then(|h| h.rsplit('/').find(|s| !s.is_empty()))
                            .map(|s| s.split('?').next().unwrap_or(s).to_string())
                            .or_else(|| title.clone())
                            .unwrap_or_else(|| {
                                format!(
                                    "<inline style #{}>",
                                    item.get("styleSheetIndex").and_then(Value::as_u64).unwrap_or(0) + 1
                                )
                            });
                        let info = StyleSheetInfo {
                            resource_id: rid.to_string(),
                            href,
                            title,
                            display_name,
                            rule_count: item.get("ruleCount").and_then(Value::as_u64).unwrap_or(0) as usize,
                            system: item.get("system").and_then(Value::as_bool).unwrap_or(false),
                            disabled: item.get("disabled").and_then(Value::as_bool).unwrap_or(false),
                        };
                        self.mutate_snapshot(|snap| {
                            if !snap.stylesheets.iter().any(|s| s.resource_id == info.resource_id) {
                                if snap.selected_stylesheet.is_none() && !info.system {
                                    first_sheet = Some(info.resource_id.clone());
                                }
                                snap.stylesheets.push(info);
                            }
                        });
                    }
                    if let Some(rid) = first_sheet {
                        self.handle_cmd(DevToolsClientCommand::SelectStyleSheet { resource_id: rid });
                    }
                }
                "source" => {
                    for item in items {
                        self.ingest_source(item);
                    }
                }
                "thread-state" => {
                    for item in items {
                        match item.get("state").and_then(Value::as_str).unwrap_or_default() {
                            "paused" => {
                                let reason = item
                                    .pointer("/why/type")
                                    .and_then(Value::as_str)
                                    .unwrap_or("paused")
                                    .to_string();
                                self.mutate_snapshot(|snap| {
                                    snap.debug_paused = true;
                                    snap.debug_pause_reason = reason;
                                });
                                if let Some(thread) = self.thread_actor.clone() {
                                    self.send_req(
                                        &thread,
                                        PendingReply::ThreadFrames,
                                        json!({ "to": thread, "type": "frames", "start": 0, "count": 40 }),
                                    );
                                }
                            }
                            "resumed" => {
                                self.mutate_snapshot(|snap| {
                                    snap.debug_paused = false;
                                    snap.debug_pause_reason.clear();
                                    snap.debug_frames.clear();
                                    snap.selected_frame_actor = None;
                                    snap.debug_scopes.clear();
                                });
                            }
                            _ => {}
                        }
                    }
                }
                other => {
                    if let Some(kind) = StorageKind::from_resource_key(other) {
                        for item in items {
                            let Some(actor) = item.get("actor").and_then(Value::as_str) else {
                                continue;
                            };
                            self.storage_actors.insert(kind, actor.to_string());
                            let hosts: Vec<String> = item
                                .get("hosts")
                                .and_then(Value::as_object)
                                .map(|m| m.keys().cloned().collect())
                                .unwrap_or_default();
                            self.mutate_snapshot(|snap| {
                                snap.storage_hosts.insert(kind, hosts.clone());
                            });
                            for host in hosts {
                                self.fetch_storage_objects(kind, &host, None);
                            }
                        }
                    }
                }
            }
        }
    }

    fn handle_resources_updated(&mut self, packet: &Value) {
        let Some(groups) = packet.get("array").and_then(Value::as_array) else {
            return;
        };
        let mut reload_selected = None;
        for group in groups {
            let Some(pair) = group.as_array() else { continue };
            if pair.first().and_then(Value::as_str) != Some("network-event") {
                continue;
            }
            let Some(items) = pair.get(1).and_then(Value::as_array) else {
                continue;
            };
            for item in items {
                let resource_id = item.get("resourceId").and_then(Value::as_u64).unwrap_or(0);
                let Some(actor) = self.net_by_resource.get(&resource_id).cloned() else {
                    continue;
                };
                let updates = item.get("resourceUpdates").unwrap_or(&Value::Null);
                self.mutate_snapshot(|snap| {
                    let Some(entry) = snap.network_entries.iter_mut().find(|e| e.actor == actor) else {
                        return;
                    };
                    if let Some(status) = updates
                        .get("status")
                        .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                    {
                        entry.status = status as u16;
                    }
                    if let Some(st) = updates.get("statusText").and_then(Value::as_str) {
                        entry.status_text = st.to_string();
                    }
                    if let Some(mime) = updates.get("mimeType").and_then(Value::as_str) {
                        entry.mime_type = mime.to_string();
                    }
                    if let Some(sz) = updates.get("contentSize").and_then(Value::as_u64) {
                        entry.content_size = sz;
                    }
                    if let Some(ts) = updates.get("transferredSize").and_then(Value::as_u64) {
                        entry.transferred_size = ts;
                    }
                    if let Some(ms) = updates.get("totalTime").and_then(Value::as_u64) {
                        entry.total_time_ms = ms;
                    }
                    if let Some(fc) = updates.get("fromCache").and_then(Value::as_bool) {
                        entry.from_cache = fc;
                    }
                    if updates
                        .get("responseContentAvailable")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    {
                        entry.done = true;
                        if snap.selected_network_actor.as_deref() == Some(actor.as_str()) {
                            reload_selected = Some(actor.clone());
                        }
                    }
                });
            }
        }
        if let Some(actor) = reload_selected {
            self.fetch_network_details(&actor);
        }
    }

    fn handle_evaluation_result(&mut self, packet: &Value) {
        if packet.get("hasException").and_then(Value::as_bool).unwrap_or(false) {
            let msg = packet
                .get("exceptionMessage")
                .and_then(Value::as_str)
                .map(ToString::to_string)
                .unwrap_or_else(|| format_grip_with_actor(packet.get("exception").unwrap_or(&Value::Null)).0);
            self.push_console(ConsoleLevel::Error, msg, None, Vec::new(), Vec::new());
        } else {
            let (text, actor) = format_grip_with_actor(packet.get("result").unwrap_or(&Value::Null));
            let obj_actors = actor.map(|a| vec![(a, text.clone())]).unwrap_or_default();
            self.push_console(ConsoleLevel::Result, text, None, obj_actors, Vec::new());
        }
    }
}

pub(crate) fn format_grip(val: &Value) -> String {
    format_grip_with_actor(val).0
}

pub(crate) fn format_grip_with_actor(val: &Value) -> (String, Option<String>) {
    match val {
        Value::Null => ("null".to_string(), None),
        Value::Bool(b) => (b.to_string(), None),
        Value::Number(n) => (n.to_string(), None),
        Value::String(s) => (s.clone(), None),
        Value::Array(arr) => (
            format!("[{}]", arr.iter().map(format_grip).collect::<Vec<_>>().join(", ")),
            None,
        ),
        Value::Object(map) => {
            if let Some(t) = map.get("type").and_then(Value::as_str) {
                match t {
                    "undefined" | "null" | "NaN" | "Infinity" | "-Infinity" | "-0" => return (t.to_string(), None),
                    "longString" => {
                        return (
                            map.get("initial").and_then(Value::as_str).unwrap_or("…").to_string(),
                            None,
                        );
                    }
                    "BigInt" => {
                        return (
                            format!("{}n", map.get("text").and_then(Value::as_str).unwrap_or("0")),
                            None,
                        );
                    }
                    "object" => {
                        let actor = map.get("actor").and_then(Value::as_str).map(ToString::to_string);
                        let class = map.get("class").and_then(Value::as_str).unwrap_or("Object");
                        if let Some(preview) = map.get("preview") {
                            if let Some(items) = preview.get("items").and_then(Value::as_array) {
                                let inner = items.iter().take(6).map(format_grip).collect::<Vec<_>>().join(", ");
                                return (format!("{class}({inner})"), actor);
                            }
                            if let Some(node_name) = preview.get("nodeName").and_then(Value::as_str) {
                                return (format!("<{}>", node_name.to_ascii_lowercase()), actor);
                            }
                            if let Some(msg) = preview.get("message").and_then(Value::as_str) {
                                return (format!("{class}: {msg}"), actor);
                            }
                        }
                        if let Some(name) = map.get("name").and_then(Value::as_str) {
                            return (format!("{class} {name}()"), actor);
                        }
                        return (format!("{class} {{…}}"), actor);
                    }
                    _ => {}
                }
            }
            (val.to_string(), None)
        }
    }
}

fn parse_stacktrace(val: Option<&Value>) -> Vec<StackFrame> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .take(12)
        .map(|f| {
            let filename = f.get("filename").and_then(Value::as_str).unwrap_or_default();
            StackFrame {
                function_name: f
                    .get("functionName")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("(anonymous)")
                    .to_string(),
                filename: filename.rsplit('/').next().unwrap_or(filename).to_string(),
                line: f.get("lineNumber").and_then(Value::as_u64).unwrap_or(0) as u32,
                column: f.get("columnNumber").and_then(Value::as_u64).unwrap_or(0) as u32,
            }
        })
        .collect()
}

fn parse_stack_string(stack: &str) -> Vec<StackFrame> {
    stack
        .lines()
        .take(10)
        .filter(|l| !l.trim().is_empty())
        .map(|l| StackFrame {
            function_name: l.trim().to_string(),
            filename: String::new(),
            line: 0,
            column: 0,
        })
        .collect()
}

fn parse_environment_chain(env: &Value) -> Vec<DebugScope> {
    let mut scopes = Vec::new();
    let mut cur = Some(env);
    let mut guard = 0;
    while let Some(e) = cur {
        if guard > 16 || e.is_null() || e.as_object().is_none_or(|m| m.is_empty()) {
            break;
        }
        guard += 1;
        let kind = e.get("type").and_then(Value::as_str).unwrap_or("scope");
        let title = match kind {
            "function" => {
                let name = e
                    .pointer("/function/displayName")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("anonymous");
                format!("Function ({name})")
            }
            "block" => "Block".to_string(),
            "object" => "Global / Object".to_string(),
            other => other.to_string(),
        };
        let mut bindings = Vec::new();
        if let Some(vars) = e.pointer("/bindings/variables").and_then(Value::as_object) {
            for (k, desc) in vars {
                let (preview, actor) = format_grip_with_actor(desc.get("value").unwrap_or(&Value::Null));
                bindings.push(ObjectProperty {
                    name: k.clone(),
                    preview,
                    object_actor: actor,
                    is_prototype: false,
                });
            }
        }
        if let Some(obj) = e.get("object")
            && !obj.is_null()
        {
            let (preview, actor) = format_grip_with_actor(obj);
            bindings.push(ObjectProperty {
                name: "<object>".into(),
                preview,
                object_actor: actor,
                is_prototype: false,
            });
        }
        scopes.push(DebugScope { title, bindings });
        cur = e.get("parent");
    }
    scopes
}

fn parse_applied_rules(packet: &Value, snapshot: &Arc<Mutex<DevToolsSnapshot>>) -> Vec<AppliedStyleRule> {
    let mut out = Vec::new();
    let Some(entries) = packet.get("entries").and_then(Value::as_array) else {
        return out;
    };
    let snap_guard = snapshot.lock().unwrap_or_else(|e| e.into_inner());
    for entry in entries {
        let Some(rule) = entry.get("rule") else { continue };
        let actor = rule
            .get("actor")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let is_inline = rule.get("type").and_then(Value::as_u64) == Some(100);
        let is_system = entry.get("isSystem").and_then(Value::as_bool).unwrap_or(false);
        let selector = if is_inline {
            "element".to_string()
        } else {
            rule.get("selectors")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "rule".to_string())
        };
        let source = if is_inline {
            "inline".to_string()
        } else if is_system {
            "user agent".to_string()
        } else {
            rule.get("parentStyleSheet")
                .and_then(Value::as_str)
                .and_then(|rid| snap_guard.stylesheets.iter().find(|s| s.resource_id == rid))
                .map(|s| s.display_name.clone())
                .unwrap_or_else(|| "stylesheet".to_string())
        };
        let inherited_from = entry.get("inherited").and_then(Value::as_str).map(|a| {
            snap_guard
                .nodes
                .get(a)
                .map(DomNode::breadcrumb_label)
                .unwrap_or_else(|| a.to_string())
        });
        let declarations: Vec<CssDeclaration> = rule
            .get("declarations")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|d| {
                        let name = d.get("name").and_then(Value::as_str)?.to_string();
                        let value = d.get("value").and_then(Value::as_str).unwrap_or_default().to_string();
                        let important = d.get("priority").and_then(Value::as_str) == Some("important");
                        let valid = d.get("isValid").and_then(Value::as_bool).unwrap_or(true);
                        Some(CssDeclaration {
                            name,
                            value,
                            important,
                            valid,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.push(AppliedStyleRule {
            actor,
            selector,
            source,
            is_inline,
            is_system,
            inherited_from,
            declarations,
        });
    }
    out
}

fn parse_box_model(packet: &Value) -> BoxModelLayout {
    let field = |k: &str| {
        packet
            .get(k)
            .map(|v| match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => "0".to_string(),
            })
            .unwrap_or_else(|| "0".to_string())
    };
    BoxModelLayout {
        width: field("width"),
        height: field("height"),
        display: field("display"),
        position: field("position"),
        box_sizing: field("box-sizing"),
        float: field("float"),
        line_height: field("line-height"),
        z_index: field("z-index"),
        margin: [
            field("margin-top"),
            field("margin-right"),
            field("margin-bottom"),
            field("margin-left"),
        ],
        border: [
            field("border-top-width"),
            field("border-right-width"),
            field("border-bottom-width"),
            field("border-left-width"),
        ],
        padding: [
            field("padding-top"),
            field("padding-right"),
            field("padding-bottom"),
            field("padding-left"),
        ],
    }
}

fn parse_headers(packet: &Value) -> Vec<(String, String)> {
    packet
        .get("headers")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|h| {
                    let name = h.get("name").and_then(Value::as_str)?.to_string();
                    let value = h.get("value").and_then(Value::as_str).unwrap_or_default().to_string();
                    Some((name, value))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_storage_objects(kind: StorageKind, host: &str, packet: &Value) -> Vec<StorageEntry> {
    let mut out = Vec::new();
    let Some(arr) = packet.get("data").and_then(Value::as_array) else {
        return out;
    };
    for item in arr {
        match kind {
            StorageKind::Cookies => {
                let name = item.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                let value = item
                    .get("value")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let unique_key = item
                    .get("uniqueKey")
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                    .unwrap_or_else(|| name.clone());
                let domain = item.get("host").and_then(Value::as_str).unwrap_or(host).to_string();
                let path = item.get("path").and_then(Value::as_str).unwrap_or("/").to_string();
                let is_secure = item.get("isSecure").and_then(Value::as_bool).unwrap_or(false);
                let is_http_only = item.get("isHttpOnly").and_then(Value::as_bool).unwrap_or(false);
                let same_site = item
                    .get("sameSite")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let size = item.get("size").and_then(Value::as_u64).unwrap_or(0) as usize;
                let mut flags = vec![path.clone()];
                if is_secure {
                    flags.push("Secure".to_string());
                }
                if is_http_only {
                    flags.push("HttpOnly".to_string());
                }
                if !same_site.is_empty() {
                    flags.push(same_site.clone());
                }
                out.push(StorageEntry {
                    name,
                    value,
                    extra: flags.join(" · "),
                    host: host.to_string(),
                    unique_key,
                    domain,
                    path,
                    is_secure,
                    is_http_only,
                    same_site,
                    size,
                    idb_subpath: None,
                });
            }
            StorageKind::IndexedDb => {
                if let Some(db) = item.get("db").and_then(Value::as_str) {
                    let version = item.get("version").and_then(Value::as_u64).unwrap_or(1);
                    let stores = item.get("objectStores").and_then(Value::as_u64).unwrap_or(0);
                    let unique_key = item
                        .get("uniqueKey")
                        .and_then(Value::as_str)
                        .map(ToString::to_string)
                        .unwrap_or_else(|| format!("[\"{db} (default)\"]"));
                    out.push(StorageEntry {
                        name: db.to_string(),
                        value: format!("v{version} · {stores} stores"),
                        extra: "database".to_string(),
                        host: host.to_string(),
                        unique_key: unique_key.clone(),
                        idb_subpath: Some(unique_key),
                        ..Default::default()
                    });
                } else if let Some(store) = item.get("objectStore").and_then(Value::as_str) {
                    let key_path = item
                        .get("keyPath")
                        .map(|v| if v.is_null() { "none".to_string() } else { v.to_string() })
                        .unwrap_or_default();
                    out.push(StorageEntry {
                        name: store.to_string(),
                        value: format!("keyPath: {key_path}"),
                        extra: "objectStore".to_string(),
                        host: host.to_string(),
                        unique_key: store.to_string(),
                        idb_subpath: Some(store.to_string()),
                        ..Default::default()
                    });
                } else {
                    let name = item
                        .get("name")
                        .map(|v| v.as_str().map(ToString::to_string).unwrap_or_else(|| v.to_string()))
                        .unwrap_or_default();
                    let value = item
                        .get("value")
                        .map(|v| v.as_str().map(ToString::to_string).unwrap_or_else(|| v.to_string()))
                        .unwrap_or_default();
                    out.push(StorageEntry {
                        name: name.clone(),
                        value,
                        extra: "record".to_string(),
                        host: host.to_string(),
                        unique_key: name,
                        ..Default::default()
                    });
                }
            }
            StorageKind::LocalStorage | StorageKind::SessionStorage => {
                let name = item.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                let value = item
                    .get("value")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                out.push(StorageEntry {
                    name: name.clone(),
                    value,
                    host: host.to_string(),
                    unique_key: name,
                    ..Default::default()
                });
            }
        }
    }
    out
}

fn parse_a11y_node(item: &Value, parent: Option<&str>) -> Option<A11yNode> {
    let actor = item.get("actor").and_then(Value::as_str)?.to_string();
    Some(A11yNode {
        actor,
        role: item
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        name: item.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
        child_count: item.get("childCount").and_then(Value::as_u64).unwrap_or(0) as u32,
        parent: parent.map(ToString::to_string),
    })
}

/// Pretty-prints JSON strings when valid, otherwise returns the original string.
pub fn pretty_print_if_json(raw: &str) -> String {
    let trimmed = raw.trim();
    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && let Ok(val) = serde_json::from_str::<Value>(trimmed)
        && let Ok(pretty) = serde_json::to_string_pretty(&val)
    {
        return pretty;
    }
    raw.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dom_node_and_formats_summary() {
        let v = json!({
            "actor": "server1-node7",
            "nodeType": 1,
            "nodeName": "DIV",
            "displayName": "div",
            "attrs": [
                { "name": "id", "value": "hero" },
                { "name": "class", "value": "card dark" }
            ],
            "numChildren": 3,
            "isDisplayed": true
        });
        let node = DomNode::from_rdp(&v).expect("dom node");
        assert_eq!(node.summary(), "<div id=\"hero\" class=\"card dark\">");
        assert_eq!(node.breadcrumb_label(), "div#hero.card.dark");
        assert_eq!(node.num_children, 3);
    }

    #[test]
    fn formats_rdp_console_grips() {
        assert_eq!(format_grip(&json!({"type": "undefined"})), "undefined");
        assert_eq!(format_grip(&json!({"type": "BigInt", "text": "42"})), "42n");
        let (preview, actor) = format_grip_with_actor(&json!({
            "type": "object",
            "actor": "server1-obj4",
            "class": "Array",
            "preview": { "items": [1, 2, 3] }
        }));
        assert_eq!(preview, "Array(1, 2, 3)");
        assert_eq!(actor.as_deref(), Some("server1-obj4"));
    }

    #[test]
    fn parses_styles_box_model_and_storage() {
        let snap = Arc::new(Mutex::new(DevToolsSnapshot::default()));
        let applied = parse_applied_rules(
            &json!({
                "entries": [{
                    "isSystem": false,
                    "rule": {
                        "actor": "r1",
                        "type": 1,
                        "selectors": ["main#app"],
                        "declarations": [
                            { "name": "display", "value": "flex", "priority": "important", "isValid": true }
                        ]
                    }
                }]
            }),
            &snap,
        );
        assert_eq!(applied.len(), 1);
        assert_eq!(applied[0].selector, "main#app");
        assert!(applied[0].declarations[0].important);

        let bm = parse_box_model(&json!({
            "width": 640, "height": 480, "display": "block", "position": "static",
            "box-sizing": "border-box", "margin-top": "8px", "padding-left": "12px"
        }));
        assert_eq!(bm.width, "640");
        assert_eq!(bm.margin[0], "8px");
        assert_eq!(bm.padding[3], "12px");

        let cookies = parse_storage_objects(
            StorageKind::Cookies,
            "https://example.org",
            &json!({
                "data": [{ "name": "sid", "value": "abc", "path": "/", "isSecure": true, "isHttpOnly": true, "sameSite": "Strict", "uniqueKey": "sid|k" }]
            }),
        );
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].unique_key, "sid|k");
        assert_eq!(cookies[0].extra, "/ · Secure · HttpOnly · Strict");
    }

    #[test]
    fn network_category_and_curl_generation() {
        let entry = NetworkEntry {
            method: "POST".into(),
            url: "https://example.org/api".into(),
            mime_type: "application/json".into(),
            is_xhr: true,
            request_headers: vec![("content-type".into(), "application/json".into())],
            request_body: Some("{\"a\":1}".into()),
            ..Default::default()
        };
        assert_eq!(entry.category(), "xhr");
        let curl = entry.to_curl();
        assert!(curl.contains("curl 'https://example.org/api' -X POST"));
        assert!(curl.contains("-H 'content-type: application/json'"));
        assert!(curl.contains("--data-raw '{\"a\":1}'"));
    }

    #[test]
    fn pretty_prints_json_cleanly() {
        let out = pretty_print_if_json("{\"a\":1,\"b\":[2,3]}");
        assert!(out.contains('\n'));
        assert_eq!(pretty_print_if_json("plain text"), "plain text");
    }
}
