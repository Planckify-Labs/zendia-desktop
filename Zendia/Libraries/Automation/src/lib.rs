/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The client side of the Automation World, the privileged isolated world inside each page.
//!
//! It finds, clicks, scrolls, selects, and reads elements, and gives them stable references. Vim hints, visual mode,
//! field navigation, CAPTCHA solving, and AI agents all use the same Automation World and element references. Requests
//! reach the page through the single generic embedder channel (`view_embedder_message` / `view_embedder_reply`).
//!
//! See `Zendia/Documentation/Architecture.md`, "Features".

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The isolated world identifier used inside `WebContent` for Zendia's Automation World.
pub const AUTOMATION_WORLD_NAME: &str = "zendia-automation";

/// The JavaScript runtime installed once per document inside the Automation World.
/// The automation world, with user activation given to the document before the script runs (Zendia's engine seam in
/// `PageClient::deliver_embedder_message_in_document`). For requests that start what the web reserves for user
/// gestures, such as Picture-in-Picture, when the user asked through Zendia's own UI.
pub const AUTOMATION_ACTIVATION_WORLD_NAME: &str = "zendia-automation#activation";

/// The `action` names of [`AutomationRequest::MediaElementControl`], as `runMediaElementControl` in
/// `automation_world.js` knows them. Senders use these, never their own strings: a name the page doesn't know does
/// nothing at all.
pub mod media_action {
    pub const PLAY: &str = "play";
    pub const PAUSE: &str = "pause";
    pub const TOGGLE_PLAY: &str = "toggle_play";
    /// To `value` seconds.
    pub const SEEK_TO: &str = "seek_to";
    /// By `value` seconds, back if negative.
    pub const SEEK_OFFSET: &str = "seek_offset";
    pub const TOGGLE_MUTE: &str = "toggle_mute";
    /// To `value`, 0 to 1.
    pub const SET_VOLUME: &str = "set_volume";
    pub const SET_PLAYBACK_RATE: &str = "set_playback_rate";
    pub const TOGGLE_SUBTITLES: &str = "toggle_subtitles";
    pub const SET_SUBTITLE_SIZE: &str = "set_subtitle_size";
    pub const PREVIOUS: &str = "previous";
    pub const NEXT: &str = "next";
    /// Needs user activation: send it in [`super::AUTOMATION_ACTIVATION_WORLD_NAME`].
    pub const ENTER_PIP: &str = "enter_pip";
    pub const EXIT_PIP: &str = "exit_pip";

    pub const ALL: &[&str] = &[
        PLAY,
        PAUSE,
        TOGGLE_PLAY,
        SEEK_TO,
        SEEK_OFFSET,
        TOGGLE_MUTE,
        SET_VOLUME,
        SET_PLAYBACK_RATE,
        TOGGLE_SUBTITLES,
        SET_SUBTITLE_SIZE,
        PREVIOUS,
        NEXT,
        ENTER_PIP,
        EXIT_PIP,
    ];
}

pub const AUTOMATION_WORLD_JS: &str = include_str!("automation_world.js");

/// Unmodified Mozilla Readability.js (Apache-2.0, vendored in `Zendia/Vendor/readability/`).
pub const READABILITY_JS: &str = include_str!("../../../Vendor/readability/Readability.js");

/// Unmodified Mozilla Readability-readerable.js (Apache-2.0, vendored in `Zendia/Vendor/readability/`).
pub const READABILITY_READERABLE_JS: &str = include_str!("../../../Vendor/readability/Readability-readerable.js");

/// What a jump labels on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JumpKind {
    /// Every control but the fields, labeled at once (`s`).
    Hints,
    /// Controls by some of their text, then a label (`gs`).
    Controls,
    /// The places a typed text occurs on the page, then a label (`S`).
    Text,
    /// Every paragraph and word, to grow the visual selection to one (`s` in visual mode).
    Words,
    /// Every paragraph and word, to say where visual mode starts (`v`).
    Land,
    /// The page's fields, when `i` finds several.
    Inputs,
    /// The page's scrollable regions, when `zs` finds several.
    Scrollers,
    /// The controls of the page's CAPTCHA (`gc`, `<leader>cc`).
    Captcha,
    /// Only the active CAPTCHA challenge's controls (when `s` transitions into a staying jump on a challenge pick).
    Challenge,
}

impl JumpKind {
    /// Whether every target is labeled at once, so keys only pick labels. Otherwise typed characters narrow the
    /// targets to those that contain them before labels appear.
    pub fn labels_at_once(self) -> bool {
        !matches!(self, Self::Controls | Self::Text)
    }
}

/// A motion of visual mode's cursor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisualMotion {
    Left,
    Right,
    Down,
    Up,
    WordForward,
    WordBackward,
    LineStart,
    LineEnd,
    ParagraphForward,
    ParagraphBackward,
    Top,
    Bottom,
}

/// A scroll of the page, of the element the page scrolls in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScrollMotion {
    Down,
    Up,
    Left,
    Right,
    HalfPageDown,
    HalfPageUp,
    PageDown,
    PageUp,
    Top,
    Bottom,
}

/// The controls a CAPTCHA has, pressed by what they do (`<leader>cv`, `<leader>ci`, `<leader>cr`, `<leader>ca`,
/// `<leader>cp`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptchaOp {
    Verify,
    Answer,
    Reload,
    Audio,
    Play,
}

/// A rectangle in the page's viewport, in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewportRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// One thing a jump can go to, named by an id that stays the same while the page keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PageTarget {
    pub id: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// `control`, `field`, `match`, `word` or `paragraph`.
    #[serde(default)]
    pub kind: String,
    /// The characters that follow each match of the typed text, which no label may be.
    #[serde(default)]
    pub nexts: Vec<String>,
    /// How far it is from where the user is looking: the middle of the page, or the visual mode cursor.
    #[serde(default)]
    pub distance: f32,
    #[serde(default)]
    pub href: Option<String>,
    /// Whether this target belongs to a CAPTCHA challenge (so picking it in `s` or `gc` keeps the jump open).
    #[serde(default)]
    pub challenge: bool,
    /// Whether this CAPTCHA control is dragged rather than clicked (slider handle, puzzle piece, press-and-hold).
    #[serde(default)]
    pub drag: bool,
    /// Whether this CAPTCHA control slides horizontally along a track.
    #[serde(default)]
    pub slider: bool,
    /// The track box a slider handle slides along, in viewport CSS pixels.
    #[serde(default)]
    pub track: Option<ViewportRect>,
    /// Whether this target is a CAPTCHA picture or canvas to open the keyboard cursor over.
    #[serde(default)]
    pub picture: bool,
    /// What role this control plays inside a CAPTCHA (`verify`, `answer`, `reload`, `audio`, `visual`, `play`).
    #[serde(default)]
    pub purpose: Option<String>,
    /// Scrollable axes of a `scroller` target (`"y"`, `"x"`, or `"xy"`).
    #[serde(default)]
    pub axis: Option<String>,
    /// Whether this `scroller` target is the currently focused scroll area.
    #[serde(default)]
    pub active: bool,
}

impl PageTarget {
    pub fn rect(&self) -> ViewportRect {
        ViewportRect {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }
}

/// A single CAPTCHA detection signal reported by a frame (`ZendiaCaptchaWatchChild.scanPage`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptchaWatchDetection {
    pub signal: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub challenge: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub detail: Option<String>,
}

/// Live CAPTCHA state reported by a frame (`ZendiaCaptchaWatchChild.captchaState`).
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CaptchaWatchStateReading {
    #[serde(default = "default_state_none")]
    pub state: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub how: Option<String>,
    /// Tells the sound that the challenge can be heard as from any other, where there is one.
    #[serde(default)]
    pub audio: Option<String>,
}

fn default_state_none() -> String {
    "none".to_string()
}

/// A request from the browser core to a page's Automation World.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AutomationRequest {
    /// Installs the Automation World runtime into the document so focus, scroll, and yank listeners are active early.
    Init {
        #[serde(default)]
        watch_mutations: bool,
    },
    /// The modifier key (`ctrl`, `alt`, `shift` or `meta`) that opens a clicked link in Glance, or none while Glance
    /// is off (Zen's `zen.glance.activation-method` and `zen.glance.enabled`).
    GlanceConfig {
        #[serde(default)]
        trigger: Option<String>,
    },
    /// The download capture keys (`alt`, `alt_shift`, `ctrl_alt`, or none): a link clicked with `force` is
    /// downloaded by Zendia's engine, with `skip` by the browser, instead of its usual action.
    DownloadKeysConfig {
        #[serde(default)]
        force: Option<String>,
        #[serde(default)]
        skip: Option<String>,
    },
    /// The targets of a jump; for [`JumpKind::Controls`] and [`JumpKind::Text`], those that match `pattern`.
    JumpScan {
        jump: JumpKind,
        #[serde(default)]
        pattern: String,
        /// Scan only the top document without recursing into child frames (`EXT-01` popup hints).
        #[serde(default)]
        top_only: bool,
        /// Include editable fields alongside other controls in [`JumpKind::Hints`] (`EXT-01` popup hints).
        #[serde(default)]
        include_fields: bool,
        /// Observe DOM mutations in this document and push `page_moved` events (`EXT-01` popup hints).
        #[serde(default)]
        watch_mutations: bool,
    },
    /// Goes to a target of the last scan. `extend` grows the visual selection to a text target.
    JumpPick {
        id: String,
        #[serde(default)]
        new_tab: bool,
        #[serde(default)]
        extend: bool,
    },
    Scroll {
        motion: ScrollMotion,
        #[serde(default = "default_count")]
        count: u32,
    },
    /// `zs`: focus a scrollable area — directly when there is one secondary scroller (or with a count), or by label when several.
    ScrollChoose {
        #[serde(default)]
        count: Option<u32>,
    },
    /// `zl`: focus the last-used scrollable area.
    ScrollLast {
        #[serde(default)]
        count: Option<u32>,
    },
    /// `]z` / `[z`: cycle to the next or previous visible scrollable area.
    ScrollStep {
        delta: i32,
    },
    /// `zz` / `<Esc>`: reset scroll focus back to the main page.
    ScrollReset,
    /// `i`: the one field, the field a count names, or labels on several.
    InputChoose {
        #[serde(default)]
        count: Option<u32>,
    },
    InputFirst {
        #[serde(default)]
        count: Option<u32>,
    },
    InputLast {
        #[serde(default)]
        count: Option<u32>,
    },
    InputStep {
        delta: i32,
    },
    /// The focused field gives up the focus.
    BlurField,
    /// `<C-u>`: deletes backward to the start of the current line without deleting a preceding line break.
    EditDeleteToLineStart,
    /// Deletes forward to the end of the current line without deleting a trailing line break.
    EditDeleteToLineEnd,
    /// Deletes one character forward in the focused field.
    EditDeleteCharForward,
    VisualEnter,
    VisualExit,
    VisualYank,
    /// Copies the active selection with full HTML and plain-text representations (`Ctrl+C`, `VIS-02`).
    CopySelection,
    /// Cuts the active editable selection via the page's clipboard handler (`Ctrl+X`, `YNK-02`).
    CutSelection,
    VisualSwapEnds,
    VisualMove {
        motion: VisualMotion,
        #[serde(default = "default_count")]
        count: u32,
    },
    /// A text object, named by the keys that ran it (`aw`, `i{`, `a<lt>`).
    VisualTextObject {
        keys: String,
        #[serde(default = "default_count")]
        count: u32,
    },
    /// Where the visual mode cursor is now.
    Caret,
    /// Puts a yank in the focused field; `replace` puts it over the put the caret sits after.
    YankPut {
        text: String,
        index: usize,
        #[serde(default)]
        replace: bool,
    },
    /// Which yank `<A-p>` (`step` 1) or `<A-n>` (`step` -1) puts next.
    YankCycle {
        step: i32,
    },
    CaptchaAction {
        action: CaptchaOp,
    },
    /// Queries the bounding areas of recognised CAPTCHAs on screen (`captchaAreas`) and solved token count.
    CaptchaAreas,
    /// Forces a fresh `ZendiaCaptchaWatchChild` scan across the top document and all child frames.
    CaptchaWatchScan,
    /// Reads the live merged CAPTCHA state (`captchaState`) and read-only checkbox peek across all frames of a tab.
    CaptchaLiveState,
    /// Clicks the checkbox that opens the challenge ("I'm not a robot"), in the page and in each of its frames, once in
    /// each for the same `round`. Answers `here`, whether that was in the page itself, and the names of all it `opened`.
    CaptchaOpen {
        round: u64,
        /// Leaves the page itself alone, and looks in its frames only.
        #[serde(default)]
        skip: bool,
    },
    /// Reads the sound that the challenge can be heard as, in whichever frame plays it: `mime`, base64 `data`, and the `key`
    /// that [`CaptchaWatchStateReading::audio`] tells it by. Answers null without one.
    CaptchaSound,
    /// Inspects the active CAPTCHA challenge bounding box, draw readiness, and optional `challengeParts` (`area` +
    /// `instruction`) across all frames of a tab, projected into top-document viewport CSS coordinates.
    CaptchaInspect {
        #[serde(default)]
        stay: bool,
        #[serde(default)]
        want_parts: bool,
    },
    /// Fills a local CAPTCHA answer field with `text` as user input (`captcha.fill`).
    CaptchaFill {
        text: String,
    },
    /// Dispatches a synthetic touch gesture stage (`start`, `move`, `end`) alongside mouse drag events (`CAP-05`, `CAP-06`).
    DispatchTouch {
        stage: String,
        x: f32,
        y: f32,
        #[serde(default)]
        reset_chain: bool,
    },
    /// Blurs any focused `iframe` in the top document and focuses the top window so keys stay on the page (`CAP-07`).
    RefocusTop,
    /// Toggles clean reader view on the current document (`<leader>uz`).
    ToggleReaderMode,
    /// Asks whether the page can be shown in reader view (address bar + site panel reader button), using Readability's
    /// `isProbablyReaderable`.
    ReaderableCheck,
    /// Runs Mozilla Readability on a clone of the document and returns structured blocks, sanitized HTML, inlined
    /// images, metadata, and the original page scroll offset.
    ExtractReaderArticle {
        #[serde(default)]
        for_simplify: bool,
    },
    /// Restores the original page scroll offset when closing reader view.
    ReaderRestoreScroll {
        x: f64,
        y: f64,
    },
    /// What Page Info shows about the document; answered as `AgentResult` with the facts as JSON.
    PageInfo,
    /// The box of the element under `(x, y)` (viewport CSS pixels) that the screenshot tool highlights on hover.
    ElementBoxAt {
        x: f32,
        y: f32,
    },
    /// The box of the element that DevTools has selected, in device pixels of the whole document. `path` leads to it
    /// from the document: the index of an element among its siblings, or [`INTO_FRAME`] or [`INTO_SHADOW_ROOT`].
    ElementBoxOf {
        path: Vec<i32>,
        /// Its tag name, so that the box of another element is not taken where the page has changed since.
        tag: String,
    },
    /// The box of the focused field (the one a colour or date picker belongs to), in viewport CSS pixels, frames
    /// included; answered as `ElementBox`, `width` 0 for none.
    FocusedBox,
    /// Fills several fields at once (an address or a card); `select` fields take the option whose value or text
    /// matches.
    FieldsFill {
        values: Vec<FieldValue>,
    },
    /// Starts watching the page's login forms for the password manager (focus, sending, late forms) and answers with
    /// them (`LoginForms`).
    LoginWatch,
    /// Fills a login form's fields, named by the refs `LoginForms` and `LoginFieldFocus` gave. The username is left
    /// alone when the field has text, unless `overwrite`; `confirm` puts the password in an empty confirmation field
    /// too (a generated password).
    LoginFill {
        #[serde(default)]
        username_ref: u64,
        #[serde(default)]
        password_ref: u64,
        #[serde(default)]
        confirm_ref: u64,
        #[serde(default)]
        username: Option<String>,
        #[serde(default)]
        password: Option<String>,
        #[serde(default)]
        overwrite: bool,
        #[serde(default)]
        confirm: bool,
    },
    /// Reads the page's visible controls, text, outline, pagers, data regions, and visible frames for an AI agent.
    AgentObserve {
        #[serde(default)]
        scope: Option<String>,
        #[serde(default)]
        outline: bool,
    },
    /// Performs one agent action (`click`, `double_click`, `right_click`, `hover`, `fill`, `clear`, `type`, `select`, `press`, `scroll`) on the page or a child frame.
    AgentAct {
        action: String,
        #[serde(default)]
        element: Option<String>,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        x: Option<f64>,
        #[serde(default)]
        y: Option<f64>,
        #[serde(default)]
        agent_color: Option<String>,
        #[serde(default)]
        quiet: bool,
    },
    /// Extracts rows of a table or list region as tab-separated lines for an AI agent.
    AgentExtract {
        id: String,
        #[serde(default)]
        offset: Option<u32>,
        #[serde(default)]
        limit: Option<u32>,
    },
    /// Runs `window.fetch` in the page's origin/cookie context for `network_fetch`.
    AgentFetch {
        url: String,
        #[serde(default = "default_get")]
        method: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        #[serde(default)]
        body: Option<String>,
    },
    /// Queries the page's DOM mutation version counter, child-frame versions, and last user input age.
    /// Optionally refreshes element guards after a trusted click/key via `regard_element`.
    AgentVersion {
        #[serde(default)]
        regard_element: Option<String>,
    },
    /// Enables page-side fetch/XHR/resource recording for `network_list` / `network_read`.
    AgentNetworkStart,
    /// Drains newly recorded page-side network entries since the last drain.
    AgentNetworkDrain,
    /// Samples `<video>`/`<audio>` playback over `sample_ms` milliseconds to verify real, advancing, non-ad playback.
    AgentMediaCheck {
        #[serde(default = "default_media_sample_ms")]
        sample_ms: u32,
    },
    /// Installs the `window.zendia` bridge inside an agent `ui_show` auxiliary view.
    InstallAgentUiBridge {
        conversation_id: u64,
        #[serde(default)]
        page_id: String,
    },
    /// Probes a hidden chat site (`gemini` or `chatgpt`) to see whether its dictation mic button is ready or sign-in is required.
    DictationProbe {
        site: String,
    },
    /// Clears the site's composer, begins watching for dictated text, and locates the site's dictation mic button to press.
    DictationStart {
        site: String,
        /// Presses the button from the page itself, where a click from outside did nothing.
        #[serde(default)]
        by_script: bool,
    },
    /// Checks after pressing the dictation button whether the press reached it, whether the site wants an account, and
    /// how its microphone does.
    DictationCheckLogin {
        site: String,
    },
    /// Locates and presses the site's dictation submit/stop button so it writes down what it heard.
    DictationStop {
        site: String,
    },
    /// Cancels an active or connecting dictation on the site without keeping what was said.
    DictationCancel {
        site: String,
        #[serde(default)]
        live: bool,
    },
    /// Flushes any final dictated text, stops DOM watching, and clears the site's composer box.
    DictationFinish {
        site: String,
    },
    /// Opens, closes or asks about the microphone that the browser keeps for the page from the moment the user begins to
    /// speak (the engine's `run_kept_microphone_command` has the commands).
    DictationMicrophone {
        command: String,
        #[serde(default)]
        value: String,
    },
    /// Stops all live MediaCapture microphone tracks on the page (exact equivalent of `webrtc:StopSharing`).
    DictationRevoke,
    /// Reads the current selection and surrounding paragraph/field context on a tab (remembering editable targets for put-back).
    WebChatSelection {
        #[serde(default)]
        remember: bool,
    },
    /// Extracts readable article text (or YouTube description/transcript) from the current tab.
    WebChatPage,
    /// Resolves and optionally draws an `<img>`, `<video>`, `<canvas>`, or `<svg>` to base64 image data.
    WebChatImage {
        #[serde(default)]
        click_x: Option<f32>,
        #[serde(default)]
        click_y: Option<f32>,
        #[serde(default)]
        mark: Option<String>,
        #[serde(default)]
        src: Option<String>,
    },
    /// Labels visible on-screen images/videos/canvases with keyboard shortcut badges for Web Chat image picking.
    WebChatMarkImages,
    /// Removes Web Chat image-picker badges from the page.
    WebChatUnmarkImages,
    /// Replaces the remembered editable selection on the tab with the chat site's reply.
    WebChatReplace {
        text: String,
    },
    /// Checks whether the remembered editable put-back target is still connected on the tab.
    WebChatHasTarget,
    /// Probes a chat site view for composer readiness, current draft, attachments, streaming state, and latest reply.
    WebChatProbe {
        site: String,
    },
    /// Clears the chat site's composer box cleanly.
    WebChatClear {
        site: String,
    },
    /// Attaches one or more files to a chat site via `paste`, `input`, or `drop`.
    WebChatAttach {
        site: String,
        way: String,
        files: Vec<WebChatFilePayload>,
    },
    /// Hands files dropped on a tab to the page's upload area: dropped where the page takes drops (its drop zone or
    /// document), else set on its file input. Answered with a [`AutomationResponse::WebChatResult`] whose `data.how`
    /// is `drop`, `input`, or absent when the page has nowhere to upload.
    PageUploadFiles {
        files: Vec<WebChatFilePayload>,
    },
    /// Counts visible attachment previews/chips and whether an upload is still in flight on a chat site.
    WebChatAttachmentsCount {
        site: String,
        #[serde(default)]
        names: Vec<String>,
    },
    /// Inserts or pastes prompt text into a chat site's composer box.
    WebChatInsertText {
        site: String,
        text: String,
    },
    /// Finds a chat site's send button (coordinates and enabled state) and composer center for trusted clicking / Enter.
    WebChatSendButton {
        site: String,
    },
    /// Focuses a chat site's composer box and returns its viewport center coordinates.
    WebChatFocusComposer {
        site: String,
    },
    /// Delivers dropped plain text or link(s) to a chat site's page (falling through to the page / editable box).
    WebChatDropData {
        site: String,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        urls: Vec<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        x: Option<f64>,
        #[serde(default)]
        y: Option<f64>,
    },
    /// The words of the page's link to `url`, for the link's context menu. Answered with
    /// [`AutomationResponse::LinkText`].
    LinkText {
        url: String,
    },
    /// The page's links for the link grabber: `page` (every link), `selection` (links in the selected text),
    /// `images` or `media` (their sources and links to such files). Answered with [`AutomationResponse::Links`].
    CollectLinks {
        scope: String,
    },
    /// Reads `<video>`/`<audio>` playback state, `navigator.mediaSession` metadata, PiP eligibility and captions.
    MediaSnapshot,
    /// Controls a `<video>`/`<audio>` element (or triggers PiP) in the page's Automation World.
    MediaElementControl {
        action: String,
        #[serde(default)]
        value: Option<f64>,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        video_ref: Option<u64>,
    },
    /// Configures the Picture-in-Picture hover toggle rules in the Automation World.
    PipConfig {
        video_toggle_enabled: bool,
        respect_disable_pip: bool,
        #[serde(default = "default_pip_min_secs")]
        min_video_secs: f64,
    },
    /// Probes whether the element chain at `(x, y)` CSS pixels (or zoomed visual viewport) can scroll horizontally
    /// in the swipe direction (`delta_x > 0` = Back / scroll left toward 0; `delta_x < 0` = Forward / scroll right).
    CanHorizontalScroll {
        probe_id: u64,
        x: f64,
        y: f64,
        delta_x: f64,
    },
    /// "Save Page As…": the document serialized with its images, stylesheets, scripts and icons pointing into
    /// `files_dir` (a folder name next to the saved file, `Page_files`), plus the page's text.
    SerializePage {
        files_dir: String,
    },
    /// Printing: the document as a static copy to print (no scripts, the current form values, canvases as pictures,
    /// readable stylesheets inlined with their addresses made absolute), loaded into a hidden print view.
    SerializeForPrint {
        /// Only what is selected ("Print selection only").
        #[serde(default)]
        selection_only: bool,
    },
    /// Printing a PDF tab: has the PDF viewer (pdf.js) draw each page as it prints, as large as fits `width` by
    /// `height` pixels, and keeps the pictures; with `wants_document`, it keeps the document as well. The user's view
    /// does not move.
    PdfPrintCapture {
        width: u32,
        height: u32,
        wants_document: bool,
    },
    /// Printing a PDF tab: the pages of the last capture from `first` (0-based) on, as PNG data URLs: as many as
    /// [`PDF_PRINT_BATCH`] characters hold, and one at least.
    PdfPrintPages {
        first: u32,
        most_characters: u32,
    },
    /// Printing a PDF tab: the document of the last capture from character `first` on, in Base64: as much as
    /// `most_characters`.
    PdfPrintDocument {
        first: u32,
        most_characters: u32,
    },
    /// Printing, in the print view: waits for its images and fonts, drops backgrounds unless `backgrounds` (as
    /// paper does, but for `print-color-adjust: exact`), and measures the document and its forced page breaks.
    PrintLayout {
        backgrounds: bool,
    },
    /// Installs the Firefox Accounts WebChannel bridge (`WebChannelMessageToChrome`) strictly on `allowed_origin`.
    InstallWebChannel {
        allowed_origin: String,
        channel_id: String,
    },
    /// Delivers a WebChannel reply (`WebChannelMessageToContent`) strictly when `window.location.origin == allowed_origin`.
    WebChannelToContent {
        allowed_origin: String,
        channel_id: String,
        message_json: String,
    },
}

impl AutomationRequest {
    /// Whether this request is a user-initiated action that requires transient user activation in the page and UI
    /// process (such as copying or cutting the selection via [`AUTOMATION_ACTIVATION_WORLD_NAME`]).
    pub fn needs_user_activation(&self) -> bool {
        matches!(self, Self::VisualYank | Self::CopySelection | Self::CutSelection)
    }

    /// The isolated world name to evaluate this request in.
    pub fn world_name(&self) -> &'static str {
        if self.needs_user_activation() {
            AUTOMATION_ACTIVATION_WORLD_NAME
        } else {
            AUTOMATION_WORLD_NAME
        }
    }
}

fn default_pip_min_secs() -> f64 {
    45.0
}

fn default_media_sample_ms() -> u32 {
    1000
}

fn default_get() -> String {
    "GET".to_string()
}

fn default_count() -> u32 {
    1
}

fn default_true() -> bool {
    true
}

fn default_volume_one() -> f32 {
    1.0
}

/// One subresource of a page saved with [`AutomationRequest::SerializePage`]: fetch `url` into `path` (relative to
/// the saved file's folder), or write `content` there instead when the page gave it (a stylesheet whose `url()`s now
/// point at the saved files).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SavedResource {
    pub url: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

/// An answer from the Automation World.

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AutomationResponse {
    Targets {
        jump: JumpKind,
        #[serde(default)]
        pattern: String,
        targets: Vec<PageTarget>,
        /// Count of solved CAPTCHA token fields and visible solved widget marks on the page (`CAP-02`, `CAP-03`).
        #[serde(default)]
        captcha_tokens: u32,
        /// Recognised CAPTCHA bounding boxes on screen when scanning a CAPTCHA jump (`CAP-05`).
        #[serde(default)]
        captcha_areas: Vec<ViewportRect>,
        /// Top viewport `(innerWidth, innerHeight)` in CSS pixels.
        #[serde(default)]
        viewport: Option<(f32, f32)>,
    },
    /// Answer to [`AutomationRequest::CaptchaAreas`].
    CaptchaAreas {
        areas: Vec<ViewportRect>,
        #[serde(default)]
        captcha_tokens: u32,
        #[serde(default)]
        viewport: Option<(f32, f32)>,
    },
    /// A field took the focus (`mode` `i`), or a link is to open in a new tab (`url`).
    Activated {
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        message: Option<String>,
    },
    /// A control to press where it is on top, at a point of the viewport in CSS pixels (`ctrl` holds Ctrl for capital hints, `JMP-03`).
    Press {
        x: f32,
        y: f32,
        #[serde(default)]
        ctrl: bool,
    },
    VisualState {
        active: bool,
        #[serde(default)]
        yanked: Option<String>,
        #[serde(default)]
        copied_by_page: bool,
        #[serde(default)]
        caret: Option<ViewportRect>,
        /// `v` left the cursor collapsed: labels say where it lands.
        #[serde(default)]
        land: bool,
        /// What a yank took, to flash.
        #[serde(default)]
        flash: Vec<ViewportRect>,
    },
    /// No field to type in: insert mode until `<Esc>`, as with `I`.
    ExplicitInsert,
    Put {
        ok: bool,
        text: String,
        #[serde(default)]
        flash: Vec<ViewportRect>,
    },
    Cycle {
        index: usize,
    },
    /// Unsolicited or queried report of whether an editable element currently holds focus in the page.
    EditableFocus {
        editing: bool,
    },
    /// Unsolicited report of whether an interactive focusable `<canvas>` (e.g. a WebGL/3D game canvas) holds focus.
    CanvasFocus {
        focused: bool,
    },
    /// Unsolicited report that the page or one of its scrollers scrolled or resized.
    PageMoved {
        #[serde(default)]
        scrolled: bool,
    },
    /// Active scroll-focus region update (`zs`, `zz`, `zl`, `[z`, `]z`, vim scrolling while focused, or layout sync).
    ScrollFocus {
        active: bool,
        #[serde(default)]
        rect: Option<ViewportRect>,
        #[serde(default)]
        axis: Option<String>,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        reason: Option<String>,
    },
    /// Unsolicited: the pointer is over a video or a sound player (in the top page), as fractions of the viewport;
    /// the browser draws its download button there. `src` is the file it plays, when it plays one (not a stream).
    MediaHover {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        #[serde(default)]
        src: String,
        /// The enclosing post or card permalink on feed pages (empty on standalone watch pages).
        #[serde(default)]
        item_url: String,
        /// HLS/DASH playlist URLs the page fetched, ordered by likelihood for this player.
        #[serde(default)]
        stream_urls: Vec<String>,
        #[serde(default)]
        is_video: bool,
        #[serde(default)]
        video_height: Option<u32>,
        /// Played with Encrypted Media Extensions (DRM): it cannot be saved.
        #[serde(default)]
        protected: bool,
        /// The page looks dark (its declared colour scheme, else its background); the button matches it.
        #[serde(default)]
        page_dark: Option<bool>,
        /// The corner free of the page's own buttons: `top-right` (usual), `top-left`, `bottom-right`, `bottom-left`.
        #[serde(default)]
        corner: Option<String>,
    },
    /// Unsolicited: the pointer left the video (after a moment's grace).
    MediaHoverEnd,
    /// Unsolicited report of the element a mouse button went down on (the link, or the element itself when larger),
    /// as fractions of the viewport: a Glance opened from this page grows out of it (`ZenGlance:RecordLinkClickData`).
    GlanceLinkBox {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    },
    /// Unsolicited: a link was clicked with the Glance key, and its default action prevented
    /// (`ZenGlance:OpenGlance`).
    GlanceOpen {
        url: String,
    },
    /// Unsolicited: a link was clicked with a download capture key and its default action prevented; `force` asks
    /// for Zendia's engine, otherwise the browser downloads it.
    DownloadLinkClick {
        url: String,
        #[serde(default)]
        force: bool,
    },
    /// Unsolicited: an `<Esc>` nothing before had prevented; `has_focused` when an element other than the body had
    /// the focus (`ZenGlance:CloseGlance`).
    GlanceEscape {
        #[serde(default)]
        has_focused: bool,
    },
    /// Unsolicited report of text copied or cut from a non-password context in the page.
    PageYank {
        text: String,
        #[serde(default)]
        host: String,
    },
    /// Unsolicited CAPTCHA watch report from one frame of a tab (`ZendiaCaptchaWatchChild`).
    CaptchaWatchReport {
        #[serde(default)]
        frame_id: u64,
        #[serde(default = "default_true")]
        top: bool,
        #[serde(default)]
        url: String,
        #[serde(default)]
        detections: Vec<CaptchaWatchDetection>,
        #[serde(default)]
        state: CaptchaWatchStateReading,
    },
    /// Unsolicited notice that a frame left or unloaded (`Zendia:CaptchaWatch:Gone`).
    CaptchaWatchGone {
        #[serde(default)]
        frame_id: u64,
    },
    /// Result of toggling reader view (`<leader>uz`).
    ReaderMode {
        active: bool,
        #[serde(default)]
        message: Option<String>,
    },
    /// The box the screenshot tool highlights, in viewport CSS pixels (`ElementBoxAt`); `width` 0 for none.
    ElementBox {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    },
    /// Whether the page can be shown in reader view, and whether it is (`ReaderableCheck`).
    Readerable {
        readerable: bool,
        #[serde(default)]
        active: bool,
    },
    /// Extracted article payload produced by Mozilla Readability (`ExtractReaderArticle`).
    ReaderArticleExtracted {
        ok: bool,
        #[serde(default)]
        for_simplify: bool,
        #[serde(default)]
        error: Option<String>,
        #[serde(default)]
        url: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        byline: Option<String>,
        #[serde(default)]
        site_name: Option<String>,
        #[serde(default)]
        excerpt: Option<String>,
        #[serde(default)]
        dir: Option<String>,
        #[serde(default)]
        lang: Option<String>,
        #[serde(default)]
        length: usize,
        #[serde(default)]
        content_html: String,
        #[serde(default)]
        blocks: Vec<ReaderExtractedBlock>,
        #[serde(default)]
        scroll_x: f64,
        #[serde(default)]
        scroll_y: f64,
        #[serde(default)]
        text_plain_doc: bool,
    },
    /// Arbitrary structured JSON payload returned by an `Agent*` automation request.
    AgentResult {
        data: serde_json::Value,
    },
    /// Unsolicited bridge action or dynamic height measurement from an agent `ui_show` HTML page.
    AgentUiBridge {
        conversation_id: u64,
        #[serde(default)]
        page_id: Option<String>,
        action: String,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        url: Option<String>,
        #[serde(default)]
        tab: Option<String>,
        #[serde(default)]
        height: Option<u32>,
    },
    /// Unsolicited timestamp report when the user performs real input on a page.
    UserInput,
    /// Structured JSON payload returned by a `Dictation*` automation request.
    DictationResult {
        data: serde_json::Value,
    },
    /// Structured JSON payload returned by a `WebChat*` automation request.
    WebChatResult {
        data: serde_json::Value,
    },
    /// The words of a link ([`AutomationRequest::LinkText`]); empty when it has none or is in another site's frame.
    LinkText {
        text: String,
    },
    /// The links [`AutomationRequest::CollectLinks`] found.
    Links {
        title: String,
        url: String,
        links: Vec<CollectedLink>,
    },
    /// Unsolicited incremental transcription pushed from a hidden dictation page (`ZendiaDictation:Text`).
    DictationText {
        text: String,
    },
    /// The page's login forms (`LoginWatch`, and unsolicited when forms appear later).
    LoginForms {
        origin: String,
        forms: Vec<LoginFormInfo>,
    },
    /// Unsolicited: a login form was sent, or the page was left with a password typed in one.
    LoginSubmitted {
        origin: String,
        #[serde(default)]
        action_origin: Option<String>,
        username: String,
        password: String,
        /// The password given to change it, in a change-password form.
        #[serde(default)]
        old_password: Option<String>,
        #[serde(default)]
        username_field: String,
        #[serde(default)]
        password_field: String,
    },
    /// Unsolicited: the first step of a login sent only a username.
    LoginUsernameSubmitted {
        origin: String,
        username: String,
    },
    /// Unsolicited: a login form's field took focus. `role` is `username`, `password` or `new_password`.
    LoginFieldFocus {
        origin: String,
        role: String,
        field_ref: u64,
        #[serde(default)]
        username_ref: u64,
        #[serde(default)]
        password_ref: u64,
        #[serde(default)]
        confirm_ref: u64,
        #[serde(rename = "box")]
        field_box: ViewportRect,
        #[serde(default)]
        value: String,
        #[serde(default)]
        password_rules: String,
        #[serde(default)]
        max_length: u32,
        #[serde(default)]
        context_menu: bool,
    },
    /// Unsolicited: the login field lost focus.
    LoginFieldBlur,
    /// Unsolicited: a non-login element received a context menu request.
    LoginContextClear,
    /// Unsolicited: a form field other than a login's took focus, with the other fields of its form.
    FieldFocus {
        origin: String,
        #[serde(rename = "box")]
        field_box: ViewportRect,
        #[serde(default)]
        siblings: Vec<PageField>,
        #[serde(default)]
        suppress_dropdown: bool,
        #[serde(flatten)]
        field: PageField,
    },
    /// Unsolicited: what is typed in the focused field changed.
    FieldInput {
        field_ref: u64,
        value: String,
    },
    /// Unsolicited: the focused login or autofill field moved or resized (e.g. scroll, window resize, CSS transition).
    FieldAnchorChanged {
        field_ref: u64,
        #[serde(rename = "box")]
        field_box: ViewportRect,
    },
    /// Unsolicited: an external overlay (e.g. a password manager extension's inline dropdown) covered or uncovered
    /// the focused field's dropdown area.
    FieldOverlayChanged {
        field_ref: u64,
        obscured: bool,
    },
    /// Unsolicited: the form field lost focus.
    FieldBlur,
    /// Unsolicited: a form was sent; its filled fields.
    FormSubmitted {
        origin: String,
        fields: Vec<PageField>,
    },
    /// Snapshot of `<video>`/`<audio>` elements and `navigator.mediaSession` in a tab.
    MediaSnapshot {
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        artist: Option<String>,
        #[serde(default)]
        album: Option<String>,
        #[serde(default)]
        artwork_src: Option<String>,
        #[serde(default)]
        playback_state: String,
        #[serde(default)]
        has_media: bool,
        #[serde(default)]
        is_playing: bool,
        #[serde(default)]
        is_muted: bool,
        #[serde(default = "default_true")]
        has_audio: bool,
        #[serde(default)]
        is_background: bool,
        #[serde(default = "default_volume_one")]
        volume: f32,
        #[serde(default)]
        position_secs: f64,
        #[serde(default)]
        duration_secs: Option<f64>,
        #[serde(default)]
        is_live: bool,
        #[serde(default = "default_volume_one")]
        playback_rate: f32,
        #[serde(default)]
        eligible_pip_count: u32,
        #[serde(default)]
        disabled_pip_count: u32,
        #[serde(default)]
        has_playing_video: bool,
        #[serde(default)]
        has_unmuted_playing_video: bool,
        #[serde(default)]
        has_visible_playing_video: bool,
        #[serde(default)]
        is_in_pip: bool,
        #[serde(default)]
        in_fullscreen: bool,
        #[serde(default)]
        video_width: u32,
        #[serde(default)]
        video_height: u32,
        #[serde(default)]
        has_subtitles: bool,
        #[serde(default)]
        subtitles_enabled: bool,
        /// The cues showing now on the Picture-in-Picture video, one per line; empty outside PiP.
        #[serde(default)]
        subtitle_text: String,
        #[serde(default)]
        pip_video_present: bool,
    },
    /// Unsolicited: pointer hovers an eligible `<video>` (`>= 45 s`, fully visible, respecting `disablePictureInPicture`).
    PipHover {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        #[serde(default)]
        duration_secs: f64,
        #[serde(default)]
        video_ref: u64,
        #[serde(default)]
        page_dark: Option<bool>,
    },
    /// Unsolicited: pointer left the hovered PiP-eligible video.
    PipHoverEnd,
    /// Unsolicited: the page called `window.print()` (its `beforeprint` fired).
    PrintRequested,
    /// Unsolicited: the video currently in Picture-in-Picture was emptied or removed from the DOM.
    PipVideoGone,
    /// Answer to [`AutomationRequest::CanHorizontalScroll`].
    HorizontalScrollability {
        probe_id: u64,
        can_scroll: bool,
    },
    /// Answer to [`AutomationRequest::SerializePage`].
    PageSerialized {
        html: String,
        title: String,
        url: String,
        text: String,
        resources: Vec<SavedResource>,
    },
    /// Answer to [`AutomationRequest::SerializeForPrint`]. Each `<style data-zendia-print-sheet="N"></style>` in
    /// `html` stands for `sheets[N]`, and each `data-zendia-print-media` attribute for a `media` attribute, so that
    /// their media queries can be read as on paper before the copy loads.
    PrintSnapshot {
        html: String,
        title: String,
        url: String,
        sheets: Vec<String>,
        /// Text is selected on the page.
        #[serde(default)]
        has_selection: bool,
        /// How far down the page the user was reading, 0 to 1 ("Current page").
        #[serde(default)]
        scroll_fraction: f64,
    },
    /// Answer to [`AutomationRequest::PdfPrintCapture`].
    PdfPrintCapture {
        /// 0 when the tab is not the PDF viewer.
        pages: u32,
        /// How long the document is in Base64; 0 when only the pictures say what the pages look like.
        #[serde(default)]
        document_characters: u32,
        /// How far the user has turned the pages, clockwise in degrees.
        #[serde(default)]
        rotation: u32,
        #[serde(default)]
        layers: Vec<PdfLayer>,
    },
    /// Answer to [`AutomationRequest::PdfPrintPages`].
    PdfPrintPages {
        pngs: Vec<String>,
    },
    /// Answer to [`AutomationRequest::PdfPrintDocument`].
    PdfPrintDocument {
        base64: String,
    },
    /// Answer to [`AutomationRequest::PrintLayout`], in CSS pixels.
    PrintLayout {
        width: f64,
        height: f64,
        /// Where a page must break (`break-before: page` and the like), from the top.
        breaks: Vec<f64>,
        /// The print copy's `<meta name="zendia-print">`, so a blank document that has not loaded it yet is told apart.
        #[serde(default)]
        marker: String,
        /// Visible text runs measured in CSS pixels on the print copy for embedding a searchable PDF text layer.
        #[serde(default)]
        text_runs: Vec<PrintTextRun>,
        /// The boxes of the links on the print copy, which the PDF links too.
        #[serde(default)]
        links: Vec<PrintLink>,
    },
    /// Unsolicited Content -> Chrome WebChannel message (`WebChannelMessageToChrome`) from a verified FxA origin.
    WebChannelToChrome {
        origin: String,
        channel_id: String,
        command: String,
        #[serde(default)]
        message_id: Option<String>,
        #[serde(default)]
        data_json: String,
    },
    /// The runtime is not in this document yet: the request goes again with it.
    NeedRuntime,
    Message {
        text: String,
    },
    Ok,
}

/// One visible text run measured in CSS pixels on the print copy, used to embed a searchable PDF text layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrintTextRun {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub font_size: f64,
    pub text: String,
}

/// A layer of a PDF, and whether it shows on paper.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PdfLayer {
    pub name: String,
    pub visible: bool,
}

/// How much of a PDF's pages one answer to [`AutomationRequest::PdfPrintPages`] holds. Each answer waits its turn
/// between the frames of the window, so many small ones take long.
pub const PDF_PRINT_BATCH: u32 = 8 * 1024 * 1024;

/// The steps of [`AutomationRequest::ElementBoxOf`] that go from an element to the document in it, or to its shadow
/// root.
pub const INTO_FRAME: i32 = -1;
pub const INTO_SHADOW_ROOT: i32 = -2;

/// One box of a link on the print copy, in CSS pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrintLink {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub url: String,
}

/// A form field as the page describes it, for autofill and form history.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageField {
    pub field_ref: u64,
    /// `name`, or `id` when it has none.
    #[serde(default)]
    pub field_name: String,
    #[serde(default)]
    pub autocomplete: String,
    /// Its id, name and placeholder, for guessing its kind.
    #[serde(default)]
    pub names: Vec<String>,
    /// The texts of its labels and its aria-label, or the text before it when it has no label.
    #[serde(default)]
    pub labels: Vec<String>,
    /// The `autocomplete` name a list's options speak for (`cc-exp-month` for the numbers 1 to 12), if any.
    #[serde(default)]
    pub select_kind: String,
    /// Its `maxlength`, if set.
    #[serde(default)]
    pub max_length: Option<u32>,
    #[serde(default)]
    pub visible: bool,
    #[serde(default)]
    pub input_type: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub autocomplete_off: bool,
}

/// A value for one field of `FieldsFill`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldValue {
    pub field_ref: u64,
    pub value: String,
}

/// A login form of the page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginFormInfo {
    /// The fields, named for `LoginFill`; 0 for none.
    #[serde(default)]
    pub username_ref: u64,
    #[serde(default)]
    pub password_ref: u64,
    /// A field for a new password (sign-up, change password).
    #[serde(default)]
    pub new_password_ref: u64,
    #[serde(default)]
    pub username_field: String,
    #[serde(default)]
    pub password_field: String,
    /// What the fields hold already.
    #[serde(default)]
    pub username_value: String,
    #[serde(default)]
    pub password_value: String,
    #[serde(default)]
    pub action_origin: Option<String>,
    /// The new-password field's `passwordrules`.
    #[serde(default)]
    pub password_rules: String,
    #[serde(default)]
    pub max_length: u32,
}

/// One file attachment sent into a Web Chat site via [`AutomationRequest::WebChatAttach`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebChatFilePayload {
    pub name: String,
    pub mime: String,
    pub data_base64: String,
}

/// A link the page holds, for the link grabber.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectedLink {
    pub href: String,
    #[serde(default)]
    pub text: String,
    /// `link`, `image` or `media`.
    #[serde(default)]
    pub kind: String,
}

/// One inline styled text run inside an extracted Reader View block.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReaderExtractedRun {
    pub text: String,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub code: bool,
    #[serde(default)]
    pub strike: bool,
    #[serde(default)]
    pub link: Option<String>,
}

/// One structural content block extracted from a Readability article.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReaderExtractedBlock {
    Heading {
        level: u8,
        runs: Vec<ReaderExtractedRun>,
    },
    Paragraph {
        runs: Vec<ReaderExtractedRun>,
    },
    Blockquote {
        paragraphs: Vec<Vec<ReaderExtractedRun>>,
    },
    List {
        ordered: bool,
        #[serde(default = "default_list_start")]
        start: u32,
        items: Vec<Vec<ReaderExtractedRun>>,
    },
    CodeBlock {
        code: String,
        #[serde(default)]
        language: Option<String>,
    },
    Image {
        src: String,
        #[serde(default)]
        alt: String,
        #[serde(default)]
        caption: Option<String>,
        #[serde(default)]
        width: u32,
        #[serde(default)]
        height: u32,
        #[serde(default)]
        data_base64: Option<String>,
        #[serde(default)]
        mime: Option<String>,
    },
    Table {
        #[serde(default)]
        headers: Vec<String>,
        #[serde(default)]
        rows: Vec<Vec<String>>,
    },
    HorizontalRule,
}

fn default_list_start() -> u32 {
    1
}

/// The script that runs `request` in the Automation World, installing the runtime first when `with_runtime` is
/// set. Without it, a document that has no runtime yet answers [`AutomationResponse::NeedRuntime`], so the runtime
/// goes over the channel once per document instead of with every key.
pub fn build_eval_script(request: &AutomationRequest, with_runtime: bool) -> Result<String, serde_json::Error> {
    let request_json = serde_json::to_string(request)?;
    let escaped_request = serde_json::to_string(&request_json)?;
    let runtime = if with_runtime { AUTOMATION_WORLD_JS } else { "" };
    let readability_prelude = match request {
        AutomationRequest::ReaderableCheck => format!(
            "if(typeof globalThis.__zendiaIsProbablyReaderable!=='function'){{(function(){{var module={{exports:{{}}}};\n{READABILITY_READERABLE_JS}\nglobalThis.__zendiaIsProbablyReaderable=module.exports;}})();}}\n"
        ),
        AutomationRequest::ExtractReaderArticle { .. } | AutomationRequest::ToggleReaderMode => format!(
            "if(typeof globalThis.__zendiaReadability!=='function'){{(function(){{var module={{exports:{{}}}};\n{READABILITY_JS}\nglobalThis.__zendiaReadability=module.exports;}})();}}\n"
        ),
        _ => String::new(),
    };
    Ok(format!(
        "(function(){{{runtime}\n{readability_prelude}if(typeof globalThis.__zendiaAutomation!=='function'){{return '{{\"kind\":\"need_runtime\"}}';}}return globalThis.__zendiaAutomation({escaped_request});}})()"
    ))
}

/// Parses a JSON string returned by the Automation World.
pub fn parse_response(json: &str) -> Result<AutomationResponse, serde_json::Error> {
    serde_json::from_str(json)
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_media_action_is_known_to_the_page() {
        for action in super::media_action::ALL {
            let case = format!("case \"{action}\":");
            let check = format!("action === \"{action}\"");
            assert!(
                super::AUTOMATION_WORLD_JS.contains(&case) || super::AUTOMATION_WORLD_JS.contains(&check),
                "runMediaElementControl does not handle {action:?}"
            );
        }
    }

    use super::*;

    #[test]
    fn request_and_response_round_trip_json() {
        let req = AutomationRequest::VisualTextObject {
            keys: "i{".to_string(),
            count: 2,
        };
        let script = build_eval_script(&req, true).unwrap();
        assert!(script.contains("__zendiaAutomation"));
        assert!(script.contains("visual_text_object"));

        let resp_json = r#"{"kind":"targets","jump":"hints","targets":[{"id":"c1","x":10.0,"y":20.0,"width":80.0,"height":24.0,"kind":"control","nexts":[],"distance":3.5,"href":"https://example.com"}]}"#;
        let resp = parse_response(resp_json).unwrap();
        match resp {
            AutomationResponse::Targets { jump, targets, .. } => {
                assert_eq!(jump, JumpKind::Hints);
                assert_eq!(targets.len(), 1);
                assert_eq!(targets[0].id, "c1");
                assert_eq!(targets[0].kind, "control");
            }
            other => panic!("unexpected response: {other:?}"),
        }
        assert_eq!(
            parse_response(r#"{"kind":"need_runtime"}"#).unwrap(),
            AutomationResponse::NeedRuntime
        );
        assert!(
            !build_eval_script(&AutomationRequest::Caret, false)
                .unwrap()
                .contains("deepElements")
        );
    }

    #[test]
    fn agent_requests_and_responses_round_trip_json() {
        let obs = AutomationRequest::AgentObserve {
            outline: true,
            scope: Some("e12".to_string()),
        };
        let script = build_eval_script(&obs, true).unwrap();
        assert!(script.contains("agent_observe"));
        assert!(script.contains("agentObserve"));

        let act = AutomationRequest::AgentAct {
            action: "fill".to_string(),
            element: Some("e5".to_string()),
            text: Some("hello".to_string()),
            x: None,
            y: None,
            agent_color: Some("#d97757".to_string()),
            quiet: false,
        };
        let act_script = build_eval_script(&act, false).unwrap();
        assert!(act_script.contains("agent_act"));

        let media = AutomationRequest::AgentMediaCheck { sample_ms: 1000 };
        let media_script = build_eval_script(&media, true).unwrap();
        assert!(media_script.contains("agent_media_check"));
        assert!(media_script.contains("agentMediaCheck"));

        let resp = parse_response(r#"{"kind":"agent_result","data":{"ok":true,"url":"https://example.com"}}"#).unwrap();
        match resp {
            AutomationResponse::AgentResult { data } => {
                assert_eq!(data["ok"], serde_json::json!(true));
                assert_eq!(data["url"], serde_json::json!("https://example.com"));
            }
            other => panic!("unexpected response: {other:?}"),
        }

        let bridge =
            parse_response(r#"{"kind":"agent_ui_bridge","conversation_id":7,"action":"prompt","text":"next"}"#)
                .unwrap();
        assert_eq!(
            bridge,
            AutomationResponse::AgentUiBridge {
                conversation_id: 7,
                page_id: None,
                action: "prompt".to_string(),
                text: Some("next".to_string()),
                url: None,
                tab: None,
                height: None,
            }
        );
        assert_eq!(
            parse_response(r#"{"kind":"user_input"}"#).unwrap(),
            AutomationResponse::UserInput
        );
    }

    #[test]
    fn dictation_requests_and_responses_round_trip_json() {
        let probe = AutomationRequest::DictationProbe {
            site: "gemini".to_string(),
        };
        let probe_script = build_eval_script(&probe, true).unwrap();
        assert!(probe_script.contains("dictation_probe"));

        let live_script = build_eval_script(&AutomationRequest::CaptchaLiveState, true).unwrap();
        assert!(live_script.contains("captcha_live_state"));
        assert!(live_script.contains("captchaLiveState"));

        let inspect_script = build_eval_script(
            &AutomationRequest::CaptchaInspect {
                stay: true,
                want_parts: true,
            },
            true,
        )
        .unwrap();
        assert!(inspect_script.contains("captcha_inspect"));
        assert!(inspect_script.contains("challengeParts"));
        assert!(probe_script.contains("DICTATION_SITES"));
        assert!(probe_script.contains("speech-dictation-mic-button button"));
        assert!(probe_script.contains("textarea#mobile-composer-prompt"));

        let cancel = AutomationRequest::DictationCancel {
            site: "chatgpt".to_string(),
            live: true,
        };
        let cancel_script = build_eval_script(&cancel, false).unwrap();
        assert!(cancel_script.contains("dictation_cancel"));

        let microphone = AutomationRequest::DictationMicrophone {
            command: "close".to_string(),
            value: "250".to_string(),
        };
        let microphone_script = build_eval_script(&microphone, false).unwrap();
        assert!(microphone_script.contains("dictation_microphone"));

        let revoke_script = build_eval_script(&AutomationRequest::DictationRevoke, false).unwrap();
        assert!(revoke_script.contains("dictation_revoke"));

        assert_eq!(
            parse_response(r#"{"kind":"dictation_text","text":"hello world"}"#).unwrap(),
            AutomationResponse::DictationText {
                text: "hello world".to_string()
            }
        );
        match parse_response(r#"{"kind":"dictation_result","data":{"state":"ready"}}"#).unwrap() {
            AutomationResponse::DictationResult { data } => {
                assert_eq!(data["state"], serde_json::json!("ready"));
            }
            other => panic!("unexpected dictation response: {other:?}"),
        }
    }

    #[test]
    fn webchat_requests_and_responses_round_trip_json() {
        let probe = AutomationRequest::WebChatProbe {
            site: "chatgpt".to_string(),
        };
        let probe_script = build_eval_script(&probe, true).unwrap();
        assert!(probe_script.contains("web_chat_probe"));
        assert!(probe_script.contains("wcSiteSpec"));
        assert!(probe_script.contains("webChatInsertText"));
        assert!(probe_script.contains("webChatAttach"));
        assert!(probe_script.contains("webChatReplace"));

        let attach = AutomationRequest::WebChatAttach {
            site: "claude".to_string(),
            way: "paste".to_string(),
            files: vec![WebChatFilePayload {
                name: "region.png".to_string(),
                mime: "image/png".to_string(),
                data_base64: "iVBORw0KGgo=".to_string(),
            }],
        };
        let attach_script = build_eval_script(&attach, false).unwrap();
        assert!(attach_script.contains("web_chat_attach"));
        assert!(attach_script.contains("region.png"));

        let replace = AutomationRequest::WebChatReplace {
            text: "Rewritten paragraph".to_string(),
        };
        let replace_script = build_eval_script(&replace, false).unwrap();
        assert!(replace_script.contains("web_chat_replace"));

        match parse_response(
            r#"{"kind":"web_chat_result","data":{"state":"ready","streaming":false,"replyCount":1,"lastReply":"Done"}}"#,
        )
        .unwrap()
        {
            AutomationResponse::WebChatResult { data } => {
                assert_eq!(data["state"], serde_json::json!("ready"));
                assert_eq!(data["replyCount"], serde_json::json!(1));
                assert_eq!(data["lastReply"], serde_json::json!("Done"));
            }
            other => panic!("unexpected webchat response: {other:?}"),
        }
    }
}

#[cfg(test)]
mod field_event_tests {
    use super::*;

    #[test]
    fn a_field_focus_report_parses() {
        let json = r#"{"kind":"field_focus","origin":"https://a.test","box":{"x":1,"y":2,"width":3,"height":4},
            "siblings":[{"field_ref":2,"field_name":"zip","autocomplete":"postal-code","hints":"zip","input_type":"text",
            "value":"","autocomplete_off":false}],"field_ref":1,"field_name":"q","autocomplete":"","hints":"q",
            "input_type":"text","value":"ab","autocomplete_off":false}"#;
        match parse_response(json).unwrap() {
            AutomationResponse::FieldFocus { field, siblings, .. } => {
                assert_eq!(field.field_ref, 1);
                assert_eq!(field.value, "ab");
                assert_eq!(siblings[0].autocomplete, "postal-code");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn horizontal_scrollability_roundtrips() {
        let req = AutomationRequest::CanHorizontalScroll {
            probe_id: 42,
            x: 320.0,
            y: 180.0,
            delta_x: 20.0,
        };
        let script = build_eval_script(&req, false).unwrap();
        assert!(script.contains("can_horizontal_scroll"));
        assert!(script.contains("42"));
        assert_eq!(
            parse_response(r#"{"kind":"horizontal_scrollability","probe_id":42,"can_scroll":false}"#).unwrap(),
            AutomationResponse::HorizontalScrollability {
                probe_id: 42,
                can_scroll: false,
            }
        );
    }

    #[test]
    fn clipboard_requests_run_in_activation_world() {
        for req in [
            AutomationRequest::VisualYank,
            AutomationRequest::CopySelection,
            AutomationRequest::CutSelection,
        ] {
            assert!(req.needs_user_activation(), "{req:?} must request user activation");
            assert_eq!(req.world_name(), AUTOMATION_ACTIVATION_WORLD_NAME);
        }
        for req in [
            AutomationRequest::VisualEnter,
            AutomationRequest::VisualExit,
            AutomationRequest::Caret,
            AutomationRequest::JumpScan {
                jump: JumpKind::Hints,
                pattern: String::new(),
                top_only: false,
                include_fields: false,
                watch_mutations: false,
            },
        ] {
            assert!(!req.needs_user_activation(), "{req:?} must not request user activation");
            assert_eq!(req.world_name(), AUTOMATION_WORLD_NAME);
        }
        // Frame relay activation must stay scoped to actual clipboard actions, never read-only frame probes.
        assert!(
            AUTOMATION_WORLD_JS.contains(
                r#"const FRAME_ACTIVATION_OPS = new Set(["visual_yank", "copy_selection", "cut_selection"]);"#
            )
        );
        assert!(AUTOMATION_WORLD_JS.contains(r#"case "has_copy_selection":"#));
        assert!(AUTOMATION_WORLD_JS.contains(r#"case "has_cut_selection":"#));
    }

    #[test]
    fn page_serialization_roundtrips() {
        let script = build_eval_script(
            &AutomationRequest::SerializePage {
                files_dir: "Page_files".to_string(),
            },
            false,
        )
        .unwrap();
        assert!(script.contains("serialize_page") && script.contains("Page_files"));
        assert_eq!(
            parse_response(
                r#"{"kind":"page_serialized","html":"<html></html>","title":"T","url":"https://a.test/","text":"x","resources":[{"url":"https://a.test/a.png","path":"Page_files/1-a.png"}]}"#
            )
            .unwrap(),
            AutomationResponse::PageSerialized {
                html: "<html></html>".to_string(),
                title: "T".to_string(),
                url: "https://a.test/".to_string(),
                text: "x".to_string(),
                resources: vec![SavedResource {
                    url: "https://a.test/a.png".to_string(),
                    path: "Page_files/1-a.png".to_string(),
                    content: None,
                }],
            }
        );
    }

    #[test]
    fn web_channel_requests_and_responses_roundtrip() {
        let install = AutomationRequest::InstallWebChannel {
            allowed_origin: "https://accounts.firefox.com".to_string(),
            channel_id: "account_updates".to_string(),
        };
        let script = build_eval_script(&install, true).unwrap();
        assert!(script.contains("install_web_channel"));
        assert!(script.contains("WebChannelMessageToChrome"));
        assert!(script.contains("WebChannelMessageToContent"));

        let reply = AutomationRequest::WebChannelToContent {
            allowed_origin: "https://accounts.firefox.com".to_string(),
            channel_id: "account_updates".to_string(),
            message_json: r#"{"command":"fxaccounts:fxa_status","messageId":"1","data":{}}"#.to_string(),
        };
        let reply_script = build_eval_script(&reply, false).unwrap();
        assert!(reply_script.contains("web_channel_to_content"));

        let parsed = parse_response(
            r#"{"kind":"web_channel_to_chrome","origin":"https://accounts.firefox.com","channel_id":"account_updates","command":"fxaccounts:fxa_status","message_id":"42","data_json":"{\"isPairing\":false}"}"#,
        )
        .unwrap();
        assert_eq!(
            parsed,
            AutomationResponse::WebChannelToChrome {
                origin: "https://accounts.firefox.com".to_string(),
                channel_id: "account_updates".to_string(),
                command: "fxaccounts:fxa_status".to_string(),
                message_id: Some("42".to_string()),
                data_json: r#"{"isPairing":false}"#.to_string(),
            }
        );
    }

    #[test]
    fn readability_requests_and_responses_roundtrip() {
        let check = build_eval_script(&AutomationRequest::ReaderableCheck, false).unwrap();
        assert!(check.contains("__zendiaIsProbablyReaderable"));
        assert!(check.contains("isProbablyReaderable"));

        let extract =
            build_eval_script(&AutomationRequest::ExtractReaderArticle { for_simplify: false }, false).unwrap();
        assert!(extract.contains("__zendiaReadability"));
        assert!(extract.contains("function Readability("));
        assert!(extract.contains("extract_reader_article"));

        let restore = build_eval_script(&AutomationRequest::ReaderRestoreScroll { x: 0.0, y: 420.5 }, false).unwrap();
        assert!(restore.contains("reader_restore_scroll"));
        assert!(restore.contains("420.5"));

        let parsed = parse_response(
            r#"{"kind":"reader_article_extracted","ok":true,"url":"https://example.org/post","title":"Hello","byline":"Author","site_name":"Example","dir":"rtl","lang":"ar","length":500,"content_html":"<p>Hi</p>","blocks":[{"kind":"paragraph","runs":[{"text":"Hi","bold":true}]}],"scroll_x":0,"scroll_y":312.5}"#,
        )
        .unwrap();
        match parsed {
            AutomationResponse::ReaderArticleExtracted {
                ok,
                title,
                byline,
                dir,
                lang,
                blocks,
                scroll_y,
                ..
            } => {
                assert!(ok);
                assert_eq!(title, "Hello");
                assert_eq!(byline.as_deref(), Some("Author"));
                assert_eq!(dir.as_deref(), Some("rtl"));
                assert_eq!(lang.as_deref(), Some("ar"));
                assert_eq!(blocks.len(), 1);
                assert!((scroll_y - 312.5).abs() < 0.01);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}
