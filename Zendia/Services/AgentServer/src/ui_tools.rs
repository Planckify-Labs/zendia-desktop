/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Interactive agent UI tools (`ui_table`, `ui_show`, `ui_guide`), partial JSON/HTML preview helpers, and sandboxed
//! document builder.
//!
//! Ported from `ZendiaAgentUi.sys.mjs`.

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::sync::LazyLock;
use url::Url;

pub const UI_TOOLS: &[&str] = &["ui_table", "ui_show", "ui_guide"];

const MAX_TITLE: usize = 120;
const MAX_NOTE: usize = 600;
const MAX_CELL: usize = 400;
const MAX_COLUMNS: usize = 24;
const MAX_ROWS: usize = 500;
const MAX_ID: usize = 64;
const MAX_PAGE: usize = 512 * 1024;
pub const MAX_PROMPT: usize = 4000;
pub const MIN_PAGE_HEIGHT: u32 = 48;
pub const MAX_PAGE_HEIGHT: u32 = 900;
const DEFAULT_PAGE_HEIGHT: u32 = 200;

pub const UI_INSTRUCTIONS: &str = r#"Showing answers in the panel, after CopilotKit's Open Intelligent UI playbook:
- Answer in text when a few sentences do. For things that share the same fields (products across tabs, search results, issues, prices) call ui_table instead of writing a Markdown table. When an answer is clearer to see or to use than to read (a chart, a diagram of how something works, a calculator, a comparison with adjustable weights) call ui_show, after reading ui_guide.
- Use values you read from pages or the user gave you. Label sample values and assumptions where the user sees them. Never invent prices, data or sources.
- Do not repeat in your answer what a table or page already shows, and do not build the same one again after it was shown; add a sentence only if it helps."#;

pub fn ui_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "ui_table",
            "description": "Show a table in the user's panel, which they can sort, filter, copy as CSV and open rows from. Use it for comparisons and lists read from pages instead of a Markdown table. Call it again with the same id to update the table in place, for example while you read more tabs: the new rows replace the old. A row with tab (an id like t3) brings that tab to the front when clicked; one with url opens it. Say in note where the values came from and what is assumed.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Your name for the table, to update it later" },
                    "title": { "type": "string" },
                    "columns": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "The column names"
                    },
                    "rows": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "cells": {
                                    "type": "array",
                                    "items": { "type": ["string", "number", "null"] },
                                    "description": "One value per column, units included"
                                },
                                "tab": { "type": "string" },
                                "url": { "type": "string" }
                            },
                            "required": ["cells"]
                        }
                    },
                    "note": { "type": "string" }
                },
                "required": ["title", "columns", "rows"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "ui_show",
            "description": "Show a page of your own in the user's panel: a chart, diagram, calculator, simulation or any answer clearer to use than to read. Send the fields in this order, title, id, height, css, html, js, since the user watches the html arrive. html is body markup (no <html>, <head>, <style> or <script>), css styles it, js is a classic script run after it (no top-level await; import() inside async functions; three, d3, chart.js and gsap import bare). The page has the browser's theme as CSS variables (--color-text-primary, --color-background-secondary, --color-border-tertiary, --color-accent...), styled form controls and SVG color classes (c-blue, c-teal...). It has no storage or cookies, and no network but scripts from cdnjs.cloudflare.com, esm.sh, cdn.jsdelivr.net, unpkg.com and https images. A button the user clicks can call await zendia.sendPrompt({text}) to ask you a follow-up with the values it shows, zendia.openLink({url}) to open an https page in a tab, or zendia.focusTab({tab}) to bring a tab like t3 to the front; they refuse anything the user did not click. Read ui_guide before your first diagram or interactive page. Call it again with the same id to replace the page.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "id": { "type": "string", "description": "Your name for the page, to replace it later" },
                    "height": { "type": "number", "description": "Your estimate of its finished height in pixels" },
                    "css": { "type": "string" },
                    "html": { "type": "string" },
                    "js": { "type": "string" }
                },
                "required": ["title", "html"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "ui_guide",
            "description": "How to build good ui_show pages: topic diagrams for SVG diagrams of systems, processes and mechanisms; interactive for calculators, charts, comparisons, maps and 3D. Read the topic before you build one.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "topic": { "type": "string", "enum": ["diagrams", "interactive"] }
                },
                "required": ["topic"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true }
        }),
    ]
}

fn clean_value(v: &Value, max: usize) -> String {
    let raw = match v {
        Value::Null => return String::new(),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        other => other.to_string(),
    };
    clean_str(&raw, max)
}

fn clean_str(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut in_ws = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() && !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    out.trim().chars().take(max).collect()
}

pub fn web_address(value: Option<&Value>) -> Option<String> {
    let raw = value.and_then(Value::as_str)?;
    let parsed = Url::parse(raw).ok()?;
    matches!(parsed.scheme(), "http" | "https").then(|| parsed.to_string())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiTableRowData {
    pub cells: Vec<String>,
    pub tab: Option<String>,
    pub url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiTableData {
    pub id: Option<String>,
    pub title: String,
    pub columns: Vec<String>,
    pub rows: Vec<UiTableRowData>,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiPageData {
    pub id: Option<String>,
    pub title: String,
    pub height: u32,
    pub css: String,
    pub html: String,
    pub js: String,
    pub draft: bool,
}

pub fn page_height(value: Option<&Value>) -> u32 {
    let Some(h) = value.and_then(Value::as_f64) else {
        return DEFAULT_PAGE_HEIGHT;
    };
    if !h.is_finite() {
        return DEFAULT_PAGE_HEIGHT;
    }
    h.round().clamp(MIN_PAGE_HEIGHT as f64, MAX_PAGE_HEIGHT as f64) as u32
}

pub fn table_from_args(args: &Value) -> Result<UiTableData, String> {
    static TAB_ID_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^t\d+$").unwrap());
    let columns: Vec<String> = args
        .get("columns")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|col| {
                    if let Some(name) = col.get("name") {
                        clean_value(name, MAX_CELL)
                    } else {
                        clean_value(col, MAX_CELL)
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    if columns.is_empty() {
        return Err("ui_table needs columns, an array of column names.".to_string());
    }
    if columns.len() > MAX_COLUMNS {
        return Err(format!("ui_table takes at most {MAX_COLUMNS} columns."));
    }
    let Some(raw_rows) = args.get("rows").and_then(Value::as_array) else {
        return Err("ui_table needs rows, each {\"cells\": [...]}.".to_string());
    };
    if raw_rows.len() > MAX_ROWS {
        return Err(format!("ui_table takes at most {MAX_ROWS} rows."));
    }
    let mut rows = Vec::with_capacity(raw_rows.len());
    for (idx, row) in raw_rows.iter().enumerate() {
        let cells_arr = row.as_array().or_else(|| row.get("cells").and_then(Value::as_array));
        let Some(cells_arr) = cells_arr else {
            return Err(format!("Row {} has no cells array.", idx + 1));
        };
        let cells: Vec<String> = (0..columns.len())
            .map(|i| cells_arr.get(i).map(|v| clean_value(v, MAX_CELL)).unwrap_or_default())
            .collect();
        let tab = row
            .get("tab")
            .and_then(Value::as_str)
            .filter(|t| TAB_ID_RE.is_match(t))
            .map(str::to_string);
        let url = web_address(row.get("url"));
        rows.push(UiTableRowData { cells, tab, url });
    }
    let id = args.get("id").map(|v| clean_value(v, MAX_ID)).filter(|s| !s.is_empty());
    let title = args
        .get("title")
        .map(|v| clean_value(v, MAX_TITLE))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Table".to_string());
    let note = args.get("note").map(|v| clean_value(v, MAX_NOTE)).unwrap_or_default();
    Ok(UiTableData {
        id,
        title,
        columns,
        rows,
        note,
    })
}

pub fn page_from_args(args: &Value) -> Result<UiPageData, String> {
    let text = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let css = text("css");
    let html = text("html");
    let js = text("js");
    if html.trim().is_empty() {
        return Err("ui_show needs html, the page's body markup.".to_string());
    }
    if css.len() + html.len() + js.len() > MAX_PAGE {
        return Err("The page is too large: keep css, html and js under 512 KB together.".to_string());
    }
    let id = args.get("id").map(|v| clean_value(v, MAX_ID)).filter(|s| !s.is_empty());
    let title = args
        .get("title")
        .map(|v| clean_value(v, MAX_TITLE))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Untitled".to_string());
    Ok(UiPageData {
        id,
        title,
        height: page_height(args.get("height")),
        css,
        html,
        js,
        draft: false,
    })
}

/// Parses complete and in-progress string/number fields from a streamed `ui_show` JSON fragment.
pub fn partial_fields(json_text: &str) -> (Map<String, Value>, Option<String>) {
    let mut fields = Map::new();
    let Some(open_brace) = json_text.find('{') else {
        return (fields, None);
    };
    let bytes = json_text.as_bytes();
    let mut i = open_brace + 1;

    let skip = |idx: &mut usize| {
        while *idx < bytes.len() && matches!(bytes[*idx], b' ' | b'\t' | b'\r' | b'\n' | b',') {
            *idx += 1;
        }
    };

    let read_string = |idx: &mut usize| -> (String, bool) {
        let mut value = String::new();
        *idx += 1; // skip opening '"'
        while *idx < bytes.len() {
            let slice = &json_text[*idx..];
            let Some(ch) = slice.chars().next() else {
                break;
            };
            if ch == '"' {
                *idx += 1;
                return (value, true);
            }
            if ch != '\\' {
                value.push(ch);
                *idx += ch.len_utf8();
                continue;
            }
            if *idx + 1 >= bytes.len() {
                break;
            }
            let Some(next) = json_text[*idx + 1..].chars().next() else {
                break;
            };
            if next == 'u' {
                if *idx + 6 > bytes.len() || !json_text.is_char_boundary(*idx + 6) {
                    break;
                }
                let hex = &json_text[*idx + 2..*idx + 6];
                if let Ok(unit) = u16::from_str_radix(hex, 16) {
                    if (0xD800..=0xDBFF).contains(&unit) {
                        // UTF-16 high surrogate: expect a following \uXXXX low surrogate.
                        if *idx + 12 > bytes.len()
                            || !json_text.is_char_boundary(*idx + 12)
                            || &bytes[*idx + 6..*idx + 8] != b"\\u"
                        {
                            break;
                        }
                        if let Ok(low) = u16::from_str_radix(&json_text[*idx + 8..*idx + 12], 16)
                            && let Some(Ok(c)) = char::decode_utf16([unit, low]).next()
                        {
                            value.push(c);
                            *idx += 12;
                            continue;
                        }
                        break;
                    }
                    if let Some(c) = char::from_u32(u32::from(unit)) {
                        value.push(c);
                        *idx += 6;
                        continue;
                    }
                }
                break;
            }
            let mapped = match next {
                'b' => '\u{0008}',
                'f' => '\u{000C}',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                other => other,
            };
            value.push(mapped);
            *idx += 1 + next.len_utf8();
        }
        (value, false)
    };

    while i < bytes.len() {
        skip(&mut i);
        if i >= bytes.len() || bytes[i] != b'"' {
            break;
        }
        let (key, key_done) = read_string(&mut i);
        if !key_done {
            break;
        }
        skip(&mut i);
        if i >= bytes.len() || bytes[i] != b':' {
            break;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'"' {
            let (val, done) = read_string(&mut i);
            fields.insert(key.clone(), Value::String(val));
            if !done {
                return (fields, Some(key));
            }
            continue;
        }
        let start = i;
        while i < bytes.len() && !matches!(bytes[i], b',' | b'}' | b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let scalar = &json_text[start..i];
        if let Ok(parsed) = serde_json::from_str::<Value>(scalar) {
            fields.insert(key, parsed);
        } else {
            break;
        }
    }
    (fields, None)
}

/// Strips incomplete tags, `<style>`/`<script>`/`<head>` blocks, and trailing half-entities from streamed HTML.
pub fn partial_html(html: &str) -> String {
    static TRAILING_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]*$").unwrap());
    static BLOCK_TAGS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)<(style|script|head)\b[^>]*>.*?</(?:style|script|head)>").unwrap());
    static OPEN_BLOCK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)<(?:style|script|head)\b[^>]*>.*$").unwrap());
    static TRAILING_ENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"&[a-zA-Z0-9#]*$").unwrap());
    static BODY_OPEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<body[^>]*>(.*)").unwrap());
    static BODY_CLOSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)</body>.*").unwrap());

    let s = TRAILING_TAG.replace(html, "");
    let s = BLOCK_TAGS.replace_all(&s, "");
    let s = OPEN_BLOCK.replace(&s, "");
    let s = TRAILING_ENT.replace(&s, "");
    if let Some(caps) = BODY_OPEN.captures(&s) {
        let inner = caps.get(1).map_or("", |m| m.as_str());
        return BODY_CLOSE.replace(inner, "").into_owned();
    }
    s.into_owned()
}

pub fn ui_guide(topic: &str) -> Result<&'static str, String> {
    match topic {
        "diagrams" => Ok(GUIDE_DIAGRAMS),
        "interactive" => Ok(GUIDE_INTERACTIVE),
        other => Err(format!(
            "There is no guide {}; topics: diagrams, interactive.",
            serde_json::to_string(other).unwrap_or_else(|_| format!("\"{other}\""))
        )),
    }
}

const GUIDE_DIAGRAMS: &str = r#"# SVG diagrams (after Open Intelligent UI's svg-diagrams skill)

Use a diagram when a picture explains a system, process, architecture or mechanism better than text: how something works, structure and containment, flows and decisions, intuition for an abstract idea.

## Delivery
Put the SVG in ui_show's html. Declare any CSS (animation classes) in css, never in a <style> inside html. A static diagram needs no js. Elements stream top to bottom, so order them that way.

## Setup
<svg width="100%" viewBox="0 0 680 H" xmlns="http://www.w3.org/2000/svg" role="img" aria-labelledby="t d">
  <title id="t">Short title</title><desc id="d">One sentence of what it shows</desc>
  <defs>
    <marker id="arrow" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
      <path d="M2 1L8 5L2 9" fill="none" stroke="context-stroke" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>
    </marker>
  </defs>
</svg>
- 680 is the coordinate width; width="100%" scales it to the panel, which is narrow (about 400-900px), so keep labels at the sizes below.
- H = the lowest element's y + height + 40. Compute it, do not guess. Safe area: x 40 to 640, y 40 to H-40.
- The page's background is the theme's; do not paint one.

## Colors: classes, not hex
The browser's theme is light or dark, so never hard-code colors. Put a class on a group or shape:
c-blue, c-teal, c-green, c-amber, c-coral, c-red, c-pink, c-purple, c-gray.
A shape inside <g class="c-blue"> (or a shape with the class) gets the hue's tint as fill and the hue as stroke; text.th and text.t in it get a readable shade of the hue, text.ts the hue itself. Plain text: class t (14px), ts (12px, muted), th (14px, medium). Neutral boxes: <g class="box">. Connectors: class arr; annotation lines: class leader. Presentation attributes cannot read CSS variables; where you need a variable, write style="fill: var(--color-text-secondary)".
Color carries meaning, not sequence: 2-3 hues per diagram (warm for active or hot, cool for calm or passive, gray for structure).

## Type and layout
- Two sizes (14px labels, 12px subtitles), two weights (400, 500). Sentence case.
- Centered text in a box: text-anchor="middle" dominant-baseline="central".
- Width estimate: 14px text is about 8px a character, 12px about 7px; box width = max(title chars x 8, subtitle chars x 7) + 48.
- Borders stroke-width 0.5, connectors 1.5. rx 4 subtle, 8 emphasized, 20 large containers.
- One-line box 44px tall, two-line 56px. At least 60px between boxes, 24px padding inside.
- At most 4-5 nodes in a row. Every connector path has fill="none".

## Patterns
<g class="c-purple"><rect x="100" y="20" width="180" height="44" rx="8" stroke-width="0.5"/><text class="th" x="190" y="42" text-anchor="middle" dominant-baseline="central">Node title</text></g>
<g class="c-blue"><rect x="100" y="20" width="200" height="56" rx="8" stroke-width="0.5"/><text class="th" x="200" y="38" text-anchor="middle" dominant-baseline="central">Title</text><text class="ts" x="200" y="56" text-anchor="middle" dominant-baseline="central">Short subtitle</text></g>
<line class="arr" x1="200" y1="76" x2="200" y2="120" marker-end="url(#arrow)"/>
Dashed flow: add stroke-dasharray="4 3". Annotation: a class="leader" line to a 12px label in the right margin (x > 560).

## Kinds
1. Flowchart: sequences and decisions, one direction, arrows never cross unrelated boxes (route with L-bends), same-type boxes the same height.
2. Structural: containment, nested rects, 2-3 levels, 20px padding inside containers, different hues for parent and child.
3. Illustrative: intuition for how something works; freeform shapes following the subject, color for intensity, labels in the margin with leader lines, strokes never over text.

## Before you send
ViewBox height computed; nothing past x 640 or below H-40; text fits its boxes; no arrow through a box; every path connector fill="none"; every text has a class or fill.
For a complex subject send several small diagrams (3-5 nodes each, overview first) with a sentence between them, rather than one dense one. Do not invent data; label illustrative quantities with units."#;

const GUIDE_INTERACTIVE: &str = r#"# Interactive pages (after Open Intelligent UI's master playbook and advanced-visualization skill)

Use a page when it helps the user understand (a mechanism with a variable to change), compare (criteria and trade-offs; adjustable weights or filters only when they help decide) or get something done (a working tool: inputs, validated calculation, outputs, reset). For a plain list or comparison of things with the same fields, ui_table is better. Do not turn every answer into a dashboard.

## Contract
ui_show fields in this order: title, id, height (estimated finished height), css (all styles; lean), html (readable body markup, meaningful before scripts run), js (named functions, then a few calls).
js is a classic script: no top-level await, no static import. Import inside an async function and show failures:
  async function setup() {
    const { Chart } = await import("chart.js/auto");
    // build the chart
  }
  setup().catch(() => { document.getElementById("status").textContent = "The chart could not load."; });
Bare imports: three (and three/examples/jsm/...), d3, chart.js, gsap. Other scripts only from cdnjs.cloudflare.com, esm.sh, cdn.jsdelivr.net, unpkg.com. Stylesheets from those CDNs work as <link> inside html or @import in css.
There is no localStorage, sessionStorage, cookies, IndexedDB or fetch to other sites, no access to the panel or the tab, no forms that submit, no popups and no alert(). Images may come from any https address.

## The panel
The page sits in the browser's side panel, about 400-900px wide, in the browser's light or dark theme. Use the theme variables, never fixed colors: --color-text-primary/secondary/tertiary, --color-background-primary/secondary/tertiary, --color-border-primary/secondary/tertiary, --color-accent, and --color-text-info/success/warning/danger with matching --color-background-* tints. For canvas, read them with getComputedStyle(document.documentElement).getPropertyValue(...). Form controls, buttons, tables and links are already styled.
Layout that wraps: grid-template-columns: repeat(auto-fit, minmax(min(100%, 14rem), 1fr)). Bounded chart containers (a fixed height wrapper) and one chart updated on input, not recreated. The page's height follows its content; set height to your estimate.

## Data
Use the user's values or what you read from pages. Label sample values in the page. A chart does not fetch evidence; never invent live prices, weather or business data or source links. Show units, formulas and assumptions in the page.

## Controls
Real buttons (type="button"), labels tied to inputs, visible focus, keyboard use, a role="status" element for results and errors.
Validate numbers: input.valueAsNumber, Number.isFinite, domain limits, no zero divisors; never show NaN, Infinity or a stale result as valid. Format with Intl.NumberFormat. Reset puts inputs and results back together. Never eval what the user typed.
Sorting is a button in the header and keeps the current filter. Render strings with textContent, not HTML interpolation. Use labels and patterns as well as color, give canvas and SVG a text summary, and respect prefers-reduced-motion with pause and reset for animation.
3D: Three.js with lights, antialiasing, a responsive canvas, one animation loop, a visible error if WebGL fails. Prefer SVG or HTML when they explain it with less.

## Maps
Leaflet 1.9.4 from https://cdn.jsdelivr.net/npm/leaflet@1.9.4/dist/leaflet.js (add a script element in your async setup and await its load) with https://cdn.jsdelivr.net/npm/leaflet@1.9.4/dist/leaflet.css as a <link>. Tiles from a public https service with its attribution visible, for example OpenStreetMap (https://tile.openstreetmap.org/{z}/{x}/{y}.png, "© OpenStreetMap contributors", maxZoom 19). Give the map a fixed height (about 300px), call map.invalidateSize() after setup, scrollWheelZoom: false, L.circleMarker or L.divIcon markers. Coordinates you know only roughly are labeled approximate; lines between stops are not driving directions unless you have them.

## Asking you back
Sliders, filters and calculations stay in the page. A button the user clicks may ask you something with the values it shows:
  <button type="button" onclick="ask(this)">Ask about this scenario</button><p id="ask-status" role="status"></p>
  async function ask(button) {
    const status = document.getElementById("ask-status");
    button.disabled = true;
    try {
      await zendia.sendPrompt({ text: "Explain the assumptions behind 3 people splitting $120 with 15% tip." });
      status.textContent = "Asked.";
    } catch (e) {
      status.textContent = e.message;
    } finally {
      button.disabled = false;
    }
  }
Never call it on load, on a timer or on input changes: it refuses calls the user did not click. Label the button as something that asks. zendia.openLink({ url }) opens an https page in a new tab and zendia.focusTab({ tab: "t3" }) brings one of the user's tabs to the front, also only from a click; plain <a href="https://..."> links open in a new tab too. Each page stands on its own: a follow-up is a new turn, and you change an earlier page by calling ui_show again with its id."#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_fields_and_html_parse_streamed_ui_show() {
        let (fields, open) = partial_fields(r#"{"title":"Chart","height":320,"html":"<div>Hi</di"#);
        assert_eq!(fields.get("title").and_then(Value::as_str), Some("Chart"));
        assert_eq!(fields.get("height").and_then(Value::as_i64), Some(320));
        assert_eq!(open.as_deref(), Some("html"));
        assert_eq!(partial_html("<div>Hi<script>alert(1)</script><sp"), "<div>Hi");
    }

    #[test]
    fn partial_fields_decodes_utf16_surrogate_pairs_and_multibyte_utf8() {
        let raw = r#"{"title":"Rocket \uD83D\uDE80 café","html":"<p>🚀 café"#;
        let (fields, open) = partial_fields(raw);
        assert_eq!(fields.get("title").and_then(Value::as_str), Some("Rocket 🚀 café"));
        assert_eq!(fields.get("html").and_then(Value::as_str), Some("<p>🚀 café"));
        assert_eq!(open.as_deref(), Some("html"));
    }

    #[test]
    fn table_and_page_validation_enforces_limits() {
        let t = table_from_args(&json!({
            "title": "Prices",
            "columns": ["Item", "Price"],
            "rows": [{ "cells": ["A", "$10"], "tab": "t2", "url": "https://example.com" }]
        }))
        .unwrap();
        assert_eq!(t.rows.len(), 1);
        assert_eq!(t.rows[0].tab.as_deref(), Some("t2"));
        assert!(page_from_args(&json!({ "title": "Empty", "html": "   " })).is_err());
        assert!(ui_guide("diagrams").is_ok());
        assert!(ui_guide("interactive").is_ok());
        assert!(ui_guide("unknown").is_err());
    }
}
