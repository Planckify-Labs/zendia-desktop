/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Window-scoped keymap context resolving Freya keyboard events through [`zendia_keymap`] into core commands.
//!
//! With vim mode off, keys resolve through the standard table. With it on, they go through per-page vim key engines
//! (one per tab or auxiliary view for normal, insert, and visual modes) plus one chrome engine for the browser's own
//! surfaces (explorer, toolbar, library, window mode), falling back to `standard.toml` whenever an idle vim engine
//! leaves a key unused (`RT-01`, `RT-02`, `MD-01`).

use crate::input;
use crate::ui::core_view::CoreView;
use crate::ui::page::surface_store::PageSurfaceContext;
use freya::prelude::*;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use zendia_browser_core::commands::Command;
use zendia_browser_core::input_state::{active_vim_mode_tables, mode_code};
use zendia_browser_core::model::{BrowserModel, InputMode, TabId};
use zendia_browser_core::vim_keys::{VimCommand, commands_for_key};
use zendia_keymap::{CommandInvocation, KeyEngine, KeyMatch, KeyResolver, KeyStroke, KeyTable, ModeTables, Resolution};

const MAX_HELD_KEYS: usize = 64;

/// Which engine slot a key targets: either the window's chrome surface engine or a specific page's engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EngineSlot {
    Page(Option<TabId>),
    Chrome,
}

impl EngineSlot {
    fn for_model(mode: InputMode, page_id: Option<TabId>) -> Self {
        match mode {
            InputMode::Explorer | InputMode::Toolbar | InputMode::Library | InputMode::Window => Self::Chrome,
            InputMode::Normal | InputMode::Insert | InputMode::Visual => Self::Page(page_id),
        }
    }
}

/// Insert-mode bindings that apply only while an editable field actually holds focus (`test_ctrl_w_outside_a_field_still_closes_the_tab`).
fn insert_binding_requires_field(command: &str) -> bool {
    command.starts_with("edit.") || command.starts_with("yank.put_")
}

/// Insert-mode form-navigation bindings (`<C-j>`/`<C-k>`) that must not steal keys from a focused interactive `<canvas>`.
fn insert_binding_requires_form_field(command: &str) -> bool {
    matches!(command, "input.next" | "input.prev")
}

/// Browser-level keys still allowed during pointer-lock gameplay (Escape is handled earlier to unlock the pointer).
fn key_escapes_pointer_lock(e: &KeyboardEventData) -> bool {
    e.modifiers.is_empty() && matches!(e.code, Code::Escape | Code::F11 | Code::F12)
}

fn is_bare_escape(stroke: Option<KeyStroke>) -> bool {
    stroke
        == Some(KeyStroke::new(
            zendia_keymap::KeyModifiers::NONE,
            zendia_keymap::KeyCode::Escape,
        ))
}

struct VimEngines {
    tables: Arc<ModeTables>,
    pages: HashMap<TabId, KeyEngine>,
    fallback_page: KeyEngine,
    chrome: KeyEngine,
    /// Timer generation each engine slot currently has a task waiting on.
    scheduled: HashMap<EngineSlot, u64>,
}

impl VimEngines {
    fn new(timeoutlen: std::time::Duration) -> Self {
        let tables = active_vim_mode_tables();
        // NB: which-key is always on, so a prefix that is no mapping itself waits for the next key with no timeout.
        Self {
            fallback_page: KeyEngine::new(Arc::clone(&tables))
                .with_wait_for_prefix(true)
                .with_timeoutlen(timeoutlen),
            chrome: KeyEngine::for_chrome(Arc::clone(&tables))
                .with_wait_for_prefix(true)
                .with_timeoutlen(timeoutlen),
            tables,
            pages: HashMap::new(),
            scheduled: HashMap::new(),
        }
    }

    fn engine(&mut self, slot: EngineSlot) -> &mut KeyEngine {
        match slot {
            EngineSlot::Chrome => &mut self.chrome,
            EngineSlot::Page(Some(tab_id)) => {
                let tables = Arc::clone(&self.tables);
                let timeoutlen = self.fallback_page.timeoutlen();
                self.pages.entry(tab_id).or_insert_with(|| {
                    KeyEngine::new(tables)
                        .with_wait_for_prefix(true)
                        .with_timeoutlen(timeoutlen)
                })
            }
            EngineSlot::Page(None) => &mut self.fallback_page,
        }
    }

    fn engine_in_mode(&mut self, slot: EngineSlot, mode: InputMode) -> &mut KeyEngine {
        let engine = self.engine(slot);
        if engine.set_mode(mode_code(mode)).is_err() {
            eprintln!("zendia: the vim engine has no mode `{}`", mode_code(mode));
        }
        engine
    }
}

/// What an engine did with a key or a timer, to act on once the engine is no longer borrowed.
struct EngineOutcome {
    slot: EngineSlot,
    matches: Vec<KeyMatch>,
    pending: Option<(Vec<String>, Option<u32>)>,
    timer: Option<(u64, std::time::Duration)>,
}

impl EngineOutcome {
    fn collect(slot: EngineSlot, engine: &mut KeyEngine, matches: Vec<KeyMatch>) -> Self {
        let pending = engine.take_state_changed().then(|| {
            let pending = engine.pending();
            (pending.tokens, pending.count)
        });
        Self {
            slot,
            matches,
            pending,
            timer: engine.armed_timer().map(|generation| (generation, engine.timeoutlen())),
        }
    }
}

struct KeymapInner {
    table: Cow<'static, KeyTable>,
    resolver: KeyResolver,
    consumed_key_codes: HashSet<Code>,
    /// Lazily initialized on first Vim-mode interaction so non-Vim startup and `Ctrl+N` never compile `vim.toml`.
    vim: Option<VimEngines>,
    vim_timeoutlen: std::time::Duration,
    held_keys: VecDeque<KeyboardEventData>,
}

impl KeymapInner {
    fn ensure_vim(&mut self) -> &mut VimEngines {
        let timeoutlen = self.vim_timeoutlen;
        self.vim.get_or_insert_with(|| VimEngines::new(timeoutlen))
    }
}

/// Shared keymap state installed in Freya context so both global key handlers and [`PageSurface`]s share one table
/// and resolver without double-processing key events.
#[derive(Clone)]
pub struct KeymapController {
    inner: Rc<RefCell<KeymapInner>>,
}

impl PartialEq for KeymapController {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
}

impl KeymapController {
    pub fn new(table: KeyTable) -> Self {
        Self::from_cow(Cow::Owned(table))
    }

    fn from_cow(table: Cow<'static, KeyTable>) -> Self {
        Self {
            inner: Rc::new(RefCell::new(KeymapInner {
                table,
                resolver: KeyResolver::new(),
                consumed_key_codes: HashSet::new(),
                vim: None,
                vim_timeoutlen: std::time::Duration::from_millis(1000),
                held_keys: VecDeque::new(),
            })),
        }
    }

    pub fn standard() -> Self {
        Self::from_cow(Cow::Borrowed(KeyTable::standard_shared()))
    }

    /// Rebuilds the standard key table with the user's shortcut overrides (Settings → Keyboard Shortcuts).
    pub fn reload_standard(&self, overrides: &zendia_browser_core::shortcuts::ShortcutOverrides) {
        let mut inner = self.inner.borrow_mut();
        inner.table = zendia_browser_core::shortcuts::standard_key_table_shared(overrides);
        inner.resolver.reset();
    }

    /// Non-mutating preview used by focused [`PageSurface`]s on `KeyDown` (which fires before `GlobalKeyDown`) to
    /// decide whether the keymap will consume the key instead of forwarding it to the web page.
    pub fn will_consume_key_down(&self, e: &KeyboardEventData, model: &BrowserModel) -> bool {
        let stroke = input::key_stroke_from_event(&e.key, e.code, e.modifiers);
        let mut inner = self.inner.borrow_mut();
        let consumed = if model.is_pointer_lock_passthrough() {
            // While pointer lock is active (3D FPS/WebGL gameplay), pass all game keys — including Vim bindings
            // and crouch chords such as Ctrl+W/S/D/R — directly to the page. Only F11/F12/Escape stay browser-level.
            if key_escapes_pointer_lock(e) {
                match stroke {
                    Some(stroke) => inner.resolver.will_consume(&inner.table, stroke),
                    None => false,
                }
            } else {
                false
            }
        } else if model.is_dom_fullscreen_vim_passthrough() {
            // In DOM fullscreen with Vim enabled, bypass the hidden Vim engine so game/media keys reach the page,
            // while keeping standard browser shortcuts available.
            match stroke {
                Some(stroke) => inner.resolver.will_consume(&inner.table, stroke),
                None => false,
            }
        } else if model.vim_mode_enabled {
            let mode = model.input_mode;
            let slot = EngineSlot::for_model(mode, model.effective_keyed_tab());
            let mut preview = inner.ensure_vim().engine(slot).clone();
            let _ = preview.set_mode(mode_code(mode));
            let pending_before = preview.pending();
            let was_idle = pending_before.tokens.is_empty() && pending_before.count.is_none();
            let mut matched = Vec::new();
            let mut vim_used = preview.feed(stroke, &mut |_, m| matched.push(m));
            if !vim_used
                && was_idle
                && mode == InputMode::Normal
                && model.scroll_focus.is_some()
                && is_bare_escape(stroke)
            {
                vim_used = true;
            }
            if mode == InputMode::Insert
                && !model.page_editing
                && matched.len() == 1
                && (insert_binding_requires_field(&matched[0].binding.invocation.command)
                    || (model.page_canvas_focused
                        && insert_binding_requires_form_field(&matched[0].binding.invocation.command)))
            {
                vim_used = false;
            }
            if vim_used {
                true
            } else if was_idle && mode == InputMode::Window && stroke.is_some() {
                // `WIN-21`: an unused key in Window mode closes Window mode and re-runs in Normal mode.
                let page_slot = EngineSlot::Page(model.effective_keyed_tab());
                let mut normal_preview = inner.ensure_vim().engine(page_slot).clone();
                let _ = normal_preview.set_mode(mode_code(InputMode::Normal));
                if normal_preview.feed(stroke, &mut |_, _| {}) {
                    true
                } else {
                    match stroke {
                        Some(stroke) => inner.resolver.will_consume(&inner.table, stroke),
                        None => false,
                    }
                }
            } else if was_idle {
                match stroke {
                    Some(stroke) => inner.resolver.will_consume(&inner.table, stroke),
                    None => false,
                }
            } else {
                false
            }
        } else {
            match stroke {
                Some(stroke) => inner.resolver.will_consume(&inner.table, stroke),
                None => false,
            }
        };
        if consumed {
            inner.consumed_key_codes.insert(e.code);
        } else {
            inner.consumed_key_codes.remove(&e.code);
        }
        consumed
    }

    /// Marks a `KeyDown` for `code` as used by the browser rather than the page, so its `KeyUp` stays away from the
    /// page too.
    pub fn consume_key_up(&self, code: Code) {
        self.inner.borrow_mut().consumed_key_codes.insert(code);
    }

    /// Returns true if the corresponding `KeyDown` for `code` was consumed by the keymap, preventing a stray `KeyUp`
    /// from reaching the page.
    pub fn take_consumed_key_up(&self, code: Code) -> bool {
        self.inner.borrow_mut().consumed_key_codes.remove(&code)
    }

    /// Queues a `KeyDown` event while an async mode-changing page action is in flight (`RT-04`).
    pub fn hold_key_down(&self, data: KeyboardEventData) {
        let mut inner = self.inner.borrow_mut();
        inner.consumed_key_codes.insert(data.code);
        if inner.held_keys.len() < MAX_HELD_KEYS {
            inner.held_keys.push_back(data);
        }
    }

    /// Replays any queued keys once `mode_transition_pending` clears (`RT-04`).
    pub fn replay_held_keys(&self, core: &CoreView, page_ctx: &PageSurfaceContext) {
        loop {
            if core.model().peek().mode_transition_pending {
                break;
            }
            let next_ev = self.inner.borrow_mut().held_keys.pop_front();
            let Some(ev) = next_ev else {
                break;
            };
            let _ = self.take_consumed_key_up(ev.code);
            if crate::ui::vim::handle_focus_key_down(&ev, core) {
                continue;
            }
            let consumed_by_keymap = {
                let model = core.model().peek();
                self.will_consume_key_down(&ev, &model)
            };
            if consumed_by_keymap {
                let _ = self.take_consumed_key_up(ev.code);
                if !self.handle_global_key_down(&ev, core) {
                    crate::ui::vim::leave_window_mode_on_unused_key(&ev, core, self);
                }
                continue;
            }
            let (keeps_keys, target_view) = {
                let model = core.model().peek();
                let keeps = crate::ui::vim::surface_keeps_keys(&model);
                let vid = model
                    .effective_keyed_tab()
                    .and_then(|tid| model.tab(tid).and_then(|t| t.view_id).or(Some(tid.0)));
                (keeps, vid)
            };
            if !keeps_keys && let Some(view_id) = target_view {
                let down = input::key_event(true, &ev.key, ev.code, ev.modifiers);
                let up = input::key_event(false, &ev.key, ev.code, ev.modifiers);
                let tracker = page_ctx.tracker().borrow();
                tracker.send_key(view_id, down);
                tracker.send_key(view_id, up);
            }
        }
    }

    /// Resolves a global `KeyDown` event and invokes the resulting commands on `core`. Returns whether the key was
    /// used.
    pub fn handle_global_key_down(&self, e: &KeyboardEventData, core: &CoreView) -> bool {
        let stroke = input::key_stroke_from_event(&e.key, e.code, e.modifiers);
        let (
            pointer_lock_passthrough,
            dom_fullscreen_vim_passthrough,
            vim_enabled,
            mode,
            page_id,
            page_editing,
            page_canvas_focused,
        ) = {
            let model = core.model().peek();
            (
                model.is_pointer_lock_passthrough(),
                model.is_dom_fullscreen_vim_passthrough(),
                model.vim_mode_enabled,
                model.input_mode,
                model.effective_keyed_tab(),
                model.page_editing,
                model.page_canvas_focused,
            )
        };
        if pointer_lock_passthrough {
            return key_escapes_pointer_lock(e) && self.resolve_standard(stroke, core);
        }
        if dom_fullscreen_vim_passthrough {
            return self.resolve_standard(stroke, core);
        }
        if vim_enabled {
            return self.feed_vim(stroke, mode, page_id, page_editing, page_canvas_focused, core);
        }
        self.resolve_standard(stroke, core)
    }

    fn resolve_standard(&self, stroke: Option<KeyStroke>, core: &CoreView) -> bool {
        let Some(stroke) = stroke else {
            return false;
        };
        let resolution = {
            let mut inner = self.inner.borrow_mut();
            let KeymapInner { table, resolver, .. } = &mut *inner;
            resolver.resolve(table, stroke)
        };
        if let Resolution::Matched(ref invocation) = resolution {
            dispatch_invocation(invocation, None, core);
        }
        resolution.is_consumed()
    }

    /// Drops whatever the vim engines have half typed, as when vim mode is turned off.
    pub fn reset_vim(&self) {
        let mut inner = self.inner.borrow_mut();
        if let Some(vim) = &mut inner.vim {
            for engine in vim.pages.values_mut() {
                engine.reset();
                engine.take_state_changed();
            }
            vim.fallback_page.reset();
            vim.chrome.reset();
            vim.fallback_page.take_state_changed();
            vim.chrome.take_state_changed();
            vim.scheduled.clear();
        }
        inner.held_keys.clear();
    }

    /// Rebuilds the compiled mode tables from [`active_vim_mode_tables`] and applies `timeoutlen_ms` across all engines
    /// (`CFG-02`, `CFG-04`, `CFG-05`).
    pub fn reload_vim_profile(&self, timeoutlen_ms: u64) {
        let timeoutlen = std::time::Duration::from_millis(timeoutlen_ms.clamp(10, 10_000));
        let mut inner = self.inner.borrow_mut();
        inner.vim_timeoutlen = timeoutlen;
        let Some(vim) = &mut inner.vim else {
            return;
        };
        let tables = active_vim_mode_tables();
        vim.tables = Arc::clone(&tables);
        vim.fallback_page.set_tables(Arc::clone(&tables));
        vim.fallback_page.set_timeoutlen(timeoutlen);
        vim.fallback_page.take_state_changed();
        vim.chrome.set_tables(Arc::clone(&tables));
        vim.chrome.set_timeoutlen(timeoutlen);
        vim.chrome.take_state_changed();
        for engine in vim.pages.values_mut() {
            engine.set_tables(Arc::clone(&tables));
            engine.set_timeoutlen(timeoutlen);
            engine.take_state_changed();
        }
        vim.scheduled.clear();
    }

    /// Removes the per-page engine for a closed tab or auxiliary view.
    pub fn remove_page(&self, tab_id: TabId) {
        let mut inner = self.inner.borrow_mut();
        if let Some(vim) = &mut inner.vim {
            vim.pages.remove(&tab_id);
            vim.scheduled.remove(&EngineSlot::Page(Some(tab_id)));
        }
    }

    /// Resets pending keys on `tab_id`'s engine (e.g. when the page navigates to a new document, `MD-02`).
    pub fn reset_page(&self, tab_id: TabId) {
        let mut inner = self.inner.borrow_mut();
        if let Some(vim) = &mut inner.vim {
            if let Some(engine) = vim.pages.get_mut(&tab_id) {
                engine.reset();
                engine.take_state_changed();
            }
            vim.scheduled.remove(&EngineSlot::Page(Some(tab_id)));
        }
    }

    fn feed_vim(
        &self,
        stroke: Option<KeyStroke>,
        mode: InputMode,
        page_id: Option<TabId>,
        page_editing: bool,
        page_canvas_focused: bool,
        core: &CoreView,
    ) -> bool {
        let slot = EngineSlot::for_model(mode, page_id);
        let (vim_consumed, was_idle, outcome) = {
            let mut inner = self.inner.borrow_mut();
            let engine = inner.ensure_vim().engine_in_mode(slot, mode);
            let pending_before = engine.pending();
            let was_idle = pending_before.tokens.is_empty() && pending_before.count.is_none();

            if mode == InputMode::Insert && !page_editing {
                let mut preview = engine.clone();
                let mut preview_matches = Vec::new();
                let preview_used = preview.feed(stroke, &mut |_, m| preview_matches.push(m));
                if preview_used
                    && preview_matches.len() == 1
                    && (insert_binding_requires_field(&preview_matches[0].binding.invocation.command)
                        || (page_canvas_focused
                            && insert_binding_requires_form_field(&preview_matches[0].binding.invocation.command)))
                {
                    (false, was_idle, None)
                } else {
                    let mut matches = Vec::new();
                    let consumed = engine.feed(stroke, &mut |_, matched| matches.push(matched));
                    (consumed, was_idle, Some(EngineOutcome::collect(slot, engine, matches)))
                }
            } else {
                let mut matches = Vec::new();
                let consumed = engine.feed(stroke, &mut |_, matched| matches.push(matched));
                (consumed, was_idle, Some(EngineOutcome::collect(slot, engine, matches)))
            }
        };

        if let Some(outcome) = outcome {
            self.act_on(outcome, core);
        }
        if vim_consumed {
            return true;
        }
        if was_idle && mode == InputMode::Normal && is_bare_escape(stroke) && core.model().peek().scroll_focus.is_some()
        {
            core.invoke_or_log(Command::Page(
                zendia_browser_core::page_actions::PageAction::ScrollReset,
            ));
            return true;
        }
        if was_idle {
            return self.resolve_standard(stroke, core);
        }
        false
    }

    fn fire_timer(&self, slot: EngineSlot, generation: u64, core: &CoreView) {
        let outcome = {
            let mut inner = self.inner.borrow_mut();
            let Some(vim) = &mut inner.vim else {
                return;
            };
            if vim.scheduled.get(&slot) == Some(&generation) {
                vim.scheduled.remove(&slot);
            }
            let engine = vim.engine(slot);
            let mut matches = Vec::new();
            engine.fire_timer(generation, &mut |_, matched| matches.push(matched));
            EngineOutcome::collect(slot, engine, matches)
        };
        self.act_on(outcome, core);
    }

    fn act_on(&self, outcome: EngineOutcome, core: &CoreView) {
        if let Some((keys, count)) = outcome.pending {
            let is_current_slot = {
                let model = core.model().peek();
                EngineSlot::for_model(model.input_mode, model.effective_keyed_tab()) == outcome.slot
            };
            if is_current_slot {
                report_pending(core, keys, count);
            }
        }
        let tab_before = core.model().peek().effective_keyed_tab();
        for matched in &outcome.matches {
            let mut invocation = matched.binding.invocation.clone();
            if invocation.command == "visual.object" && !invocation.args.contains_key("keys") {
                invocation.args.insert(
                    "keys".to_string(),
                    zendia_keymap::ArgValue::String(matched.binding.keys.to_string()),
                );
            }
            dispatch_invocation(&invocation, matched.count, core);
            if invocation.command.starts_with("scroll.")
                && !matches!(
                    invocation.command.as_str(),
                    "scroll.choose" | "scroll.reset" | "scroll.last" | "scroll.next" | "scroll.prev"
                )
            {
                crate::ui::vim::follow_page_scroll(core);
            }
        }
        // A key that moved to another tab leaves any focused field there (`gi` returns to it), preserving Visual/`I`.
        if !outcome.matches.is_empty() && core.model().peek().effective_keyed_tab() != tab_before {
            core.invoke_or_log(Command::Vim(VimCommand::LeaveField));
        }
        if let Some((generation, timeoutlen)) = outcome.timer {
            let needs_task = {
                let mut inner = self.inner.borrow_mut();
                let prev = inner.ensure_vim().scheduled.insert(outcome.slot, generation);
                prev != Some(generation)
            };
            if needs_task {
                let controller = self.clone();
                let core = core.clone();
                let slot = outcome.slot;
                spawn(async move {
                    timer(timeoutlen).await;
                    controller.fire_timer(slot, generation, &core);
                });
            }
        }
    }

    /// Replaces the compiled key table (for instance when switching profiles or receiving a table from InputServer).
    #[allow(dead_code)]
    pub fn set_table(&self, table: KeyTable) {
        let mut inner = self.inner.borrow_mut();
        inner.table = Cow::Owned(table);
        inner.resolver.reset();
        inner.consumed_key_codes.clear();
    }
}

fn report_pending(core: &CoreView, keys: Vec<String>, count: Option<u32>) {
    core.invoke_or_log(Command::Vim(VimCommand::ReportPending { keys, count }));
}

fn dispatch_invocation(invocation: &CommandInvocation, count: Option<u32>, core: &CoreView) {
    let args = invocation.args_as_pairs();
    match commands_for_key(&invocation.command, &args, count) {
        Ok(commands) => {
            for command in commands {
                core.invoke_or_log(command);
            }
        }
        Err(error) => {
            eprintln!(
                "zendia: keymap command `{}` failed to parse: {error}",
                invocation.command
            );
        }
    }
}

/// Installs the standard [`KeymapController`] into Freya context.
pub fn use_provide_keymap() -> KeymapController {
    use_provide_context(KeymapController::standard)
}

/// Accesses the window's [`KeymapController`] from Freya context.
pub fn use_keymap() -> KeymapController {
    use_consume::<KeymapController>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;
    use zendia_keymap::{KeyCode as MapKeyCode, KeyModifiers as MapModifiers, KeyStroke};

    #[test]
    fn converts_freya_key_events_to_keymap_strokes() {
        assert_eq!(
            input::key_stroke_from_event(&Key::Character("t".to_string()), Code::KeyT, Modifiers::CONTROL),
            Some(KeyStroke::from_str("<C-t>").unwrap())
        );
        assert_eq!(
            input::key_stroke_from_event(
                &Key::Named(NamedKey::Tab),
                Code::Tab,
                Modifiers::CONTROL | Modifiers::SHIFT
            ),
            Some(KeyStroke::from_str("<C-S-Tab>").unwrap())
        );
        assert_eq!(
            input::key_stroke_from_event(&Key::Named(NamedKey::ArrowLeft), Code::ArrowLeft, Modifiers::ALT),
            Some(KeyStroke::from_str("<A-Left>").unwrap())
        );
        assert_eq!(
            input::key_stroke_from_event(&Key::Named(NamedKey::F5), Code::F5, Modifiers::empty()),
            Some(KeyStroke::from_str("<F5>").unwrap())
        );
        assert_eq!(
            input::key_stroke_from_event(&Key::Character("\x14".to_string()), Code::KeyT, Modifiers::CONTROL),
            Some(KeyStroke::new(MapModifiers::CTRL, MapKeyCode::Char('t')))
        );
        assert_eq!(
            input::key_stroke_from_event(
                &Key::Character("\r".to_string()),
                Code::KeyM,
                Modifiers::CONTROL | Modifiers::ALT
            ),
            Some(KeyStroke::new(
                MapModifiers::CTRL | MapModifiers::ALT,
                MapKeyCode::Char('m')
            ))
        );
        assert_eq!(
            input::key_stroke_from_event(
                &Key::Named(NamedKey::Enter),
                Code::KeyM,
                Modifiers::CONTROL | Modifiers::ALT
            ),
            Some(KeyStroke::from_str("<C-A-m>").unwrap())
        );
        assert_eq!(
            input::key_stroke_from_event(&Key::Named(NamedKey::Enter), Code::Enter, Modifiers::CONTROL),
            Some(KeyStroke::from_str("<C-CR>").unwrap())
        );
        assert_eq!(
            input::key_stroke_from_event(&Key::Named(NamedKey::Control), Code::ControlLeft, Modifiers::CONTROL),
            None
        );
    }

    #[test]
    fn normalizes_keys_like_the_fork() {
        assert_eq!(
            input::key_stroke_from_event(&Key::Character("∆".to_string()), Code::KeyJ, Modifiers::ALT),
            Some(KeyStroke::from_str("<A-j>").unwrap())
        );
        assert_eq!(
            input::key_stroke_from_event(
                &Key::Character("D".to_string()),
                Code::KeyD,
                Modifiers::CONTROL | Modifiers::SHIFT
            ),
            Some(KeyStroke::from_str("<C-S-d>").unwrap())
        );
        assert_eq!(
            input::key_stroke_from_event(
                &Key::Character("@".to_string()),
                Code::KeyQ,
                Modifiers::CONTROL | Modifiers::ALT | Modifiers::ALT_GRAPH
            ),
            Some(KeyStroke::char('@'))
        );
        assert_eq!(
            input::key_stroke_from_event(&Key::Character("H".to_string()), Code::KeyH, Modifiers::SHIFT),
            Some(KeyStroke::from_str("H").unwrap())
        );
        assert_eq!(
            input::key_stroke_from_event(&Key::Character(" ".to_string()), Code::Space, Modifiers::SHIFT)
                .map(|stroke| stroke.to_string()),
            Some("<S-Space>".to_string())
        );
    }

    #[test]
    fn keymap_controller_tracks_consumed_key_up() {
        let controller = KeymapController::standard();
        let model = BrowserModel::default();
        let ctrl_t = KeyboardEventData::new(Key::Character("t".to_string()), Code::KeyT, Modifiers::CONTROL);
        assert!(controller.will_consume_key_down(&ctrl_t, &model));
        assert!(controller.take_consumed_key_up(Code::KeyT));
        assert!(!controller.take_consumed_key_up(Code::KeyT));

        let plain_a = KeyboardEventData::new(Key::Character("a".to_string()), Code::KeyA, Modifiers::empty());
        assert!(!controller.will_consume_key_down(&plain_a, &model));
        assert!(!controller.take_consumed_key_up(Code::KeyA));

        // Ctrl+Shift+] (which X11 may deliver as '}' or ASCII GS '\x1d') resolves to `pip.toggle` (<C-S-]>).
        assert_eq!(
            input::key_stroke_from_event(
                &Key::Character("}".to_string()),
                Code::BracketRight,
                Modifiers::CONTROL | Modifiers::SHIFT
            ),
            Some(KeyStroke::from_str("<C-S-]>").unwrap())
        );
        assert_eq!(
            input::key_stroke_from_event(
                &Key::Character("\x1d".to_string()),
                Code::BracketRight,
                Modifiers::CONTROL | Modifiers::SHIFT
            ),
            Some(KeyStroke::from_str("<C-S-]>").unwrap())
        );
        let ctrl_shift_bracket = KeyboardEventData::new(
            Key::Character("}".to_string()),
            Code::BracketRight,
            Modifiers::CONTROL | Modifiers::SHIFT,
        );
        assert!(controller.will_consume_key_down(&ctrl_shift_bracket, &model));
    }

    #[test]
    fn vim_mode_previews_keys_by_mode_and_falls_back_to_standard_shortcuts() {
        let controller = KeymapController::standard();
        let mut model = BrowserModel {
            vim_mode_enabled: true,
            active_tab: Some(TabId(1)),
            ..BrowserModel::default()
        };
        let j = KeyboardEventData::new(Key::Character("j".to_string()), Code::KeyJ, Modifiers::empty());
        let q = KeyboardEventData::new(Key::Character("q".to_string()), Code::KeyQ, Modifiers::empty());
        let ctrl_t = KeyboardEventData::new(Key::Character("t".to_string()), Code::KeyT, Modifiers::CONTROL);
        let ctrl_shift_t = KeyboardEventData::new(
            Key::Character("T".to_string()),
            Code::KeyT,
            Modifiers::CONTROL | Modifiers::SHIFT,
        );
        let ctrl_w = KeyboardEventData::new(Key::Character("w".to_string()), Code::KeyW, Modifiers::CONTROL);

        assert!(controller.will_consume_key_down(&j, &model), "j scrolls in normal mode");
        assert!(!controller.will_consume_key_down(&q, &model), "q is the page's");
        assert!(
            controller.will_consume_key_down(&ctrl_t, &model),
            "Ctrl+T falls back to standard.toml in normal mode (RT-01)"
        );
        assert!(
            controller.will_consume_key_down(&ctrl_shift_t, &model),
            "Ctrl+Shift+T reopens closed tab in standard.toml (RT-01)"
        );
        assert!(
            controller.will_consume_key_down(&ctrl_w, &model),
            "Ctrl+W closes tab in normal mode (RT-01)"
        );

        // Explicit Insert (`I`) outside a field still lets Ctrl+W close the tab via standard.toml, while plain letters pass to the page.
        model.input_mode = InputMode::Insert;
        model.explicit_insert = true;
        model.page_editing = false;
        assert!(!controller.will_consume_key_down(&j, &model), "j types in insert mode");
        assert!(
            controller.will_consume_key_down(&ctrl_w, &model),
            "Ctrl+W outside a field still closes the tab via standard.toml"
        );

        // Inside a focused field, Ctrl+W is consumed as edit.delete_word_backward.
        model.page_editing = true;
        assert!(controller.will_consume_key_down(&ctrl_w, &model));

        model.input_mode = InputMode::Visual;
        assert!(
            controller.will_consume_key_down(&q, &model),
            "visual mode keeps stray keys"
        );
        // Verify visual mode dispatches `visual.yank` for y, Ctrl+C, and Cmd+C (not merely swallowing them like `q`).
        let mut visual_engine = KeyEngine::new(active_vim_mode_tables());
        visual_engine.set_mode(mode_code(InputMode::Visual)).unwrap();
        let mut stray_matches = Vec::new();
        assert!(visual_engine.feed(
            input::key_stroke_from_event(&q.key, q.code, q.modifiers),
            &mut |_, m| stray_matches.push(m.binding.invocation.command),
        ));
        assert!(
            stray_matches.is_empty(),
            "stray key `q` in visual mode must not match a command"
        );
        for (ev, label) in [
            (
                KeyboardEventData::new(Key::Character("y".to_string()), Code::KeyY, Modifiers::empty()),
                "y",
            ),
            (
                KeyboardEventData::new(Key::Character("c".to_string()), Code::KeyC, Modifiers::CONTROL),
                "Ctrl+C",
            ),
            (
                KeyboardEventData::new(Key::Character("c".to_string()), Code::KeyC, Modifiers::META),
                "Cmd+C",
            ),
        ] {
            let mut matches = Vec::new();
            assert!(
                visual_engine.feed(
                    input::key_stroke_from_event(&ev.key, ev.code, ev.modifiers),
                    &mut |_, m| matches.push(m.binding.invocation.command),
                ),
                "{label} must be consumed in visual mode"
            );
            assert_eq!(
                matches,
                vec!["visual.yank"],
                "{label} must dispatch visual.yank in visual mode"
            );
        }
    }

    #[test]
    fn pointer_lock_dom_fullscreen_and_canvas_focus_pass_3d_game_keys_through_vim() {
        let controller = KeymapController::standard();
        let tab = TabId(7);
        let mut model = BrowserModel {
            vim_mode_enabled: true,
            active_tab: Some(tab),
            input_mode: InputMode::Normal,
            ..BrowserModel::default()
        };

        let key =
            |ch: &str, code: Code, mods: Modifiers| KeyboardEventData::new(Key::Character(ch.to_string()), code, mods);
        let space = key(" ", Code::Space, Modifiers::empty());
        let key_w = key("w", Code::KeyW, Modifiers::empty());
        let key_s = key("s", Code::KeyS, Modifiers::empty());
        let key_j = key("j", Code::KeyJ, Modifiers::empty());
        let key_r = key("r", Code::KeyR, Modifiers::empty());
        let key_p = key("p", Code::KeyP, Modifiers::empty());
        let key_1 = key("1", Code::Digit1, Modifiers::empty());
        let ctrl_w = key("w", Code::KeyW, Modifiers::CONTROL);
        let ctrl_s = key("s", Code::KeyS, Modifiers::CONTROL);
        let ctrl_d = key("d", Code::KeyD, Modifiers::CONTROL);
        let ctrl_r = key("r", Code::KeyR, Modifiers::CONTROL);
        let ctrl_j = key("j", Code::KeyJ, Modifiers::CONTROL);
        let f11 = KeyboardEventData::new(Key::Named(NamedKey::F11), Code::F11, Modifiers::empty());
        let f12 = KeyboardEventData::new(Key::Named(NamedKey::F12), Code::F12, Modifiers::empty());
        let esc = KeyboardEventData::new(Key::Named(NamedKey::Escape), Code::Escape, Modifiers::empty());

        // Baseline: Vim Normal mode intercepts s (jump), r (reload), j (scroll), p (paste), Space (leader), 1 (count), Ctrl+W.
        assert!(controller.will_consume_key_down(&key_s, &model));
        assert!(controller.will_consume_key_down(&key_r, &model));
        assert!(controller.will_consume_key_down(&key_j, &model));
        assert!(controller.will_consume_key_down(&key_p, &model));
        assert!(controller.will_consume_key_down(&space, &model));
        assert!(controller.will_consume_key_down(&key_1, &model));
        assert!(controller.will_consume_key_down(&ctrl_w, &model));

        // 1. Pointer lock active (3D FPS): ALL game keys + Ctrl crouch chords pass straight through; F11/F12 stay browser-level.
        model.fullscreen.enter_pointer_lock(tab, "https://hazmobfps.io/");
        for ev in [
            &key_w, &key_s, &key_r, &key_j, &key_p, &space, &key_1, &ctrl_w, &ctrl_s, &ctrl_d, &ctrl_r,
        ] {
            assert!(
                !controller.will_consume_key_down(ev, &model),
                "pointer lock must pass {:?} straight to the 3D game",
                ev.code
            );
        }
        assert!(
            controller.will_consume_key_down(&f11, &model),
            "F11 still toggles fullscreen"
        );
        assert!(
            controller.will_consume_key_down(&f12, &model),
            "F12 still toggles devtools"
        );
        model.fullscreen.exit_pointer_lock();

        // 2. DOM fullscreen without pointer lock: plain Vim keys pass through while standard shortcuts remain active.
        model
            .fullscreen
            .enter_dom_fullscreen(tab, Some(1), "https://hazmobfps.io/", false);
        for ev in [&key_w, &key_s, &key_r, &key_j, &key_p, &space, &key_1] {
            assert!(
                !controller.will_consume_key_down(ev, &model),
                "DOM fullscreen must bypass hidden Vim engine for {:?}",
                ev.code
            );
        }
        assert!(controller.will_consume_key_down(&f11, &model));
        assert!(controller.will_consume_key_down(&ctrl_w, &model));
        model.fullscreen.exit_dom_fullscreen();

        // 3. Embedded interactive `<canvas>` focused (auto-Insert without text editing): WASD/Space/digits/Ctrl+J pass to game, Esc leaves to Normal.
        model.input_mode = InputMode::Insert;
        model.page_canvas_focused = true;
        model.page_editing = false;
        for ev in [&key_w, &key_s, &key_r, &key_j, &key_p, &space, &key_1, &ctrl_j] {
            assert!(
                !controller.will_consume_key_down(ev, &model),
                "focused game canvas must receive {:?}",
                ev.code
            );
        }
        assert!(
            controller.will_consume_key_down(&esc, &model),
            "Esc leaves interactive canvas Insert mode back to Normal mode"
        );
    }
}
