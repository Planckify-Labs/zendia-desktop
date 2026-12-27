/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Speech-to-text dictation for the AI agent panel, ported 1:1 from `ZendiaWebChatDictation.sys.mjs`.
//!
//! Uses Google Gemini's web speech-to-text by default and falls back to ChatGPT when Gemini is unavailable or signed
//! out. Each site runs in a hidden `440×620` Hub auxiliary view sharing the browser's ordinary session cookies. Its
//! dictation button is pressed via the Automation World + real trusted Hub clicks, the site asks for the microphone
//! with Zendia's native permission prompt, and incremental text written into the site's composer streams straight into
//! the agent panel. Nothing is ever sent to the site.
//!
//! The user speaks to the browser, not to a site. The browser listens from the moment the key goes down
//! (`KeptMicrophone` in LibWeb), and the site gets all of it once it asks for the microphone, however long it took to
//! load. After the key is let go of, the site still gets what was said until then, and only then is told to stop. What
//! the user says while the site writes is kept for the dictation after it. `decide.rs` has the timing.
//!
//! Set `ZENDIA_DICTATION_DEBUG=1` (or `zendia.dictation.debug = true`) to show the live dictation views in the
//! bottom-left corner of the window and log every step to stderr, or `ZENDIA_DICTATION_DEBUG=log` for the steps alone.

mod decide;
mod upkeep;

use crate::hub_adapter::HubTabAdapter;
use decide::{
    AfterPress, NOTHING_WRITTEN, PageCheck, PageMicrophone, WritesAlong, Writing, after_press, done_writing,
    last_words_take, site_heard_everything,
};
use hub_protocol::URL_URL;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use upkeep::{PageAges, Remembered, Upkeep, age, upkeep};
use zendia_automation::{AutomationRequest, AutomationResponse};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::site_info::{PermissionState, SitePermissionKind};
use zendia_browser_core::stub::StubBackend;
use zendia_browser_core::webchat::builtin_chat_sites;

/// The sites dictation is done with, in priority order: Gemini first, ChatGPT fallback.
pub const DICTATION_SITES: [&str; 2] = ["gemini", "chatgpt"];

const POLL: Duration = Duration::from_millis(60);
const QUERY_TIMEOUT: Duration = Duration::from_millis(5_000);
/// For what is asked over and over: a page that is busy, or on its way to another one, is asked again.
const POLL_QUERY_TIMEOUT: Duration = Duration::from_millis(1_500);
/// A page that has not loaded by then does not, or not in time.
const READY_TIMEOUT: Duration = Duration::from_millis(25_000);
/// A page that has loaded and not shown its microphone button for this long has none.
const BUTTON_TIMEOUT: Duration = Duration::from_millis(9_000);
/// The other site's page is loaded too when the first one takes this long, and used when that is ready first.
const PREPARE_OTHER_AFTER: Duration = Duration::from_millis(2_500);
const SLOW_AFTER: Duration = Duration::from_millis(7_000);
/// A computer that has just woken up has no network for a moment.
const WAIT_FOR_NETWORK: Duration = Duration::from_millis(8_000);
/// A site that failed gets a new page this long after the user began to speak, and not later.
const TRY_AGAIN_WITHIN: Duration = Duration::from_millis(20_000);
/// A sign-in button can show before the rest of the page: it has to stay.
const LOGIN_SETTLE: Duration = Duration::from_millis(2_500);
/// The microphone comes this soon after the user allowed it, unless the site gave up on it while the question stood open.
const MICROPHONE_AFTER_ANSWER: Duration = Duration::from_millis(3_000);
/// The first page after the browser started takes this long at most, on a slow computer, before it can hear the user.
const FIRST_PAGE_HEARS_BY: Duration = Duration::from_millis(5_000);
/// How often the microphone button is pressed before the site gets a new page. The last press is a click by script.
const MOST_PRESSES: u32 = 3;
/// People let go of the key with the last word still on their lips.
const AFTER_RELEASE: Duration = Duration::from_millis(300);
/// What the browser heard is copied from the page this often: while the page loads, it may go on to another one, and
/// later it may crash, or not write anything down.
const COPY_WHILE_LOADING: Duration = Duration::from_millis(100);
const COPY_WHILE_SPEAKING: Duration = Duration::from_millis(1_000);
/// A site that has the microphone and does not read it by then won't.
const READS_BY: Duration = Duration::from_millis(4_000);
/// A site that could not dictate comes after the other one for this long. Whatever is wrong with it takes seconds to find
/// out each time.
const AVOID_FAILED_SITE: Duration = Duration::from_secs(10 * 60);
/// With text already there, more than this is not said all over again to a new page, which takes as long as it took.
const MOST_TO_REPEAT: Duration = Duration::from_millis(20_000);
/// A site that swaps its microphone for another has none for a moment.
const SITE_LET_GO_AFTER: Duration = Duration::from_millis(300);
/// After the site's own stop was pressed, it may keep the microphone while it finishes; revoked only after this long.
const STOP_GRACE: Duration = Duration::from_millis(6_000);
const MAX_TEXT: usize = 20_000;
/// The start is over by then.
const LOAD_AHEAD_AFTER: Duration = Duration::from_secs(6);
const UPKEEP_EVERY: Duration = Duration::from_secs(60);
/// Some pages load themselves anew right after they are there.
const SETTLED_AFTER: Duration = Duration::from_secs(10);

/// Four-state dictation lifecycle matching `ZendiaWebChatDictation.sys.mjs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DictationPhase {
    #[default]
    Idle,
    Connecting,
    Listening,
    Finishing,
}

impl DictationPhase {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Connecting => "connecting",
            Self::Listening => "listening",
            Self::Finishing => "finishing",
        }
    }

    pub const fn is_active(self) -> bool {
        !matches!(self, Self::Idle)
    }
}

/// Site descriptor for one dictation backend (`gemini` or `chatgpt`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DictationSite {
    pub id: String,
    pub name: String,
    pub url: String,
}

impl DictationSite {
    pub fn host(&self) -> String {
        url_host(&self.url).unwrap_or_else(|| self.name.clone())
    }
}

/// Live debug view metadata shown in the bottom-left corner when `ZENDIA_DICTATION_DEBUG=1` or `dictation_debug` is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DictationDebugView {
    pub site_id: String,
    pub site_name: String,
    pub view_id: u64,
    pub state: String,
    pub url: String,
}

/// UI snapshot published whenever dictation state, message, prompting flag, or debug views change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DictationStatusSnapshot {
    pub phase: DictationPhase,
    pub site_id: Option<String>,
    pub site_name: Option<String>,
    pub message: String,
    pub warning: bool,
    /// True while `phase == Connecting` and the site's microphone permission prompt is currently waiting on the user.
    pub prompting: bool,
    /// Active dictation Hub `view_id` (if any) so the permission prompt overlay knows which hidden view may prompt.
    pub active_view_id: Option<u64>,
    /// Populated only when dictation debugging is enabled.
    pub debug_views: Vec<DictationDebugView>,
}

/// Events streamed from [`DictationController`] to the Freya UI thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DictationUiEvent {
    State(DictationStatusSnapshot),
    /// All that was heard in this dictation so far.
    Text(String),
    /// The text is complete, and what follows belongs after it: the user spoke on meanwhile.
    GoesOn,
}

#[derive(Clone, Debug)]
struct DictationView {
    site: DictationSite,
    view_id: u64,
    home: Option<String>,
}

/// Why a page could not dictate.
#[derive(Clone, Debug, PartialEq)]
enum Failure {
    NotLoaded,
    NoButton,
    /// The button was there, and no press made the site listen.
    DidNotListen,
    Crashed,
    /// The page went on to another one, or loaded anew, and what it heard went with it.
    PageLeft,
    /// It heard a voice, and wrote nothing.
    WroteNothing,
    /// The other site is ready before this one.
    Slow,
    Login,
    /// The user said no to the prompt.
    Refused,
    /// The user said no before.
    Blocked,
    /// The user let go of the key without a word.
    NothingSaid(PageMicrophone),
}

/// How a dictation ended.
#[derive(Clone, Debug, PartialEq)]
enum Ending {
    /// What was said is in the text, or the user ended it.
    Written,
    Failed(String),
    Login(DictationSite),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageState {
    Ready,
    Login,
    /// A dictation began with it.
    Taken,
    Unavailable,
}

/// What the user says after a dictation that is still being written down.
#[derive(Clone, Copy, Debug)]
struct NextDictation {
    held: bool,
    released_at: Option<Instant>,
}

/// What the user said, in Base64: 16-bit samples, 16000 a second. The engine hands it out in blocks of 10 ms, three at a
/// time, so that one piece can follow the other.
#[derive(Default)]
struct Sound {
    base64: String,
    /// When the last of it was caught, in nanoseconds of a clock that all pages share.
    until: i64,
    /// The page that heard it, and that goes on hearing the user until the next page does.
    heard_by: Option<LostPage>,
    /// How much of it comes before the dictation that this page is at.
    blocks_before_page: usize,
    /// The page that heard the user before there was one of the site. A new page may well load itself anew, and until that
    /// is over, this one hears all of it too.
    backup: Option<LostPage>,
}

/// A page whose site can't write down what was said.
struct LostPage {
    view: DictationView,
    /// It is not used again.
    is_removed: bool,
}

impl Sound {
    const BLOCK_BYTES: usize = 320;
    /// Nobody waits for more to be written down again.
    const LONGEST: usize = 300 * 100 * Self::BLOCK_BYTES / 3 * 4;

    fn is_empty(&self) -> bool {
        self.base64.is_empty()
    }

    fn blocks(&self) -> usize {
        self.base64.len() / 4 * 3 / Self::BLOCK_BYTES
    }

    fn before_page(&self) -> Duration {
        Duration::from_millis(self.blocks_before_page as u64 * 10)
    }

    fn length(&self) -> Duration {
        Duration::from_millis(self.blocks() as u64 * 10)
    }

    fn shorten_to(&mut self, length: Duration) {
        let blocks = (length.as_millis() as usize / 10).next_multiple_of(3);
        self.base64.truncate(blocks * Self::BLOCK_BYTES / 3 * 4);
    }

    fn append(&mut self, more: &str) {
        if self.base64.len() < Self::LONGEST {
            self.base64.push_str(more);
        }
    }
}

#[derive(Default)]
struct DictationInner {
    views: HashMap<String, DictationView>,
    making: HashSet<String>,
    phase: DictationPhase,
    active_site: Option<DictationSite>,
    active_view_id: Option<u64>,
    run: u64,
    text: String,
    text_at: Option<Instant>,
    /// When the site got the first sound of a voice, and wrote its first text.
    voice_at: Option<Instant>,
    first_text_at: Option<Instant>,
    /// When it got the last sound of a voice.
    voice_left_at: Option<Instant>,
    /// How long that took each site the last time.
    takes: HashMap<String, Duration>,
    note: String,
    prompting: bool,
    /// The browser hears the user: the microphone has opened, and its sound arrives.
    hears: bool,
    started_at: Option<Instant>,
    /// How often the user pressed the key to speak on.
    presses: u32,
    /// The page it listens for, which may not be the active one yet.
    hearing_view_id: Option<u64>,
    /// See `Sound::backup`.
    backup_view_id: Option<u64>,
    /// The site gets what the browser hears.
    site_listens: bool,
    /// The user holds a key while speaking.
    held: bool,
    /// The user is done speaking.
    released_at: Option<Instant>,
    /// The site gets no more of what is said: it was told to stop, or did so by itself. Until then the user may speak on.
    told_to_stop: bool,
    /// This dictation follows one that has just been written down.
    goes_on: bool,
    next: Option<NextDictation>,
    /// The last dictation is still being cleared away on its page.
    clearing: bool,
    /// Pages that hear the user until another one does.
    lost_pages: usize,
    /// Sites that were loaded while another one took its time.
    prepared: HashSet<String>,
    /// When dictation was used, and which sites the user is not signed in to: the others come first.
    remembered: Remembered,
    /// When the pages were loaded, by site.
    loaded_at: HashMap<String, SystemTime>,
    /// When no page could be loaded ahead, and how often in a row.
    not_loaded: Option<(SystemTime, u32)>,
    panel_opened_at: Option<SystemTime>,
    /// A thread sees to it that the page is there and is not too old.
    has_upkeep: bool,
    /// When a site could not dictate and the other one could.
    failed_at: HashMap<String, Instant>,
    /// The site that wrote down what was said last.
    last_view: Option<String>,
}

impl DictationInner {
    fn begin(&mut self, dictation: NextDictation) {
        self.forget_text();
        self.prompting = false;
        self.hears = false;
        self.site_listens = false;
        self.held = dictation.held;
        self.released_at = dictation.released_at;
        self.told_to_stop = false;
        self.goes_on = false;
    }

    /// What the user went on to say belongs to this dictation after all, as a page hears it that starts from the
    /// beginning. Returns whether there was any.
    fn join_next(&mut self) -> bool {
        let Some(next) = self.next.take() else {
            return false;
        };
        self.released_at = next.released_at;
        self.held = next.held;
        self.phase = self.step().0;
        true
    }

    /// The user speaks again before the last of it is written down. Returns what the page's microphone is to do.
    fn speak_on(&mut self, held: bool) -> Option<&'static str> {
        self.presses = self.presses.wrapping_add(1);
        if let Some(next) = &mut self.next {
            next.released_at.take()?;
            next.held = held;
        } else if self.told_to_stop {
            self.next = Some(NextDictation {
                held,
                released_at: None,
            });
        } else {
            self.released_at = None;
            self.held = held;
            self.phase = self.step().0;
            return Some("keep");
        }
        Some("keep_after_next")
    }

    fn hearing_view(&self) -> Option<u64> {
        self.hearing_view_id.or(self.active_view_id)
    }

    /// The user is still speaking, or is about to.
    fn is_speaking(&self) -> bool {
        self.phase.is_active()
            && (self.released_at.is_none() || self.next.is_some_and(|next| next.released_at.is_none()))
    }

    fn forget_text(&mut self) {
        self.text.clear();
        self.text_at = None;
        self.voice_at = None;
        self.first_text_at = None;
        self.voice_left_at = None;
    }

    /// Notes when the site got the first and the last sound of a voice.
    fn voice_went_to_site(&mut self, ago: Option<Duration>) {
        if let Some(at) = ago.and_then(|ago| Instant::now().checked_sub(ago)) {
            self.voice_at.get_or_insert(at);
            self.voice_left_at = Some(at);
        }
    }

    /// How long the site takes to write what it hears.
    fn takes(&self, site: &str) -> Option<Duration> {
        match (self.voice_at, self.first_text_at) {
            (Some(voice), Some(text)) => Some(text.saturating_duration_since(voice)),
            _ => self.takes.get(site).copied(),
        }
    }

    /// Ends the dictation, and returns the page that is to be cleared.
    fn end(&mut self) -> Option<DictationView> {
        let view = self
            .active_view_id
            .and_then(|view_id| self.views.values().find(|view| view.view_id == view_id).cloned());
        self.phase = DictationPhase::Idle;
        self.active_view_id = None;
        self.hearing_view_id = None;
        self.backup_view_id = None;
        self.active_site = None;
        self.next = None;
        self.begin(NextDictation {
            held: false,
            released_at: None,
        });
        view
    }

    fn set_note(&mut self, note: String) {
        if self.note.is_empty() {
            self.note = note;
        }
    }

    /// What the user is told while a dictation goes on.
    fn step(&self) -> (DictationPhase, String) {
        let Some(site) = &self.active_site else {
            return (DictationPhase::Connecting, String::new());
        };
        let name = &site.name;
        if self.prompting {
            return (
                DictationPhase::Connecting,
                format!("Allow {} to use the microphone", site.host()),
            );
        }
        if self.next.is_some_and(|next| next.released_at.is_none()) {
            return (
                DictationPhase::Finishing,
                format!("Speak on \u{00b7} {name} is still writing down what you said"),
            );
        }
        if self.released_at.is_some() {
            return (DictationPhase::Finishing, format!("{name} is writing it down\u{2026}"));
        }
        if self.site_listens || self.hears {
            let who = if self.site_listens {
                format!("{name} is listening")
            } else {
                format!("connecting to {name}")
            };
            let why = if self.note.is_empty() {
                String::new()
            } else {
                format!(" ({})", self.note)
            };
            return (
                DictationPhase::Listening,
                format!("Speak now \u{00b7} {who}{why} \u{00b7} mic finishes \u{00b7} Enter sends"),
            );
        }
        let why = if self.note.is_empty() {
            String::new()
        } else {
            format!("{} \u{00b7} ", self.note)
        };
        (
            DictationPhase::Connecting,
            format!("{why}Connecting to {name} dictation\u{2026}"),
        )
    }
}

/// Window-scoped speech-to-text controller backed by hidden Hub views for Gemini (default) and ChatGPT (fallback).
pub struct DictationController {
    core: Arc<StubBackend>,
    adapter: Arc<HubTabAdapter>,
    inner: Mutex<DictationInner>,
    ui_tx: async_channel::Sender<DictationUiEvent>,
    ui_rx: async_channel::Receiver<DictationUiEvent>,
}

impl DictationController {
    pub fn new(core: Arc<StubBackend>, adapter: Arc<HubTabAdapter>) -> Arc<Self> {
        let (ui_tx, ui_rx) = async_channel::unbounded();
        let controller = Arc::new(Self {
            core,
            adapter: Arc::clone(&adapter),
            inner: Mutex::new(DictationInner::default()),
            ui_tx,
            ui_rx,
        });
        let weak = Arc::downgrade(&controller);
        adapter.set_dictation_text_sink(move |view_id, text| {
            if let Some(ctrl) = weak.upgrade() {
                ctrl.receive_text(view_id, &text);
            }
        });
        let remembered = Remembered::load();
        let is_used_lately = remembered.is_used_lately();
        controller.lock().remembered = remembered;
        if is_used_lately {
            controller.look_after_page();
        }
        controller
    }

    pub fn ui_receiver(&self) -> async_channel::Receiver<DictationUiEvent> {
        self.ui_rx.clone()
    }

    pub fn debug_enabled(&self) -> bool {
        env_dictation_debug() || self.core.model().settings.dictation_debug
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, DictationInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn phase(&self) -> DictationPhase {
        self.lock().phase
    }

    /// Whether the user can speak now, and what they say is not lost.
    pub fn hears(&self) -> bool {
        let inner = self.lock();
        inner.hears || inner.site_listens
    }

    pub fn is_active(&self) -> bool {
        self.phase().is_active()
    }

    /// Whether the active dictation site's microphone permission prompt is currently waiting on the user.
    pub fn is_prompting(&self) -> bool {
        let (phase, view_id) = {
            let inner = self.lock();
            (inner.phase, inner.active_view_id)
        };
        phase == DictationPhase::Connecting
            && view_id.is_some_and(|vid| self.adapter.has_microphone_prompt_for_view(vid))
    }

    /// Returns the Hub `view_id` currently allowed to show a microphone prompt while dictation is active.
    pub fn active_prompt_view_id(&self) -> Option<u64> {
        let inner = self.lock();
        if inner.phase.is_active() {
            inner.active_view_id
        } else {
            None
        }
    }

    /// Loads the page dictation is done with when the agent panel opens, so that it is ready when the user speaks.
    pub fn warm_up(self: &Arc<Self>) {
        if !self.core.model().settings.dictation_preload {
            return;
        }
        {
            let mut inner = self.lock();
            inner.panel_opened_at = Some(SystemTime::now());
        }
        self.look_after_page();
        {
            let inner = self.lock();
            if inner.phase.is_active() || !inner.views.is_empty() || !inner.making.is_empty() {
                return;
            }
        }
        let this = Arc::clone(self);
        std::thread::spawn(move || this.load_ahead());
    }

    /// Loads the page of the first site that the user can dictate with, while nobody waits for it.
    fn load_ahead(self: &Arc<Self>) {
        let is_there = self.load_first_that_can();
        let mut inner = self.lock();
        if is_there {
            inner.not_loaded = None;
        } else {
            let times = inner.not_loaded.map_or(0, |(_, times)| times);
            inner.not_loaded = Some((SystemTime::now(), times.saturating_add(1)));
        }
    }

    /// Returns whether there is a page now, or the user began to dictate and gets one.
    fn load_first_that_can(self: &Arc<Self>) -> bool {
        for site in self.sites_in_order() {
            // A page that would not load is loaded once more.
            for _ in 0..2 {
                let Some(view) = self.ensure_view(&site) else {
                    return false;
                };
                self.publish_debug_snapshot();
                match self.wait_until_loaded(&view) {
                    PageState::Ready => {
                        // An unused page must not burn timers in the background.
                        self.while_idle(&site.id, || self.deactivate_view(view.view_id));
                        self.publish_debug_snapshot();
                        return true;
                    }
                    PageState::Login => {
                        self.signed_out(&site.id);
                        if !self.while_idle(&site.id, || self.destroy_view(&site.id)) {
                            return true;
                        }
                        break;
                    }
                    PageState::Taken => return true,
                    PageState::Unavailable => {
                        if !self.while_idle(&site.id, || self.destroy_view(&site.id)) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    /// Does something to the site's page, unless the user dictates. Whoever begins to waits for that in `ensure_view()`.
    fn while_idle(&self, site_id: &str, change: impl FnOnce()) -> bool {
        {
            let mut inner = self.lock();
            if inner.phase.is_active() || !inner.making.insert(site_id.to_string()) {
                return false;
            }
        }
        change();
        self.lock().making.remove(site_id);
        true
    }

    /// From now on the page is there when the user wants to dictate, as fresh as it has to be.
    fn look_after_page(self: &Arc<Self>) {
        if std::mem::replace(&mut self.lock().has_upkeep, true) {
            return;
        }
        let weak = Arc::downgrade(self);
        let _ = std::thread::Builder::new()
            .name("zendia-dictation-page".to_owned())
            .spawn(move || {
                let mut pause = LOAD_AHEAD_AFTER;
                loop {
                    std::thread::sleep(pause);
                    pause = (UPKEEP_EVERY / upkeep::speed()).max(Duration::from_millis(10));
                    let Some(this) = weak.upgrade() else {
                        return;
                    };
                    if !this.do_upkeep() {
                        return;
                    }
                }
            });
    }

    fn do_upkeep(self: &Arc<Self>) -> bool {
        let (step, view) = {
            let may_load = self.core.model().settings.dictation_preload;
            let mut inner = self.lock();
            if inner.phase.is_active() || !inner.making.is_empty() {
                return true;
            }
            let view = inner.views.values().next().cloned();
            let ages = PageAges {
                used: age(inner.remembered.used_at),
                panel_opened: age(inner.panel_opened_at),
                loaded: view
                    .as_ref()
                    .map(|view| age(inner.loaded_at.get(&view.site.id).copied()).unwrap_or_default()),
                failed: inner
                    .not_loaded
                    .map(|(at, times)| (age(Some(at)).unwrap_or_default(), times)),
                may_load,
            };
            let step = upkeep(&ages);
            // Stop waking every 60 s once there is no loaded view and nothing wants to preload one.
            if step == Upkeep::Nothing && view.is_none() && (!may_load || !inner.remembered.is_used_lately()) {
                inner.has_upkeep = false;
                return false;
            }
            (step, view)
        };
        match (step, view) {
            (Upkeep::Load, _) => {
                self.log("the page is loaded ahead");
                self.load_ahead();
            }
            (Upkeep::LoadAgain, Some(view)) => {
                // NB: What was loaded for it is still in the cache. The page itself has grown over the hours.
                if self.while_idle(&view.site.id, || self.destroy_view(&view.site.id)) {
                    self.log(&format!("{}: the page is old, loading it again", view.site.name));
                    self.load_ahead();
                }
            }
            (Upkeep::LetGo, Some(view)) => {
                if self.while_idle(&view.site.id, || self.destroy_view(&view.site.id)) {
                    self.log(&format!("{}: nobody has used the page for long", view.site.name));
                }
            }
            _ => {}
        }
        true
    }

    /// Whether the page is on its way, also when it was only just asked for.
    fn page_loads(&self, view: &DictationView) -> bool {
        self.adapter.is_auxiliary_loading(view.view_id) || self.adapter.view_media_state(view.view_id).is_loading
    }

    fn signed_out(&self, site_id: &str) {
        let mut inner = self.lock();
        inner
            .remembered
            .signed_out
            .insert(site_id.to_string(), SystemTime::now());
        inner.remembered.save();
    }

    /// Waits for the page nobody dictates to yet.
    fn wait_until_loaded(&self, view: &DictationView) -> PageState {
        let deadline = Instant::now() + READY_TIMEOUT;
        let mut login_since: Option<Instant> = None;
        while Instant::now() < deadline {
            if self.is_active() {
                return PageState::Taken;
            }
            if self.adapter.view_media_state(view.view_id).crashed {
                return PageState::Unavailable;
            }
            let probe = self.probe(view);
            match probe
                .as_ref()
                .and_then(|probe| probe.get("state"))
                .and_then(|v| v.as_str())
            {
                Some("ready") => {
                    self.remember_home(view, probe.as_ref());
                    return PageState::Ready;
                }
                // A sign-in button can show before the rest of the page: it has to stay.
                Some("login") if login_since.get_or_insert_with(Instant::now).elapsed() >= LOGIN_SETTLE => {
                    return PageState::Login;
                }
                Some("failed") => return PageState::Unavailable,
                _ => std::thread::sleep(Duration::from_millis(500)),
            }
        }
        PageState::Unavailable
    }

    /// Microphone button action: start from idle, cancel while connecting, finish while listening. While the site
    /// writes down what was said, the user may speak on.
    pub fn toggle(self: &Arc<Self>) {
        let (phase, speaks_on) = {
            let inner = self.lock();
            (
                inner.phase,
                inner.next.as_ref().is_some_and(|next| next.released_at.is_none()),
            )
        };
        match phase {
            DictationPhase::Idle => self.start(false),
            DictationPhase::Finishing if !speaks_on => self.start(false),
            DictationPhase::Connecting => self.cancel(),
            DictationPhase::Listening | DictationPhase::Finishing => {
                self.stop();
            }
        }
    }

    /// Starts dictation. The browser listens at once, and the first site that can dictate gets all that was said.
    ///
    /// `held` is whether the user holds a key while speaking: then the dictation goes on over the pauses in which a
    /// site stops listening by itself.
    pub fn start(self: &Arc<Self>, held: bool) {
        let run = {
            let mut inner = self.lock();
            match inner.phase {
                DictationPhase::Idle => {}
                DictationPhase::Finishing => {
                    let Some(command) = inner.speak_on(held) else {
                        return;
                    };
                    let view_id = inner.hearing_view();
                    let backup = inner.backup_view_id;
                    drop(inner);
                    self.log("speaks on");
                    if let Some(view_id) = view_id {
                        self.post_microphone(view_id, command, "");
                    }
                    if let Some(view_id) = backup {
                        self.post_microphone(view_id, "keep", "");
                    }
                    self.publish();
                    return;
                }
                DictationPhase::Connecting | DictationPhase::Listening => return,
            }
            inner.run = inner.run.wrapping_add(1);
            inner.phase = DictationPhase::Connecting;
            inner.begin(NextDictation {
                held,
                released_at: None,
            });
            inner.started_at = Some(Instant::now());
            inner.note.clear();
            inner.run
        };
        self.log("start");
        let this = Arc::clone(self);
        std::thread::spawn(move || this.run(run));
    }

    /// The user is done speaking: the site writes down what it heard, all of it, also what it has yet to get.
    ///
    /// Returns whether anything was heard. If not, nothing listened yet, and the dictation is over.
    pub fn stop(self: &Arc<Self>) -> bool {
        let now = Instant::now();
        let (view_id, command, backup) = {
            let mut inner = self.lock();
            let backup = inner.backup_view_id;
            if let Some(next) = inner.next.as_mut() {
                if next.released_at.is_some() {
                    return true;
                }
                next.released_at = Some(now);
                (inner.hearing_view(), "close_after_next", backup)
            } else {
                match inner.phase {
                    DictationPhase::Idle | DictationPhase::Finishing => return true,
                    DictationPhase::Connecting | DictationPhase::Listening => {}
                }
                if !inner.hears && !inner.site_listens && inner.hearing_view_id.is_none() {
                    drop(inner);
                    self.cancel();
                    return false;
                }
                if inner.released_at.is_some() {
                    return true;
                }
                inner.released_at = Some(now);
                (inner.hearing_view(), "close", backup)
            }
        };
        if let Some(view_id) = backup {
            self.post_microphone(view_id, "close", &AFTER_RELEASE.as_millis().to_string());
        }
        if let Some(view_id) = view_id {
            // NB: Posted from here, as every moment later is a moment more of the room.
            self.post_microphone(view_id, command, &AFTER_RELEASE.as_millis().to_string());
        }
        self.log("the user is done");
        self.publish();
        true
    }

    /// Cancels an active or connecting dictation: nothing of what was said is kept.
    pub fn cancel(self: &Arc<Self>) {
        let view = {
            let mut inner = self.lock();
            if inner.phase == DictationPhase::Idle {
                return;
            }
            inner.run = inner.run.wrapping_add(1);
            let view = inner.end();
            inner.clearing = view.is_some();
            self.emit_locked(&mut inner, DictationPhase::Idle, String::new(), false);
            view
        };
        if let Some(v) = view {
            // Dismiss any visible permission prompt immediately on the UI thread, then clean up the page off-thread so
            // canceling never blocks the UI waiting on WebContent.
            self.adapter.dismiss_permission_prompts_for_view(v.view_id);
            let this = Arc::clone(self);
            std::thread::spawn(move || {
                this.cancel_page(&v);
                this.leave_page(&v);
            });
        }
    }

    /// Destroys all hidden dictation views on window shutdown.
    pub fn shutdown(&self) {
        let view_ids: Vec<u64> = {
            let mut inner = self.lock();
            inner.run = inner.run.wrapping_add(1);
            let mut ids: Vec<u64> = inner.views.drain().map(|(_, v)| v.view_id).collect();
            for extra in [inner.active_view_id, inner.hearing_view_id, inner.backup_view_id]
                .into_iter()
                .flatten()
            {
                if !ids.contains(&extra) {
                    ids.push(extra);
                }
            }
            inner.end();
            ids
        };
        for view_id in view_ids {
            self.adapter.destroy_auxiliary_view(view_id);
        }
    }

    /// Receives an incremental transcription pushed from a hidden dictation view.
    pub fn receive_text(&self, view_id: u64, raw: &str) {
        let text = without_controls(&raw.chars().take(MAX_TEXT).collect::<String>());
        let changed = {
            let mut inner = self.lock();
            if inner.phase == DictationPhase::Idle || inner.active_view_id != Some(view_id) {
                return;
            }
            if inner.text == text {
                false
            } else {
                inner.text = text.clone();
                inner.text_at = Some(Instant::now());
                inner.first_text_at = inner.first_text_at.or(inner.text_at);
                true
            }
        };
        if changed {
            let preview: String = text.chars().take(200).collect();
            self.log(&format!("text ({}): {preview}", text.len()));
            let _ = self.ui_tx.send_blocking(DictationUiEvent::Text(text));
        }
    }

    // ---------------------------------------------------------------------------------------------------------------
    // One dictation after the other, on a thread of its own
    // ---------------------------------------------------------------------------------------------------------------

    fn run(self: &Arc<Self>, mut run: u64) {
        loop {
            let ending = self.dictate(run);
            let next_run = {
                let mut inner = self.lock();
                if inner.run != run {
                    return;
                }
                match (inner.next.take(), &ending) {
                    (Some(next), Ending::Written) => {
                        inner.run = inner.run.wrapping_add(1);
                        inner.begin(next);
                        inner.hears = true;
                        inner.goes_on = true;
                        Some((inner.run, inner.active_view_id))
                    }
                    _ => None,
                }
            };
            if let Some((next_run, view_id)) = next_run {
                if let Some(view_id) = view_id {
                    let _ = self.microphone(view_id, "advance", "");
                }
                self.log("goes on with what was said meanwhile");
                let _ = self.ui_tx.send_blocking(DictationUiEvent::GoesOn);
                run = next_run;
                self.publish();
                continue;
            }
            self.end(run, ending);
            return;
        }
    }

    fn end(self: &Arc<Self>, run: u64, ending: Ending) {
        let (message, warning) = match &ending {
            Ending::Written => (String::new(), false),
            Ending::Failed(message) => (message.clone(), true),
            Ending::Login(site) => (
                format!("Sign in to {} in the tab that opened, then dictate again.", site.name),
                true,
            ),
        };
        let view = {
            let mut inner = self.lock();
            if inner.run != run {
                return;
            }
            inner.run = inner.run.wrapping_add(1);
            let view = inner.end();
            inner.clearing = view.is_some();
            self.emit_locked(&mut inner, DictationPhase::Idle, message, warning);
            view
        };
        if let Ending::Login(site) = ending {
            let _ = self
                .adapter
                .open_url_tab(Some(URL_URL::from_serialization(site.url)), None, true);
        }
        if let Some(view) = view {
            self.leave_page(&view);
        }
        self.destroy_spare_views();
        self.look_after_page();
    }

    fn dictate(self: &Arc<Self>, run: u64) -> Ending {
        let since = Instant::now();
        let is_clearing = || {
            let inner = self.lock();
            inner.clearing || inner.lost_pages > 0
        };
        while is_clearing() && since.elapsed() < QUERY_TIMEOUT {
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut sound = Sound::default();
        let ending = self.dictate_on_any(run, &mut sound);
        self.let_go_of_backup(&mut sound);
        self.let_go_of_lost_page(&mut sound);
        ending
    }

    /// Dictates with the first site that can. `sound` is what a page heard that then could not use it.
    fn dictate_on_any(self: &Arc<Self>, run: u64, sound: &mut Sound) -> Ending {
        let started_at = Instant::now();
        let sites = self.sites_in_order();
        let mut wrote_a_part = false;
        let mut failures: Vec<(DictationSite, Failure)> = Vec::new();
        let mut waiting: std::collections::VecDeque<(DictationSite, u32)> =
            sites.iter().cloned().map(|site| (site, 0)).collect();

        while let Some((site, tries)) = waiting.pop_front() {
            if !self.is_current_run(run) {
                return Ending::Written;
            }
            {
                let mut inner = self.lock();
                inner.active_site = Some(site.clone());
                inner.site_listens = false;
                inner.prompting = false;
                // What the user has in the box stays until the next site writes.
                wrote_a_part |= !inner.text.is_empty();
                inner.forget_text();
            }
            self.publish();
            let other_site = waiting.front().map(|(site, _)| site.clone());
            self.hear_before_page(run, &site, sound);
            let result = match self.ensure_view(&site) {
                Some(view) => self.dictate_on(&view, run, sound, other_site.as_ref()),
                None => Err(Failure::NotLoaded),
            };
            let failure = match result {
                Ok(ending) => {
                    if ending == Ending::Written && self.is_current_run(run) {
                        let mut inner = self.lock();
                        for (failed, failure) in &failures {
                            if *failure != Failure::Login {
                                inner.failed_at.insert(failed.id.clone(), Instant::now());
                            }
                        }
                        inner.failed_at.remove(&site.id);
                    }
                    return ending;
                }
                Err(failure) => failure,
            };
            self.log(&format!("{}: {failure:?}", site.name));
            if !self.is_current_run(run) {
                return Ending::Written;
            }
            let has_text = !self.lock().text.is_empty();
            if has_text && matches!(failure, Failure::Crashed | Failure::PageLeft) && sound.length() > MOST_TO_REPEAT {
                self.remove_view(&site.id, sound);
                let mut inner = self.lock();
                if inner.next.is_none() && inner.held && inner.released_at.is_none() {
                    inner.next = Some(NextDictation {
                        held: true,
                        released_at: None,
                    });
                }
                if inner.next.is_some() {
                    return Ending::Written;
                }
                return Ending::Failed(format!("{} stopped working. The last words may be missing.", site.name));
            }
            match failure {
                // Only the end of a dictation that is written down, or the user speaks again.
                Failure::NothingSaid(_) if self.speaks_after_silence() => return Ending::Written,
                Failure::NothingSaid(ref microphone) => {
                    return Ending::Failed(if microphone.is_dead() {
                        "The microphone gives no sound. Check that it is not muted.".to_string()
                    } else {
                        "Nothing was heard. Keep the key down while you speak.".to_string()
                    });
                }
                Failure::Refused => {
                    return Ending::Failed(format!("{} was not allowed to use the microphone.", site.host()));
                }
                Failure::Blocked => {
                    return Ending::Failed(format!(
                        "The microphone is blocked for {}. Allow it in the site's permissions to dictate.",
                        site.host()
                    ));
                }
                Failure::Login => {
                    self.signed_out(&site.id);
                    self.lock().set_note(format!("{} needs you signed in", site.name));
                }
                Failure::Slow => {
                    // Its page goes on loading, in case the other one can't either.
                    waiting.push_back((site.clone(), tries));
                }
                Failure::PageLeft if tries < 2 => waiting.push_front((site.clone(), tries + 1)),
                Failure::WroteNothing => {
                    self.lock().set_note(format!("{} wrote nothing down", site.name));
                }
                Failure::Crashed if tries == 0 => {
                    self.remove_view(&site.id, sound);
                    waiting.push_front((site.clone(), 1));
                }
                // The computer may have woken up just now, and have no network yet.
                Failure::NotLoaded if started_at.elapsed() < WAIT_FOR_NETWORK => {
                    self.remove_view(&site.id, sound);
                    if failures
                        .iter()
                        .any(|(_, failure)| matches!(failure, Failure::NotLoaded))
                    {
                        std::thread::sleep(Duration::from_millis(700));
                    }
                    waiting.push_back((site.clone(), tries + 1));
                }
                Failure::NotLoaded
                | Failure::NoButton
                | Failure::DidNotListen
                | Failure::Crashed
                | Failure::PageLeft => {
                    self.remove_view(&site.id, sound);
                    // A new page does what the old one didn't, more often than not. Finding out takes longest where the
                    // button does nothing, so the other site goes first then.
                    if tries == 0 && started_at.elapsed() < TRY_AGAIN_WITHIN {
                        if failure == Failure::DidNotListen {
                            waiting.push_back((site.clone(), 1));
                        } else {
                            waiting.push_front((site.clone(), 1));
                        }
                    } else {
                        self.lock().set_note(format!("{} is not available", site.name));
                    }
                }
            }
            failures.push((site, failure));
        }

        let spoke = {
            let inner = self.lock();
            wrote_a_part |= !inner.text.is_empty();
            inner.hears
        };
        if wrote_a_part {
            return Ending::Failed("Only a part of what you said was written down.".to_string());
        }
        if let Some((site, _)) = failures
            .iter()
            .find(|(_, failure)| matches!(failure, Failure::WroteNothing))
        {
            return Ending::Failed(format!(
                "{} heard you, but wrote nothing down. Dictate again.",
                site.name
            ));
        }
        if let Some((site, _)) = failures.iter().find(|(_, failure)| matches!(failure, Failure::Login)) {
            let mut inner = self.lock();
            inner.remembered.signed_out.clear();
            inner.remembered.save();
            drop(inner);
            return Ending::Login(site.clone());
        }
        let mut message = if failures
            .iter()
            .all(|(_, failure)| matches!(failure, Failure::NotLoaded | Failure::Slow))
        {
            "Gemini and ChatGPT could not be loaded. Check the connection and dictate again.".to_string()
        } else {
            "Neither Gemini nor ChatGPT began to listen. Dictate again, or open one of them in a tab to see why."
                .to_string()
        };
        if spoke {
            message.push_str(" What you said was not written down.");
        }
        Ending::Failed(message)
    }

    /// One dictation on one page, from the first word to the last.
    fn dictate_on(
        self: &Arc<Self>,
        view: &DictationView,
        run: u64,
        sound: &mut Sound,
        other_site: Option<&DictationSite>,
    ) -> Result<Ending, Failure> {
        {
            let mut inner = self.lock();
            if inner.run != run {
                return Ok(Ending::Written);
            }
            // From here the page's prompt shows in the window.
            inner.active_view_id = Some(view.view_id);
            inner.active_site = Some(view.site.clone());
            inner.told_to_stop = false;
        }
        let result = self
            .wait_ready(view, run, sound, other_site)
            .and_then(|()| self.press(view, run, sound, other_site))
            .and_then(|()| {
                loop {
                    self.listen(view, run, sound)?;
                    if let Some(ending) = self.finish(view, run, sound)? {
                        return Ok(ending);
                    }
                    self.log("the user goes on");
                }
            });
        if !self.is_current_run(run) {
            return Ok(Ending::Written);
        }
        if let Err(failure) = &result
            && !matches!(failure, Failure::NothingSaid(_))
        {
            if sound.heard_by.is_some() || self.back_to_backup(sound) {
                // The page that hears the user goes on.
                self.deactivate_view(view.view_id);
            } else if matches!(failure, Failure::Crashed | Failure::PageLeft) {
                self.lock().hearing_view_id = None;
            } else {
                self.let_go_of_lost_page(sound);
                self.lock().lost_pages += 1;
                sound.heard_by = Some(LostPage {
                    view: view.clone(),
                    is_removed: false,
                });
            }
            let mut inner = self.lock();
            if inner.run == run {
                inner.active_view_id = None;
            }
        }
        result
    }

    /// Waits until the site shows its microphone button. The browser listens meanwhile, as soon as there is a page to
    /// listen for.
    fn wait_ready(
        self: &Arc<Self>,
        view: &DictationView,
        run: u64,
        sound: &mut Sound,
        other_site: Option<&DictationSite>,
    ) -> Result<(), Failure> {
        let since = Instant::now();
        let mut woken_at: Option<Instant> = None;
        let mut login_since: Option<Instant> = None;
        let mut loaded_since: Option<Instant> = None;
        let mut copied_at = Instant::now();
        let mut refusals = 0;
        let mut keeps = false;
        let mut is_ready = false;
        let mut other_is_prepared = false;
        let mut last_seen = String::new();
        loop {
            if !self.is_current_run(run) {
                return Ok(());
            }
            if self.adapter.view_media_state(view.view_id).crashed {
                return Err(Failure::Crashed);
            }
            // A page that loads anew may be put to sleep again.
            if woken_at.is_none_or(|at| at.elapsed() > Duration::from_millis(1_000)) {
                self.adapter.set_dictation_view_active(view.view_id, true);
                woken_at = Some(Instant::now());
            }
            // A page that still loads may give way to another one, and that one hears nothing at first: as long as there is
            // a page that hears the user, it goes on until this one is ready.
            if !keeps && (is_ready || !self.lost_page_hears(sound, &mut copied_at)?) {
                keeps = self.keep_microphone(run, view, sound);
                if !self.is_current_run(run) {
                    return Ok(());
                }
                if !keeps && sound.is_empty() && !self.lock().is_speaking() {
                    // The page took with it the little that was said, and there won't be more.
                    return Err(Failure::NothingSaid(PageMicrophone::default()));
                }
            }

            let probe = self.probe(view);
            let state = probe
                .as_ref()
                .and_then(|v| v.get("state"))
                .and_then(|v| v.as_str())
                .unwrap_or("loading")
                .to_string();
            let microphone = PageMicrophone::from_json(probe.as_ref().and_then(|v| v.get("microphone")));
            if self.debug_enabled() {
                let seen = format!(
                    "{state} {}",
                    probe.as_ref().map(|v| v["mic"].to_string()).unwrap_or_default()
                );
                if seen != last_seen {
                    self.log(&format!("{} probe: {seen}", view.site.name));
                    last_seen = seen;
                }
            }
            if let Some(microphone) = &microphone {
                self.browser_hears(microphone);
            }
            if let Some(failure) = microphone.as_ref().and_then(|microphone| self.nothing_said(microphone)) {
                return Err(failure);
            }
            match &microphone {
                Some(microphone) if keeps && !microphone.kept => {
                    // The page went on to another one, and what it heard is gone with it.
                    keeps = false;
                    self.back_to_backup(sound);
                    continue;
                }
                Some(microphone) if microphone.failed => keeps = false,
                Some(microphone)
                    if keeps && state != "ready" && microphone.voice && copied_at.elapsed() > COPY_WHILE_LOADING =>
                {
                    copied_at = Instant::now();
                    self.copy_sound(view, sound);
                }
                _ => {}
            }

            if state == "ready" && !is_ready && !keeps && sound.heard_by.is_some() {
                is_ready = true;
                continue;
            }
            is_ready = state == "ready";
            match state.as_str() {
                "failed" => return Err(Failure::NotLoaded),
                "ready" => {
                    self.remember_home(view, probe.as_ref());
                    if self.adapter.view_media_state(view.view_id).microphone_blocked {
                        return Err(Failure::Blocked);
                    }
                    // What was asked of a page in the moment it went on to this one is lost: it is asked again. Where
                    // the site has yet to ask the user, there is no microphone before it does.
                    refusals += u32::from(!keeps);
                    if keeps || refusals > if sound.is_empty() { 3 } else { 30 } {
                        return Ok(());
                    }
                }
                "login" => {
                    // A sign-in button can show before the rest of the page: it has to stay.
                    if login_since.get_or_insert_with(Instant::now).elapsed() >= LOGIN_SETTLE {
                        return Err(Failure::Login);
                    }
                }
                _ => login_since = None,
            }

            let is_loaded = probe
                .as_ref()
                .and_then(|v| v.get("loaded"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if is_loaded {
                if loaded_since.get_or_insert_with(Instant::now).elapsed() >= BUTTON_TIMEOUT {
                    return Err(Failure::NoButton);
                }
            } else {
                loaded_since = None;
            }
            if since.elapsed() >= READY_TIMEOUT {
                return Err(Failure::NotLoaded);
            }
            if let Some(other_site) = other_site {
                if !other_is_prepared && since.elapsed() >= PREPARE_OTHER_AFTER {
                    other_is_prepared = true;
                    self.prepare(other_site.clone(), run);
                }
                if since.elapsed() >= SLOW_AFTER && self.lock().prepared.contains(&other_site.id) {
                    return Err(Failure::Slow);
                }
            }
            std::thread::sleep(POLL);
        }
    }

    /// Loads the page of the other site while the first one takes its time.
    fn prepare(self: &Arc<Self>, site: DictationSite, run: u64) {
        self.log(&format!("{}: prepared, in case it is needed", site.name));
        let this = Arc::clone(self);
        std::thread::spawn(move || {
            let Some(view) = this.ensure_view(&site) else {
                return;
            };
            let deadline = Instant::now() + READY_TIMEOUT;
            while this.is_current_run(run) && Instant::now() < deadline {
                let probe = this.probe(&view);
                if probe.as_ref().and_then(|v| v.get("state")).and_then(|v| v.as_str()) == Some("ready") {
                    this.remember_home(&view, probe.as_ref());
                    this.lock().prepared.insert(site.id.clone());
                    return;
                }
                std::thread::sleep(Duration::from_millis(300));
            }
        });
    }

    /// Lets the browser listen for the page, and gives it what another page heard. Returns whether it does.
    fn keep_microphone(&self, run: u64, view: &DictationView, sound: &mut Sound) -> bool {
        if !self.is_current_run(run) {
            return false;
        }
        // NB: Only the empty page has no site.
        let backs_up = sound
            .heard_by
            .as_ref()
            .filter(|page| page.view.site.id.is_empty() && !self.is_settled(view))
            .map(|page| page.view.view_id);
        let (mut state, was_speaking) = loop {
            if !self.is_current_run(run) {
                return false;
            }
            let mut state = self.microphone(view.view_id, "state", "");
            let (was_speaking, presses) = {
                let mut inner = self.lock();
                if inner.run != run {
                    return false;
                }
                let has_it_all = state.as_ref().is_some_and(|state| {
                    state.kept
                        && !state.failed
                        && (state.opens || !inner.is_speaking())
                        && state.heard + Duration::from_millis(50) >= sound.length()
                });
                if sound.heard_by.is_none() {
                    if has_it_all {
                        return true;
                    }
                    // The page took with it what it heard of that, and this one hears it all as one.
                    inner.join_next();
                }
                (inner.is_speaking(), inner.presses)
            };
            if was_speaking {
                if !self.is_current_run(run) {
                    return false;
                }
                state = self.microphone(view.view_id, "keep", "");
                // Until this page hears the user, the one before does.
                let since = Instant::now();
                while self.is_current_run(run)
                    && sound.heard_by.is_some()
                    && state
                        .as_ref()
                        .is_some_and(|state| state.kept && !state.failed && state.began_at.is_none())
                    && since.elapsed() < Duration::from_millis(1_000)
                {
                    std::thread::sleep(Duration::from_millis(20));
                    state = self.microphone(view.view_id, "state", "");
                }
                if !self.is_current_run(run) {
                    self.post_microphone(view.view_id, "let_go", "");
                    return false;
                }
                if state.is_none() && sound.heard_by.is_some() {
                    // The page is on its way to another one, and that one starts anew.
                    return false;
                }
            }
            self.copy_from_lost_page(sound, state.as_ref().and_then(|state| state.began_at));
            {
                let mut inner = self.lock();
                if inner.run != run {
                    drop(inner);
                    self.post_microphone(view.view_id, "let_go", "");
                    return false;
                }
                if sound.heard_by.is_some() && inner.presses != presses {
                    // The user pressed the key again, and told the page before.
                    continue;
                }
                // Whoever presses the key from here on, or lets go of it, tells this page.
                inner.hearing_view_id = Some(view.view_id);
                inner.backup_view_id = backs_up.or(inner.backup_view_id);
            }
            if !sound.is_empty() {
                if !self.is_current_run(run) {
                    self.post_microphone(view.view_id, "let_go", "");
                    return false;
                }
                let argument = format!("{} {}", sound.until, sound.base64);
                state = self.microphone(view.view_id, "give", &argument);
            }
            break (state, was_speaking);
        };
        if !self.is_current_run(run) {
            self.post_microphone(view.view_id, "let_go", "");
            return false;
        }
        // The page may have gone on to another one in between, which was only given what was said until now.
        let is_new = state
            .as_ref()
            .is_none_or(|state| was_speaking && state.kept && !state.failed && !state.opens);
        if is_new && sound.heard_by.is_some() {
            self.lost_page_goes_on(sound);
            return false;
        }
        if backs_up.is_some() {
            sound.backup = sound.heard_by.take();
        } else {
            self.let_go_of_lost_page(sound);
        }
        if is_new && state.is_some() {
            if !self.is_current_run(run) {
                self.post_microphone(view.view_id, "let_go", "");
                return false;
            }
            state = self.microphone(view.view_id, "keep", "");
        }
        if !self.is_current_run(run) {
            self.post_microphone(view.view_id, "let_go", "");
            return false;
        }
        if !state.as_ref().is_some_and(|state| state.kept) {
            // The site has yet to ask the user for the microphone.
            let mut inner = self.lock();
            if inner.run == run {
                inner.hearing_view_id = None;
            }
        }
        let Some(mut state) = state else {
            return false;
        };
        // NB: Asked after the page is known to hear: whoever lets go of the key from here on tells this page.
        if state.kept && !self.lock().is_speaking() {
            if !self.is_current_run(run) {
                self.post_microphone(view.view_id, "let_go", "");
                return false;
            }
            let room = if was_speaking { AFTER_RELEASE.as_millis() } else { 0 };
            if let Some(closing) = self.microphone(view.view_id, "close", &room.to_string()) {
                state = closing;
            }
        }
        // The user is told to speak as soon as the microphone is there, which it is in a moment.
        let since = Instant::now();
        while self.is_current_run(run)
            && state.kept
            && !state.failed
            && !self.lock().hears
            && !self.browser_hears(&state)
            && since.elapsed() < Duration::from_millis(150)
        {
            std::thread::sleep(Duration::from_millis(8));
            state = self.microphone(view.view_id, "state", "").unwrap_or_default();
        }
        if !self.is_current_run(run) {
            self.post_microphone(view.view_id, "let_go", "");
            return false;
        }
        state.kept
    }

    /// Tells the user to speak once the browser hears them. Returns whether it does.
    fn browser_hears(&self, microphone: &PageMicrophone) -> bool {
        if !microphone.kept || microphone.heard.is_zero() {
            return false;
        }
        let since = {
            let mut inner = self.lock();
            if inner.hears || inner.phase == DictationPhase::Idle {
                return inner.hears;
            }
            inner.hears = true;
            inner.started_at.map(|at| at.elapsed().saturating_sub(microphone.heard))
        };
        self.log(&format!(
            "the browser listens since {} ms after the key",
            since.unwrap_or_default().as_millis()
        ));
        self.publish();
        true
    }

    /// Whether there is a page that lost the dictation and still hears the user. What it heard is copied meanwhile, as it
    /// may go too.
    fn lost_page_hears(&self, sound: &mut Sound, copied_at: &mut Instant) -> Result<bool, Failure> {
        let Some(page) = &sound.heard_by else {
            return Ok(false);
        };
        if copied_at.elapsed() < COPY_WHILE_LOADING {
            return Ok(true);
        }
        *copied_at = Instant::now();
        let view = page.view.clone();
        self.copy_sound(&view, sound);
        let Some(state) = self.microphone(view.view_id, "state", "") else {
            return Ok(true);
        };
        self.browser_hears(&state);
        if let Some(failure) = self.nothing_said(&state) {
            return Err(failure);
        }
        Ok(state.kept && !state.failed)
    }

    /// Without a page of the site that could hear the user from the first word on, an empty one does until there is.
    fn hear_before_page(self: &Arc<Self>, run: u64, site: &DictationSite, sound: &mut Sound) {
        if !self.is_current_run(run) {
            return;
        }
        let view = self.lock().views.get(&site.id).cloned();
        let has_page = view.is_some_and(|view| {
            let media = self.adapter.view_media_state(view.view_id);
            !media.crashed && !self.page_loads(&view) && view.site.url == site.url && at_home(&view, &media.url)
        });
        if has_page || sound.heard_by.is_some() || !self.lock().is_speaking() {
            return;
        }
        // Without the user's permission for a site, the browser hears nothing before the site asks for it.
        let allowed = std::iter::once(site.clone())
            .chain(DICTATION_SITES.iter().map(|id| self.site_of(id)))
            .find(|site| {
                self.core.site_permission_of(&site.url, SitePermissionKind::Microphone) == PermissionState::Allow
            });
        let Some(view_id) = allowed.and_then(|site| self.adapter.create_listening_view(&site.url)) else {
            return;
        };
        if !self.is_current_run(run) {
            self.adapter.destroy_auxiliary_view(view_id);
            return;
        }
        sound.heard_by = Some(LostPage {
            view: DictationView {
                site: DictationSite {
                    id: String::new(),
                    name: "Zendia".to_string(),
                    url: "about:blank".to_string(),
                },
                view_id,
                home: None,
            },
            is_removed: true,
        });
        {
            let mut inner = self.lock();
            if inner.run != run {
                drop(inner);
                self.let_go_of_lost_page(sound);
                return;
            }
            inner.lost_pages += 1;
            inner.hearing_view_id = Some(view_id);
        }
        // The site's page loads in the meantime.
        let this = Arc::clone(self);
        let site = site.clone();
        std::thread::spawn(move || {
            if !this.is_current_run(run) {
                return;
            }
            if let Some(view) = this.ensure_view(&site)
                && !this.is_current_run(run)
            {
                this.deactivate_view(view.view_id);
            }
        });
        // The process of a page may have to start first, and has no answer until then.
        let since = Instant::now();
        let mut state = self.microphone(view_id, "state", "");
        while state.is_none()
            && self.is_current_run(run)
            && self.lock().is_speaking()
            && since.elapsed() < FIRST_PAGE_HEARS_BY
        {
            state = self.microphone(view_id, "state", "");
        }
        if !self.is_current_run(run) {
            self.let_go_of_lost_page(sound);
            return;
        }
        let mut state = state.unwrap_or_default();
        // NB: Asked after the page is known to hear: whoever lets go of the key from here on tells this page.
        if !self.lock().is_speaking() {
            self.post_microphone(view_id, "close", &AFTER_RELEASE.as_millis().to_string());
        }
        let since = Instant::now();
        while self.is_current_run(run)
            && state.kept
            && !state.failed
            && !self.browser_hears(&state)
            && since.elapsed() < Duration::from_millis(1_000)
        {
            std::thread::sleep(Duration::from_millis(8));
            state = self.microphone(view_id, "state", "").unwrap_or_default();
        }
        if !self.is_current_run(run) || !state.kept || state.failed {
            if self.is_current_run(run) {
                self.log(&format!("the browser can't listen by itself: {state:?}"));
            }
            self.let_go_of_lost_page(sound);
        }
    }

    /// Copies all that the page before heard, until the next one began to hear the user. It goes on hearing them.
    fn copy_from_lost_page(&self, sound: &mut Sound, next_began_at: Option<i64>) {
        let Some(page) = &sound.heard_by else {
            return;
        };
        let view = page.view.clone();
        // The last word is still on its way when the key is let go of.
        let done_at = {
            let inner = self.lock();
            if inner.is_speaking() {
                None
            } else {
                inner.next.map_or(inner.released_at, |next| next.released_at)
            }
        };
        if let Some(done_at) = done_at {
            let all_heard = AFTER_RELEASE + Duration::from_millis(100);
            std::thread::sleep(all_heard.saturating_sub(done_at.elapsed()));
        }
        if let Some(state) = self.microphone(view.view_id, "state", "")
            && state.kept
        {
            // What the site did not read before it stopped by itself comes with what follows.
            sound.shorten_to(sound.before_page() + state.heard);
        }
        self.copy_sound(&view, sound);
        let goes_on = self.lock().join_next();
        if goes_on {
            let _ = self.microphone(view.view_id, "advance", "");
            sound.blocks_before_page = sound.blocks();
            self.copy_sound(&view, sound);
        }
        // What was caught at one moment gets to the pages at different ones. This page has to have it all until the next
        // one began, or a piece of a word is missing in between.
        let since = Instant::now();
        while next_began_at.is_some_and(|began_at| sound.until < began_at)
            && since.elapsed() < Duration::from_millis(300)
        {
            std::thread::sleep(Duration::from_millis(10));
            self.copy_sound(&view, sound);
        }
    }

    /// The next page can't hear the user after all: the one before does until there is one that can.
    fn lost_page_goes_on(&self, sound: &Sound) {
        let Some(page) = &sound.heard_by else {
            return;
        };
        let view_id = page.view.view_id;
        let is_speaking = {
            let mut inner = self.lock();
            inner.hearing_view_id = Some(view_id);
            inner.backup_view_id = None;
            inner.is_speaking()
        };
        // What the user did in between, it does not know.
        if is_speaking {
            self.post_microphone(view_id, "keep", "");
        } else {
            self.post_microphone(view_id, "close", &AFTER_RELEASE.as_millis().to_string());
        }
    }

    fn let_go_of_lost_page(&self, sound: &mut Sound) {
        if let Some(page) = sound.heard_by.take() {
            sound.blocks_before_page = 0;
            self.let_go_of(page);
        }
    }

    /// The site's page is there to stay, or is done.
    fn let_go_of_backup(&self, sound: &mut Sound) {
        if let Some(page) = sound.backup.take() {
            self.lock().backup_view_id = None;
            self.let_go_of(page);
        }
    }

    /// The site's page is gone or no good, and what it heard with it. Returns whether there is a page that heard it all as
    /// well: it hears the user from here on, until the next page of a site does.
    fn back_to_backup(&self, sound: &mut Sound) -> bool {
        let Some(page) = sound.backup.take() else {
            return false;
        };
        self.log("the page that heard it all takes over again");
        *sound = Sound {
            heard_by: Some(page),
            ..Sound::default()
        };
        self.lost_page_goes_on(sound);
        true
    }

    /// Whether a page has been there long enough not to load itself anew.
    fn is_settled(&self, view: &DictationView) -> bool {
        !self.page_loads(view)
            && age(self.lock().loaded_at.get(&view.site.id).copied()).is_none_or(|age| age > SETTLED_AFTER)
    }

    fn let_go_of(&self, page: LostPage) {
        if page.is_removed {
            self.adapter.destroy_auxiliary_view(page.view.view_id);
        } else {
            self.cancel_page(&page.view);
            self.clear_page(&page.view);
            self.deactivate_view(page.view.view_id);
        }
        let mut inner = self.lock();
        inner.lost_pages = inner.lost_pages.saturating_sub(1);
        if inner.hearing_view_id == Some(page.view.view_id) {
            inner.hearing_view_id = None;
        }
    }

    /// The site gets a new page the next time. This one goes once nothing listens for it any more.
    fn remove_view(&self, site_id: &str, sound: &mut Sound) {
        let view_id = self.lock().views.get(site_id).map(|view| view.view_id);
        if let Some(page) = &mut sound.heard_by
            && Some(page.view.view_id) == view_id
        {
            page.is_removed = true;
            self.lock().views.remove(site_id);
        } else {
            self.destroy_view(site_id);
        }
    }

    /// Presses the site's microphone button until the site listens.
    fn press(
        self: &Arc<Self>,
        view: &DictationView,
        run: u64,
        sound: &mut Sound,
        other_site: Option<&DictationSite>,
    ) -> Result<(), Failure> {
        let mut presses = 0;
        let mut failed_queries = 0;
        // The site stopped listening by itself before the user went on: it has to hear a voice first.
        while self.is_current_run(run) {
            let microphone = self.microphone(view.view_id, "state", "");
            if let Some(failure) = microphone.as_ref().and_then(|microphone| self.nothing_said(microphone)) {
                return Err(failure);
            }
            match microphone {
                Some(microphone) if self.lock().goes_on && microphone.kept && !microphone.voice => {
                    std::thread::sleep(POLL);
                }
                _ => break,
            }
        }
        while self.is_current_run(run) {
            if self.adapter.view_media_state(view.view_id).crashed {
                return Err(Failure::Crashed);
            }
            let other_is_ready = other_site.is_some_and(|site| self.lock().prepared.contains(&site.id));
            if presses >= MOST_PRESSES || presses + 1 == MOST_PRESSES && other_is_ready {
                return Err(Failure::DidNotListen);
            }
            self.adapter.set_dictation_view_active(view.view_id, true);
            let started = self.query_dictation(
                view.view_id,
                AutomationRequest::DictationStart {
                    site: view.site.id.clone(),
                    by_script: presses + 1 == MOST_PRESSES,
                },
            );
            match &started {
                Ok(data) if data.get("ok").and_then(|v| v.as_bool()).unwrap_or(false) => {
                    self.log(&format!("{} pressed: {data}", view.site.name));
                    self.click_if_requested(view.view_id, data);
                    presses += 1;
                    failed_queries = 0;
                }
                _ => {
                    // The page draws the button anew, or loads anew: it is there again in a moment, or not at all.
                    self.log(&format!("{}: no button to press ({started:?})", view.site.name));
                    failed_queries += 1;
                    if failed_queries > 20 {
                        return Err(Failure::NoButton);
                    }
                    std::thread::sleep(Duration::from_millis(150));
                    continue;
                }
            }
            match self.wait_for_microphone(view, run, sound)? {
                AfterPress::Wait => return Ok(()),
                AfterPress::PressAgain => {
                    self.log(&format!("{}: the press did nothing", view.site.name));
                    if presses == 1
                        && let Some(other_site) = other_site
                    {
                        self.prepare(other_site.clone(), run);
                    }
                }
                AfterPress::GiveUp => return Err(Failure::DidNotListen),
            }
        }
        Ok(())
    }

    /// Waits until the site listens, which is `AfterPress::Wait`, or until it is clear that this press won't do it.
    fn wait_for_microphone(&self, view: &DictationView, run: u64, sound: &mut Sound) -> Result<AfterPress, Failure> {
        let since = Instant::now();
        let mut copied_at: Option<Instant> = None;
        let was_kept = self.lock().hearing_view_id == Some(view.view_id);
        let mut prompted = false;
        let mut prompt_gone: Option<Instant> = None;
        let mut unanswered_since: Option<Instant> = None;
        while self.is_current_run(run) {
            let media = self.adapter.view_media_state(view.view_id);
            if media.crashed {
                return Err(Failure::Crashed);
            }
            let check = self.check(view);
            let microphone = check.as_ref().and_then(|check| check.microphone.clone());
            if let Some(microphone) = &microphone {
                if was_kept && !microphone.kept && microphone.tracks == 0 {
                    return Err(Failure::PageLeft);
                }
                self.browser_hears(microphone);
                if microphone.voice && copied_at.is_none_or(|at| at.elapsed() > COPY_WHILE_LOADING) {
                    copied_at = Some(Instant::now());
                    self.copy_sound(view, sound);
                }
            }
            let listens = match &microphone {
                Some(microphone) => microphone.tracks > 0,
                None => check.is_some() && media.is_capturing_audio,
            };
            if listens {
                self.log(&format!("{} listens", view.site.name));
                self.lock().prompting = false;
                return Ok(AfterPress::Wait);
            }
            if let Some(failure) = microphone.and_then(|microphone| self.nothing_said(&microphone)) {
                self.cancel_page(view);
                return Err(failure);
            }

            if self.adapter.has_microphone_prompt_for_view(view.view_id) {
                if !prompted {
                    self.log(&format!("{} asks for the microphone", view.site.name));
                    self.lock().prompting = true;
                    self.publish();
                }
                prompted = true;
                prompt_gone = None;
            } else if prompted {
                if media.microphone_blocked || media.microphone_refused {
                    return Err(Failure::Refused);
                }
                // A site doesn't wait for the answer forever. Asked again, it gets the microphone without a question.
                if prompt_gone.get_or_insert_with(Instant::now).elapsed() > MICROPHONE_AFTER_ANSWER {
                    self.log(&format!("{} no longer waits for the microphone", view.site.name));
                    self.lock().prompting = false;
                    self.publish();
                    return Ok(AfterPress::PressAgain);
                }
            } else if let Some(check) = &check {
                unanswered_since = None;
                if check.login {
                    return Err(Failure::Login);
                }
                let after = after_press(check, since.elapsed());
                if after != AfterPress::Wait {
                    return Ok(after);
                }
            } else if unanswered_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(1_500) {
                return Ok(AfterPress::PressAgain);
            }
            std::thread::sleep(POLL);
        }
        Ok(AfterPress::Wait)
    }

    /// The site listens until the user is done, or until it stops by itself.
    fn listen(self: &Arc<Self>, view: &DictationView, run: u64, sound: &mut Sound) -> Result<(), Failure> {
        let since = Instant::now();
        let mut copied_at = Instant::now();
        let mut was_kept = self.lock().hearing_view_id == Some(view.view_id);
        {
            let mut inner = self.lock();
            if inner.run != run {
                return Ok(());
            }
            inner.site_listens = true;
            inner.remembered.signed_out.remove(&view.site.id);
        }
        self.publish();
        let mut let_go_since: Option<Instant> = None;
        while self.is_current_run(run) {
            if self.lock().released_at.is_some() || self.adapter.view_media_state(view.view_id).crashed {
                return Ok(());
            }
            if sound.backup.is_some() && self.is_settled(view) {
                self.let_go_of_backup(sound);
            }
            if let Some(check) = self.check(view) {
                if let Some(microphone) = &check.microphone {
                    if was_kept && !microphone.kept && microphone.tracks == 0 {
                        return Err(Failure::PageLeft);
                    }
                    was_kept |= microphone.kept;
                    self.browser_hears(microphone);
                    self.lock().voice_went_to_site(microphone.voice_left);
                    if microphone.voice && microphone.voice_left.is_none() && since.elapsed() > READS_BY {
                        return Err(Failure::DidNotListen);
                    }
                    if microphone.voice && copied_at.elapsed() > COPY_WHILE_SPEAKING {
                        copied_at = Instant::now();
                        self.copy_sound(view, sound);
                    }
                }
                let listens = match &check.microphone {
                    Some(microphone) => microphone.tracks > 0,
                    None => self.has_microphone(view.view_id),
                };
                if listens {
                    let_go_since = None;
                } else if let_go_since.get_or_insert_with(Instant::now).elapsed() > SITE_LET_GO_AFTER {
                    self.log(&format!("{} stopped listening by itself", view.site.name));
                    let microphone = check.microphone.unwrap_or_default();
                    let held = self.lock().held;
                    if held || microphone.unread_voice {
                        // The user still holds the key, and may go on after a pause, or has already done so.
                        self.let_go_of_backup(sound);
                        self.goes_on_after(view, run, &microphone);
                        return Ok(());
                    }
                    {
                        let mut inner = self.lock();
                        if inner.run != run || inner.released_at.is_some() {
                            return Ok(());
                        }
                        inner.released_at = Some(Instant::now());
                        inner.told_to_stop = true;
                    }
                    self.post_microphone(view.view_id, "close", "0");
                    self.publish();
                    return Ok(());
                }
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        Ok(())
    }

    /// The site stopped listening by itself. What it did not read is for the dictation after this one, and so is what
    /// the user says from now on.
    fn goes_on_after(&self, view: &DictationView, run: u64, microphone: &PageMicrophone) {
        // NB: The page's microphone goes on, so that nothing is lost between the two.
        let command = if microphone.kept { "split" } else { "keep_after_next" };
        let _ = self.microphone(view.view_id, command, "");
        let released_at = {
            let mut inner = self.lock();
            if inner.run != run || inner.next.is_some() {
                return;
            }
            let released_at = inner.released_at;
            inner.told_to_stop = true;
            inner.next = Some(NextDictation {
                held: inner.held,
                released_at,
            });
            inner.released_at = released_at.or_else(|| Some(Instant::now()));
            released_at
        };
        if let Some(released_at) = released_at {
            let room = AFTER_RELEASE.saturating_sub(released_at.elapsed());
            self.post_microphone(view.view_id, "close_after_next", &room.as_millis().to_string());
        }
        self.publish();
    }

    /// The user is done and said nothing. If they speak after all, that is another dictation.
    fn nothing_said(&self, microphone: &PageMicrophone) -> Option<Failure> {
        let mut inner = self.lock();
        if !microphone.nothing_was_said() || inner.released_at.is_none() || inner.next.is_some() {
            return None;
        }
        inner.told_to_stop = true;
        Some(Failure::NothingSaid(microphone.clone()))
    }

    fn speaks_after_silence(&self) -> bool {
        let inner = self.lock();
        inner.goes_on || inner.next.is_some()
    }

    /// The user is done: the site gets the rest of what was said, is told to stop, and writes it all down.
    ///
    /// Returns `None` if the user speaks on before the site was told to stop: then it goes on listening.
    fn finish(self: &Arc<Self>, view: &DictationView, run: u64, sound: &mut Sound) -> Result<Option<Ending>, Failure> {
        self.publish();
        let writes_along = view.site.id == "gemini";
        let Some(released_at) = self.lock().released_at else {
            // NB: Nothing is released in a dictation that was cancelled either.
            return Ok((!self.is_current_run(run)).then_some(Ending::Written));
        };
        let mut voice = true;

        // 1. All that was said goes to the site, at the pace of speech.
        let mut patience: Option<Duration> = None;
        let mut site_listens = true;
        let mut was_kept = self.lock().hearing_view_id == Some(view.view_id);
        let mut is_copied = false;
        let mut was_settled = false;
        let mut heard = Duration::ZERO;
        let feeding_since = Instant::now();
        while self.is_current_run(run) {
            if self.lock().released_at.is_none() {
                break;
            }
            if self.adapter.view_media_state(view.view_id).crashed {
                return Err(Failure::Crashed);
            }
            let Some(check) = self.check(view) else {
                if feeding_since.elapsed() > Duration::from_millis(3_000) {
                    break;
                }
                std::thread::sleep(POLL);
                continue;
            };
            let Some(microphone) = check.microphone else {
                // An engine that keeps no microphone: what is on its way still gets there.
                if released_at.elapsed() >= AFTER_RELEASE {
                    break;
                }
                std::thread::sleep(POLL);
                continue;
            };
            let has_text = !self.lock().text.is_empty();
            if !has_text && let Some(failure) = self.nothing_said(&microphone) {
                self.cancel_page(view);
                return Err(failure);
            }
            if was_kept && !microphone.kept {
                return Err(Failure::PageLeft);
            }
            was_kept = microphone.kept;
            if microphone.kept && !is_copied {
                // Once it has all of it, nothing that happens to the page can lose what was said.
                is_copied = self.copy_sound(view, sound) && microphone.closed;
            }
            heard = microphone.heard;
            self.lock().voice_went_to_site(microphone.voice_left);
            voice = !microphone.kept || microphone.voice;
            site_listens = microphone.tracks > 0;
            if !site_listens && microphone.unread_voice {
                self.log(&format!("{} stopped before it had it all", view.site.name));
                self.let_go_of_backup(sound);
                self.goes_on_after(view, run, &microphone);
            }
            if !site_listens || !microphone.kept {
                break;
            }
            let writing = writes_along.then(|| {
                let inner = self.lock();
                WritesAlong {
                    text_age: inner.text_at.map(|at| at.elapsed()),
                    takes: inner.takes(&view.site.id),
                }
            });
            if site_heard_everything(&microphone, writing) {
                self.log(&format!("{} has it all: {microphone:?}", view.site.name));
                was_settled = writing.is_some_and(|writing| writing.text_age.is_some());
                break;
            }
            if microphone.voice_left.is_none() && feeding_since.elapsed() > READS_BY {
                return Err(Failure::DidNotListen);
            }
            let limit = *patience.get_or_insert(microphone.behind + Duration::from_millis(7_000));
            if feeding_since.elapsed() > limit {
                self.log("the site does not take what was said");
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }

        // 2. The site is told to stop.
        {
            let mut inner = self.lock();
            if inner.run == run && inner.released_at.is_none() {
                return Ok(None);
            }
            inner.told_to_stop = true;
        }
        self.let_go_of_backup(sound);
        if site_listens && self.is_current_run(run) {
            self.press_stop(view);
        }
        let mut stopped_at = Instant::now();
        let mut stop_presses = 1;
        let mut site_has_microphone = site_listens;

        // 3. It writes down what it heard.
        let mut why = "cancelled";
        while self.is_current_run(run) {
            let now = Instant::now();
            let (text_has_last_words, owes_words) = {
                let inner = self.lock();
                let owed_until = inner
                    .voice_left_at
                    .map(|at| at + last_words_take(inner.takes(&view.site.id)));
                (
                    inner
                        .text_at
                        .is_some_and(|text_at| inner.voice_left_at.is_none_or(|voice_at| text_at > voice_at)),
                    writes_along && owed_until.is_some_and(|until| now < until),
                )
            };
            let has_it_all = text_has_last_words && !owes_words;
            if self.adapter.view_media_state(view.view_id).crashed {
                if !has_it_all {
                    return Err(Failure::Crashed);
                }
                why = "the page crashed";
                break;
            }
            let check = self.check(view);
            let is_kept = check
                .as_ref()
                .and_then(|check| check.microphone.as_ref())
                .map(|microphone| microphone.kept);
            if was_kept && is_kept == Some(false) {
                if !has_it_all {
                    return Err(Failure::PageLeft);
                }
                why = "the page went on to another one";
                break;
            }
            let has_microphone = check.as_ref().is_some_and(|check| match &check.microphone {
                Some(microphone) => microphone.tracks > 0,
                None => self.has_microphone(view.view_id),
            });
            if site_has_microphone && !has_microphone {
                self.log(&format!("{} let go of the microphone", view.site.name));
                site_has_microphone = false;
                stopped_at = now;
            }
            if let Some(check) = &check
                && has_microphone
            {
                let waited = now.duration_since(stopped_at);
                if !check.stop_hit && stop_presses < MOST_PRESSES && waited > Duration::from_millis(700) {
                    // The press got lost on its way.
                    self.press_stop(view);
                    stop_presses += 1;
                } else if waited > STOP_GRACE {
                    self.log(&format!("{} still has the microphone: taking it", view.site.name));
                    let _ = self.query_dictation(
                        view.view_id,
                        AutomationRequest::DictationMicrophone {
                            command: "end_tracks".to_string(),
                            value: String::new(),
                        },
                    );
                }
            }
            let writing = {
                let inner = self.lock();
                let text_at = inner.text_at.unwrap_or(stopped_at);
                Writing {
                    has_text: !inner.text.is_empty(),
                    text_has_last_words,
                    owes_words,
                    quiet_for: if has_microphone {
                        Duration::ZERO
                    } else {
                        now.saturating_duration_since(text_at.max(stopped_at))
                    },
                    at_rest: check.as_ref().is_some_and(|check| check.at_rest),
                    voice,
                    was_settled,
                    heard,
                    since_stop: now.duration_since(stopped_at),
                }
            };
            if let Some(reason) = done_writing(&writing) {
                why = reason;
                break;
            }
            std::thread::sleep(POLL);
        }
        if !self.is_current_run(run) {
            return Ok(Some(Ending::Written));
        }

        // Flush any trailing debounced text before clearing the site's box so nothing heard at the end is dropped.
        // Also ingest the synchronously returned final text directly so we never lose it to an async IPC race.
        if let Ok(data) = self.query_dictation(
            view.view_id,
            AutomationRequest::DictationFinish {
                site: view.site.id.clone(),
            },
        ) && let Some(final_text) = data.get("text").and_then(|v| v.as_str())
            && !final_text.is_empty()
        {
            self.receive_text(view.view_id, final_text);
        }
        // Brief yield so any unsolicited DictationText event posted just before DictationFinish lands on receive_text.
        std::thread::sleep(Duration::from_millis(30));

        let (characters, speaks_on) = {
            let mut inner = self.lock();
            if let Some(takes) = inner.takes(&view.site.id) {
                inner.takes.insert(view.site.id.clone(), takes);
            }
            if !inner.text.is_empty() {
                inner.last_view = Some(view.site.id.clone());
                inner.remembered.used_at = Some(SystemTime::now());
                inner.remembered.save();
            }
            (inner.text.chars().count(), inner.next.is_some())
        };
        self.log(&format!(
            "finished {} ms after the user: {why}; {characters} characters",
            released_at.elapsed().as_millis()
        ));
        if characters > 0 {
            return Ok(Some(Ending::Written));
        }
        if why == NOTHING_WRITTEN && !sound.is_empty() {
            return Err(Failure::WroteNothing);
        }
        if speaks_on {
            return Ok(Some(Ending::Written));
        }
        Ok(Some(Ending::Failed(format!(
            "{} heard you, but wrote nothing down. Dictate again.",
            view.site.name
        ))))
    }

    fn press_stop(&self, view: &DictationView) {
        match self.query_dictation(
            view.view_id,
            AutomationRequest::DictationStop {
                site: view.site.id.clone(),
            },
        ) {
            Ok(data) => {
                self.click_if_requested(view.view_id, &data);
                self.log(&format!("stop: {data}"));
            }
            Err(error) => self.log(&format!("stop: no answer from the page: {error}")),
        }
    }

    /// Puts the page back to what it was before the dictation, and to sleep. The next dictation waits for this.
    fn leave_page(&self, view: &DictationView) {
        self.clear_page(view);
        self.adapter.dismiss_permission_prompts_for_view(view.view_id);
        self.lock().clearing = false;
        self.deactivate_view(view.view_id);
        // One that began meanwhile wants the page awake.
        if self.lock().active_view_id == Some(view.view_id) {
            self.adapter.set_dictation_view_active(view.view_id, true);
        }
    }

    /// Empties the site's box and takes every microphone from the page.
    fn clear_page(&self, view: &DictationView) {
        let _ = self.query_dictation(view.view_id, AutomationRequest::DictationRevoke);
        let _ = self.query_dictation(
            view.view_id,
            AutomationRequest::DictationFinish {
                site: view.site.id.clone(),
            },
        );
    }

    /// The page dictation was done with last stays, ready for the next time. Any other only takes memory.
    fn destroy_spare_views(&self) {
        let spare: Vec<String> = {
            let mut inner = self.lock();
            inner.prepared.clear();
            let Some(last) = inner.last_view.clone() else {
                return;
            };
            if inner.phase != DictationPhase::Idle || !inner.views.contains_key(&last) {
                return;
            }
            inner.views.keys().filter(|id| **id != last).cloned().collect()
        };
        for id in spare {
            self.destroy_view(&id);
        }
    }

    fn deactivate_view(&self, view_id: u64) {
        let is_active = self.lock().active_view_id == Some(view_id);
        if is_active || self.debug_enabled() {
            return;
        }
        self.adapter.set_dictation_view_active(view_id, false);
    }

    // ---------------------------------------------------------------------------------------------------------------
    // Hidden view management & site resolution
    // ---------------------------------------------------------------------------------------------------------------

    /// Gemini first, and ChatGPT if that can't. A site the user is not signed in to comes last, and one that failed.
    fn sites_in_order(&self) -> Vec<DictationSite> {
        let last: Vec<String> = {
            let inner = self.lock();
            let failed = inner
                .failed_at
                .iter()
                .filter(|(_, at)| at.elapsed() < AVOID_FAILED_SITE);
            inner
                .remembered
                .signed_out
                .keys()
                .chain(failed.map(|(id, _)| id))
                .cloned()
                .collect()
        };
        let mut sites: Vec<DictationSite> = DICTATION_SITES.iter().map(|id| self.site_of(id)).collect();
        sites.sort_by_key(|site| last.contains(&site.id));
        sites
    }

    fn site_of(&self, id: &str) -> DictationSite {
        let model_site = self.core.model().chat_sites.iter().find(|s| s.id.0 == id).cloned();
        let builtin = builtin_chat_sites().into_iter().find(|s| s.id.0 == id);
        let chosen = model_site.or(builtin);
        if let Some(site) = chosen {
            let url = if site.id.0 == "gemini" && site.url.trim_end_matches('/') == "https://gemini.google.com" {
                "https://gemini.google.com/app".to_string()
            } else {
                site.url
            };
            DictationSite {
                id: site.id.0,
                name: site.name,
                url,
            }
        } else if id == "chatgpt" {
            DictationSite {
                id: "chatgpt".to_string(),
                name: "ChatGPT".to_string(),
                url: "https://chatgpt.com/".to_string(),
            }
        } else {
            DictationSite {
                id: "gemini".to_string(),
                name: "Gemini".to_string(),
                url: "https://gemini.google.com/app".to_string(),
            }
        }
    }

    fn ensure_view(&self, site: &DictationSite) -> Option<DictationView> {
        // Serialize concurrent callers (e.g. warmUp + start) for the same site so both reuse the one view.
        loop {
            let mut inner = self.lock();
            if !inner.making.contains(&site.id) {
                inner.making.insert(site.id.clone());
                break;
            }
            drop(inner);
            std::thread::sleep(Duration::from_millis(40));
        }

        let existing = {
            let inner = self.lock();
            inner.views.get(&site.id).cloned()
        };

        let result = if let Some(view) = existing {
            let media = self.adapter.view_media_state(view.view_id);
            if media.crashed || view.site.url != site.url || !self.adapter.has_view(view.view_id) {
                self.log(&format!("{}: view changed or crashed, creating a new page", site.name));
                self.destroy_view(&site.id);
                self.create_view(site)
            } else if self.page_loads(&view) {
                self.log(&format!("{}: still loading, as it is", site.name));
                Some(view)
            } else if at_home(&view, &media.url) {
                self.log(&format!("{}: kept page, as it is ({})", site.name, media.url));
                Some(view)
            } else {
                self.log(&format!(
                    "{}: the page moved to {}, loading it again",
                    site.name, media.url
                ));
                self.destroy_view(&site.id);
                self.create_view(site)
            }
        } else {
            self.create_view(site)
        };

        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .making
            .remove(&site.id);
        result
    }

    fn create_view(&self, site: &DictationSite) -> Option<DictationView> {
        let view_id = self.adapter.create_dictation_view(&site.url)?;
        let view = DictationView {
            site: site.clone(),
            view_id,
            home: None,
        };
        self.log(&format!("{}: loading {} (view {})", site.name, site.url, view_id));
        let mut inner = self.lock();
        inner.views.insert(site.id.clone(), view.clone());
        inner.loaded_at.insert(site.id.clone(), SystemTime::now());
        Some(view)
    }

    fn destroy_view(&self, site_id: &str) {
        let removed = {
            let mut inner = self.lock();
            let view = inner.views.remove(site_id);
            if let Some(ref v) = view
                && inner.active_view_id == Some(v.view_id)
            {
                inner.active_view_id = None;
            }
            view
        };
        if let Some(view) = removed {
            self.adapter.destroy_auxiliary_view(view.view_id);
        }
    }

    // ---------------------------------------------------------------------------------------------------------------
    // Automation World & microphone helpers
    // ---------------------------------------------------------------------------------------------------------------

    fn query_dictation(&self, view_id: u64, request: AutomationRequest) -> Result<serde_json::Value, String> {
        self.query_dictation_within(view_id, request, QUERY_TIMEOUT)
    }

    fn query_dictation_within(
        &self,
        view_id: u64,
        request: AutomationRequest,
        timeout: Duration,
    ) -> Result<serde_json::Value, String> {
        match self.adapter.eval_automation_view_sync(view_id, request, timeout)? {
            AutomationResponse::DictationResult { data } => Ok(data),
            AutomationResponse::Message { text } => Err(text),
            other => Err(format!("unexpected dictation response: {other:?}")),
        }
    }

    fn probe(&self, view: &DictationView) -> Option<serde_json::Value> {
        let request = AutomationRequest::DictationProbe {
            site: view.site.id.clone(),
        };
        self.query_dictation_within(view.view_id, request, POLL_QUERY_TIMEOUT)
            .ok()
    }

    fn check(&self, view: &DictationView) -> Option<PageCheck> {
        let request = AutomationRequest::DictationCheckLogin {
            site: view.site.id.clone(),
        };
        self.query_dictation_within(view.view_id, request, POLL_QUERY_TIMEOUT)
            .ok()
            .map(|data| PageCheck::from_json(&data))
    }

    fn microphone(&self, view_id: u64, command: &str, value: &str) -> Option<PageMicrophone> {
        let request = AutomationRequest::DictationMicrophone {
            command: command.to_string(),
            value: value.to_string(),
        };
        let data = self.query_dictation_within(view_id, request, POLL_QUERY_TIMEOUT).ok()?;
        PageMicrophone::from_json(Some(&data))
    }

    fn post_microphone(&self, view_id: u64, command: &str, value: &str) {
        self.adapter.post_automation_request(
            view_id,
            AutomationRequest::DictationMicrophone {
                command: command.to_string(),
                value: value.to_string(),
            },
        );
    }

    /// Adds what the page heard since the last copy.
    fn copy_sound(&self, view: &DictationView, sound: &mut Sound) -> bool {
        let request = AutomationRequest::DictationMicrophone {
            command: "take".to_string(),
            value: sound.blocks().saturating_sub(sound.blocks_before_page).to_string(),
        };
        let Ok(data) = self.query_dictation_within(view.view_id, request, POLL_QUERY_TIMEOUT) else {
            return false;
        };
        let Some((until, more)) = data.get("sound").and_then(|v| v.as_str()?.split_once(' ')) else {
            return false;
        };
        if !more.is_empty() {
            sound.append(more);
            sound.until = until.parse().unwrap_or(0);
        }
        true
    }

    fn remember_home(&self, view: &DictationView, probe: Option<&serde_json::Value>) {
        let url = probe
            .and_then(|probe| probe.get("url"))
            .and_then(|v| v.as_str())
            .filter(|url| !url.is_empty())
            .map_or_else(|| self.adapter.view_media_state(view.view_id).url, ToOwned::to_owned);
        if let Some(stored) = self.lock().views.get_mut(&view.site.id)
            && stored.view_id == view.view_id
            && !url.is_empty()
        {
            stored.home = Some(url);
        }
    }

    fn click_if_requested(&self, view_id: u64, data: &serde_json::Value) {
        if let (Some(x), Some(y)) = (
            data.get("click_x").and_then(|v| v.as_f64()),
            data.get("click_y").and_then(|v| v.as_f64()),
        ) {
            self.adapter.click_auxiliary_view_at(view_id, x, y);
        }
    }

    fn cancel_page(&self, view: &DictationView) {
        let live = self
            .check(view)
            .and_then(|check| check.microphone)
            .map_or_else(|| self.has_microphone(view.view_id), |microphone| microphone.tracks > 0);
        if let Ok(data) = self.query_dictation(
            view.view_id,
            AutomationRequest::DictationCancel {
                site: view.site.id.clone(),
                live,
            },
        ) {
            self.click_if_requested(view.view_id, &data);
        }
    }

    fn has_microphone(&self, view_id: u64) -> bool {
        self.adapter.view_media_state(view_id).is_capturing_audio
    }

    fn is_current_run(&self, run: u64) -> bool {
        self.lock().run == run
    }

    /// Tells the UI where the dictation is, if that is news.
    fn publish(&self) {
        let mut inner = self.lock();
        if inner.phase == DictationPhase::Idle {
            return;
        }
        let (phase, message) = inner.step();
        self.emit_locked(&mut inner, phase, message, false);
    }

    /// NB: Sent under the lock, so that the UI hears of one step after the other.
    fn emit_locked(&self, inner: &mut DictationInner, phase: DictationPhase, message: String, warning: bool) {
        inner.phase = phase;
        let snapshot = DictationStatusSnapshot {
            phase,
            site_id: inner.active_site.as_ref().map(|s| s.id.clone()),
            site_name: inner.active_site.as_ref().map(|s| s.name.clone()),
            message,
            warning,
            prompting: inner.prompting,
            active_view_id: inner.active_view_id,
            debug_views: self.build_debug_views_locked(inner),
        };
        let shown = if snapshot.message.is_empty() {
            "-"
        } else {
            &snapshot.message
        };
        self.log(&format!("{}: {shown}", phase.as_str()));
        let _ = self.ui_tx.send_blocking(DictationUiEvent::State(snapshot));
    }

    fn publish_debug_snapshot(&self) {
        if !self.debug_enabled() {
            return;
        }
        let snapshot = {
            let inner = self.lock();
            let debug_views = self.build_debug_views_locked(&inner);
            DictationStatusSnapshot {
                phase: inner.phase,
                site_id: inner.active_site.as_ref().map(|s| s.id.clone()),
                site_name: inner.active_site.as_ref().map(|s| s.name.clone()),
                message: String::new(),
                warning: false,
                prompting: inner.prompting,
                active_view_id: inner.active_view_id,
                debug_views,
            }
        };
        let _ = self.ui_tx.send_blocking(DictationUiEvent::State(snapshot));
    }

    fn build_debug_views_locked(&self, inner: &DictationInner) -> Vec<DictationDebugView> {
        if !self.debug_enabled() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for site_id in DICTATION_SITES {
            if let Some(view) = inner.views.get(site_id) {
                let state = if inner.active_view_id == Some(view.view_id) {
                    inner.phase.as_str().to_string()
                } else {
                    "kept".to_string()
                };
                let url = self.adapter.view_media_state(view.view_id).url;
                out.push(DictationDebugView {
                    site_id: view.site.id.clone(),
                    site_name: view.site.name.clone(),
                    view_id: view.view_id,
                    state,
                    url,
                });
            }
        }
        out
    }

    fn log(&self, line: &str) {
        if self.debug_enabled() || debug_variable().as_deref() == Some("log") {
            eprintln!("[zendia dictation] {line}");
        }
    }
}

/// Returns whether `ZENDIA_DICTATION_DEBUG` is enabled in the process environment.
pub fn env_dictation_debug() -> bool {
    debug_variable().is_some_and(|v| !v.is_empty() && v != "0" && v != "log" && !v.eq_ignore_ascii_case("false"))
}

fn debug_variable() -> Option<String> {
    std::env::var("ZENDIA_DICTATION_DEBUG").ok()
}

/// Strips control characters except horizontal tab (`\t`) and line feed (`\n`), matching `withoutControls` in
/// `ZendiaWebChatDictation.sys.mjs`.
pub fn without_controls(text: &str) -> String {
    text.chars()
        .filter(|&ch| {
            let code = ch as u32;
            code == 9 || code == 10 || (code >= 32 && code != 127)
        })
        .collect()
}

/// Inserts `said` between `before` and `after` with smart single-space separation, matching `#onDictationText` in
/// `ZendiaAgentDock.sys.mjs`.
pub fn splice_dictated_text(before: &str, after: &str, text: &str) -> (String, usize, bool) {
    let said = text.trim();
    let heard = !said.is_empty();
    let space = |left: &str, right: &str| -> &'static str {
        if !left.is_empty()
            && !right.is_empty()
            && !left.ends_with(char::is_whitespace)
            && !right.starts_with(char::is_whitespace)
        {
            " "
        } else {
            ""
        }
    };
    let head = format!("{before}{}", space(before, said));
    let tail = if heard {
        format!("{}{after}", space(said, after))
    } else {
        after.to_string()
    };
    let cursor = head.len() + said.len();
    (format!("{head}{said}{tail}"), cursor, heard)
}

/// Formats a Vim key token like `<A-Space>` for user-facing labels (`Alt+Space`), matching `holdKeyLabel` in
/// `ZendiaAgentDock.sys.mjs`.
pub fn hold_key_label(token: &str) -> String {
    let trimmed = token.trim();
    let Some(inner) = trimmed.strip_prefix('<').and_then(|s| s.strip_suffix('>')) else {
        return trimmed.to_string();
    };
    let parts: Vec<&str> = inner.split('-').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return trimmed.to_string();
    }
    let mut out = Vec::with_capacity(parts.len());
    for (idx, part) in parts.iter().enumerate() {
        if idx + 1 < parts.len() {
            match *part {
                "C" | "c" => out.push("Ctrl".to_string()),
                "A" | "a" | "M" | "m" => out.push("Alt".to_string()),
                "S" | "s" => out.push("Shift".to_string()),
                "D" | "d" => out.push("Super".to_string()),
                other => out.push(other.to_string()),
            }
        } else {
            out.push((*part).to_string());
        }
    }
    out.join("+")
}

fn url_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

fn url_host_and_path(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let without_frag = rest.split(['?', '#']).next().unwrap_or(rest);
    let (authority, path) = match without_frag.find('/') {
        Some(idx) => (&without_frag[..idx], &without_frag[idx..]),
        None => (without_frag, "/"),
    };
    let host = authority.rsplit('@').next()?;
    if host.is_empty() {
        return None;
    }
    Some((host.to_ascii_lowercase(), path.to_string()))
}

fn normalize_home_path(host: &str, path: &str) -> String {
    // Google multi-account redirect: `/u/0/app` -> `/app` on `gemini.google.com`.
    if host == "gemini.google.com"
        && let Some(rest) = path.strip_prefix("/u/")
        && let Some((digits, tail)) = rest.split_once('/')
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        return format!("/{tail}");
    }
    path.to_string()
}

fn at_home(view: &DictationView, current_url: &str) -> bool {
    if current_url.is_empty() || current_url == "about:blank" {
        return false;
    }
    let home_url = view.home.as_deref().unwrap_or(&view.site.url);
    match (url_host_and_path(current_url), url_host_and_path(home_url)) {
        (Some((at_host, at_path)), Some((home_host, home_path))) => {
            at_host == home_host
                && normalize_home_path(&at_host, &at_path) == normalize_home_path(&home_host, &home_path)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_of_sound_follow_each_other() {
        let mut sound = Sound::default();
        assert!(sound.is_empty());
        // Three blocks of silence, twice.
        sound.append(&"A".repeat(1_280));
        assert_eq!((sound.blocks(), sound.length()), (3, Duration::from_millis(30)));
        sound.append(&"A".repeat(1_280));
        assert_eq!(sound.blocks(), 6);
        sound.shorten_to(Duration::from_millis(60));
        assert_eq!(sound.blocks(), 6);
        sound.shorten_to(Duration::from_millis(20));
        assert_eq!(sound.blocks(), 3);
    }

    #[test]
    fn whoever_speaks_on_is_heard_whatever_the_site_does() {
        let done = Instant::now();
        let mut inner = DictationInner {
            phase: DictationPhase::Finishing,
            active_site: Some(DictationSite {
                id: "gemini".into(),
                name: "Gemini".into(),
                url: String::new(),
            }),
            hears: true,
            held: true,
            released_at: Some(done),
            ..Default::default()
        };
        // The site still listens: it is one dictation.
        assert_eq!(inner.speak_on(true), Some("keep"));
        assert!(inner.released_at.is_none() && inner.next.is_none());
        assert_eq!(inner.phase, DictationPhase::Listening);
        // It was told to stop: another one, which the key ends and begins again.
        inner.released_at = Some(done);
        inner.told_to_stop = true;
        assert_eq!(inner.speak_on(true), Some("keep_after_next"));
        assert_eq!(inner.speak_on(true), None);
        inner.next.as_mut().unwrap().released_at = Some(done);
        assert_eq!(inner.speak_on(true), Some("keep_after_next"));
        assert!(inner.next.unwrap().released_at.is_none() && inner.released_at == Some(done));
        // The page is lost, and the next one gets it all.
        assert!(inner.join_next() && !inner.join_next());
        assert_eq!((inner.released_at, inner.phase), (None, DictationPhase::Listening));
    }

    #[test]
    fn without_controls_keeps_tab_newline_and_printable() {
        assert_eq!(without_controls("hi\x00\tthere\n\x07world\x7f!"), "hi\tthere\nworld!");
    }

    #[test]
    fn splice_dictated_text_inserts_smart_spaces() {
        let (out, cursor, heard) = splice_dictated_text("hello", "world", "  nice  ");
        assert_eq!(out, "hello nice world");
        assert_eq!(cursor, "hello nice".len());
        assert!(heard);

        let (out2, _, heard2) = splice_dictated_text("hello ", " world", "nice");
        assert_eq!(out2, "hello nice world");
        assert!(heard2);

        let (out3, _, heard3) = splice_dictated_text("hello", "world", "   ");
        assert_eq!(out3, "helloworld");
        assert!(!heard3);
    }

    #[test]
    fn hold_key_label_formats_vim_tokens() {
        assert_eq!(hold_key_label("<A-Space>"), "Alt+Space");
        assert_eq!(hold_key_label("<C-S-D>"), "Ctrl+Shift+D");
        assert_eq!(hold_key_label("<D-Space>"), "Super+Space");
    }

    #[test]
    fn at_home_compares_host_and_path_ignoring_query() {
        let view = DictationView {
            site: DictationSite {
                id: "gemini".to_string(),
                name: "Gemini".to_string(),
                url: "https://gemini.google.com/app".to_string(),
            },
            view_id: 1,
            home: Some("https://gemini.google.com/app".to_string()),
        };
        assert!(at_home(&view, "https://gemini.google.com/app?hl=en"));
        assert!(at_home(&view, "https://gemini.google.com/u/0/app"));
        assert!(at_home(&view, "https://gemini.google.com/u/1/app?hl=en"));
        assert!(!at_home(&view, "https://gemini.google.com/app/123456"));
        assert!(!at_home(&view, "https://accounts.google.com/signin"));
        assert!(!at_home(&view, "about:blank"));
    }
}
