/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Freya's input events, as the input events of a page.

use freya::prelude::{Code, Key, Modifiers, MouseButton, NamedKey, TouchPhase, WheelSource};
use hub_protocol::{
    Web_DevicePixelPoint, Web_KeyEvent, Web_KeyEvent_Type, Web_MouseEvent, Web_MouseEvent_Type, Web_PinchEvent,
    Web_PointerInputData, Web_ScrollGesturePhase, Web_UIEvents_KeyCode as KeyCode,
    Web_UIEvents_KeyModifier as KeyModifier, Web_UIEvents_MouseButton as WebMouseButton, Web_WheelDeltaPrecision,
};
use std::time::{Duration, Instant};
use zendia_keymap::{KeyCode as MapKeyCode, KeyModifiers as MapModifiers, KeyStroke};

/// Translates a Freya keyboard event into a normalized [`KeyStroke`] for [`zendia_keymap`].
///
/// Pure modifier presses (Shift, Control, Alt, Meta, lock keys) return `None`.
pub fn key_stroke_from_event(key: &Key, code: Code, modifiers: Modifiers) -> Option<KeyStroke> {
    let mut map_modifiers = MapModifiers::NONE;
    // NB: AltGr reports Ctrl+Alt on some platforms; the character it produced is what the user typed.
    let alt_graph = modifiers.contains(Modifiers::ALT_GRAPH);
    if modifiers.contains(Modifiers::CONTROL) && !alt_graph {
        map_modifiers |= MapModifiers::CTRL;
    }
    if modifiers.contains(Modifiers::SHIFT) {
        map_modifiers |= MapModifiers::SHIFT;
    }
    if modifiers.contains(Modifiers::ALT) && !alt_graph {
        map_modifiers |= MapModifiers::ALT;
    }
    if modifiers.contains(Modifiers::META) {
        map_modifiers |= MapModifiers::SUPER;
    }

    // NB: Alt and Ctrl change the character on some layouts (Option+j is "∆" on macOS), so a chorded character key is
    //     the physical key: <A-j> means the j key.
    if map_modifiers.has_non_shift()
        && let Key::Character(text) = key
        && text.chars().count() == 1
        && let Some(ch) = physical_character(code)
    {
        return Some(KeyStroke::new(map_modifiers, MapKeyCode::Char(ch)));
    }

    // On X11/XKB, Ctrl+M/J/I/H/[ produce ASCII control characters that winit maps to NamedKey::Enter/Tab/Backspace/
    // Escape, and Ctrl/Cmd+Shift+] produces '}' or ASCII GS ('\x1d'). Recover the underlying character key from the
    // physical `Code` while preserving real Ctrl+Enter/Tab/etc.
    if map_modifiers.contains(MapModifiers::CTRL) {
        let recovered = match (key, code) {
            (Key::Named(NamedKey::Enter), Code::KeyM) => Some('m'),
            (Key::Named(NamedKey::Enter), Code::KeyJ) => Some('j'),
            (Key::Named(NamedKey::Tab), Code::KeyI) => Some('i'),
            (Key::Named(NamedKey::Backspace), Code::KeyH) => Some('h'),
            (Key::Named(NamedKey::Escape), Code::BracketLeft) => Some('['),
            (_, Code::BracketRight) => Some(']'),
            _ => None,
        };
        if let Some(ch) = recovered {
            return Some(KeyStroke::new(map_modifiers, MapKeyCode::Char(ch)));
        }
    } else if map_modifiers.contains(MapModifiers::SUPER) && code == Code::BracketRight {
        return Some(KeyStroke::new(map_modifiers, MapKeyCode::Char(']')));
    }

    let map_key = match key {
        Key::Character(text) => {
            let mut chars = text.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            match ch {
                // Some X11 layouts emit ASCII control characters (0x01..=0x1a) when Control is held (for example
                // Ctrl+M -> '\r' = 0x0d, Ctrl+I -> '\t' = 0x09). Check this before matching control whitespace so
                // letter chords with Control are never mistaken for Enter/Tab/Backspace.
                c if map_modifiers.contains(MapModifiers::CTRL) && ('\x01'..='\x1a').contains(&c) => {
                    MapKeyCode::Char((b'a' + (c as u8 - 1)) as char)
                }
                ' ' => MapKeyCode::Space,
                '\t' => MapKeyCode::Tab,
                '\r' | '\n' => MapKeyCode::Enter,
                '\x1b' => MapKeyCode::Escape,
                '\x08' => MapKeyCode::Backspace,
                '\x7f' => MapKeyCode::Delete,
                c => MapKeyCode::Char(c),
            }
        }
        Key::Named(named) => match named {
            NamedKey::Shift
            | NamedKey::Control
            | NamedKey::Alt
            | NamedKey::AltGraph
            | NamedKey::Meta
            | NamedKey::CapsLock
            | NamedKey::NumLock
            | NamedKey::ScrollLock => return None,
            NamedKey::Enter => MapKeyCode::Enter,
            NamedKey::Tab => MapKeyCode::Tab,
            NamedKey::Backspace => MapKeyCode::Backspace,
            NamedKey::Delete => MapKeyCode::Delete,
            NamedKey::Escape => MapKeyCode::Escape,
            NamedKey::ArrowUp => MapKeyCode::Up,
            NamedKey::ArrowDown => MapKeyCode::Down,
            NamedKey::ArrowLeft => MapKeyCode::Left,
            NamedKey::ArrowRight => MapKeyCode::Right,
            NamedKey::Home => MapKeyCode::Home,
            NamedKey::End => MapKeyCode::End,
            NamedKey::PageUp => MapKeyCode::PageUp,
            NamedKey::PageDown => MapKeyCode::PageDown,
            NamedKey::Insert => MapKeyCode::Insert,
            NamedKey::F1 => MapKeyCode::F(1),
            NamedKey::F2 => MapKeyCode::F(2),
            NamedKey::F3 => MapKeyCode::F(3),
            NamedKey::F4 => MapKeyCode::F(4),
            NamedKey::F5 => MapKeyCode::F(5),
            NamedKey::F6 => MapKeyCode::F(6),
            NamedKey::F7 => MapKeyCode::F(7),
            NamedKey::F8 => MapKeyCode::F(8),
            NamedKey::F9 => MapKeyCode::F(9),
            NamedKey::F10 => MapKeyCode::F(10),
            NamedKey::F11 => MapKeyCode::F(11),
            NamedKey::F12 => MapKeyCode::F(12),
            NamedKey::F13 => MapKeyCode::F(13),
            NamedKey::F14 => MapKeyCode::F(14),
            NamedKey::F15 => MapKeyCode::F(15),
            NamedKey::F16 => MapKeyCode::F(16),
            NamedKey::F17 => MapKeyCode::F(17),
            NamedKey::F18 => MapKeyCode::F(18),
            NamedKey::F19 => MapKeyCode::F(19),
            NamedKey::F20 => MapKeyCode::F(20),
            NamedKey::F21 => MapKeyCode::F(21),
            NamedKey::F22 => MapKeyCode::F(22),
            NamedKey::F23 => MapKeyCode::F(23),
            NamedKey::F24 => MapKeyCode::F(24),
            _ => return None,
        },
    };

    Some(KeyStroke::new(map_modifiers, map_key))
}

/// The letter or digit printed on a physical key, if it is one.
fn physical_character(code: Code) -> Option<char> {
    let ch = match code {
        Code::KeyA => 'a',
        Code::KeyB => 'b',
        Code::KeyC => 'c',
        Code::KeyD => 'd',
        Code::KeyE => 'e',
        Code::KeyF => 'f',
        Code::KeyG => 'g',
        Code::KeyH => 'h',
        Code::KeyI => 'i',
        Code::KeyJ => 'j',
        Code::KeyK => 'k',
        Code::KeyL => 'l',
        Code::KeyM => 'm',
        Code::KeyN => 'n',
        Code::KeyO => 'o',
        Code::KeyP => 'p',
        Code::KeyQ => 'q',
        Code::KeyR => 'r',
        Code::KeyS => 's',
        Code::KeyT => 't',
        Code::KeyU => 'u',
        Code::KeyV => 'v',
        Code::KeyW => 'w',
        Code::KeyX => 'x',
        Code::KeyY => 'y',
        Code::KeyZ => 'z',
        Code::Digit0 => '0',
        Code::Digit1 => '1',
        Code::Digit2 => '2',
        Code::Digit3 => '3',
        Code::Digit4 => '4',
        Code::Digit5 => '5',
        Code::Digit6 => '6',
        Code::Digit7 => '7',
        Code::Digit8 => '8',
        Code::Digit9 => '9',
        _ => return None,
    };
    Some(ch)
}

/// The modifiers held once a key event is done. A modifier key's own press does not report that modifier yet, and its
/// release still reports it, which would leave the mouse events after it without the modifier (an Alt+click on a
/// link, for Glance) or with it stuck.
pub fn modifiers_after_key(is_down: bool, key: &Key, mut modifiers: Modifiers) -> Modifiers {
    let modifier = match key {
        Key::Named(NamedKey::Shift) => Modifiers::SHIFT,
        Key::Named(NamedKey::Control) => Modifiers::CONTROL,
        Key::Named(NamedKey::Alt) => Modifiers::ALT,
        Key::Named(NamedKey::Meta) => Modifiers::META,
        _ => return modifiers,
    };
    if is_down {
        modifiers.insert(modifier);
    } else {
        modifiers.remove(modifier);
    }
    modifiers
}

pub fn key_modifiers(modifiers: Modifiers) -> KeyModifier {
    let mut result = KeyModifier::Mod_None;
    if modifiers.contains(Modifiers::ALT) {
        result = result | KeyModifier::Mod_Alt;
    }
    if modifiers.contains(Modifiers::CONTROL) {
        result = result | KeyModifier::Mod_Ctrl;
    }
    if modifiers.contains(Modifiers::SHIFT) {
        result = result | KeyModifier::Mod_Shift;
    }
    if modifiers.contains(Modifiers::META) {
        result = result | KeyModifier::Mod_Super;
    }
    result
}

fn key_code_for_character(character: char) -> KeyCode {
    match character.to_ascii_uppercase() {
        'A' => KeyCode::Key_A,
        'B' => KeyCode::Key_B,
        'C' => KeyCode::Key_C,
        'D' => KeyCode::Key_D,
        'E' => KeyCode::Key_E,
        'F' => KeyCode::Key_F,
        'G' => KeyCode::Key_G,
        'H' => KeyCode::Key_H,
        'I' => KeyCode::Key_I,
        'J' => KeyCode::Key_J,
        'K' => KeyCode::Key_K,
        'L' => KeyCode::Key_L,
        'M' => KeyCode::Key_M,
        'N' => KeyCode::Key_N,
        'O' => KeyCode::Key_O,
        'P' => KeyCode::Key_P,
        'Q' => KeyCode::Key_Q,
        'R' => KeyCode::Key_R,
        'S' => KeyCode::Key_S,
        'T' => KeyCode::Key_T,
        'U' => KeyCode::Key_U,
        'V' => KeyCode::Key_V,
        'W' => KeyCode::Key_W,
        'X' => KeyCode::Key_X,
        'Y' => KeyCode::Key_Y,
        'Z' => KeyCode::Key_Z,
        '0' => KeyCode::Key_0,
        '1' => KeyCode::Key_1,
        '2' => KeyCode::Key_2,
        '3' => KeyCode::Key_3,
        '4' => KeyCode::Key_4,
        '5' => KeyCode::Key_5,
        '6' => KeyCode::Key_6,
        '7' => KeyCode::Key_7,
        '8' => KeyCode::Key_8,
        '9' => KeyCode::Key_9,
        ' ' => KeyCode::Key_Space,
        ')' => KeyCode::Key_RightParen,
        '!' => KeyCode::Key_ExclamationPoint,
        '@' => KeyCode::Key_AtSign,
        '#' => KeyCode::Key_Hashtag,
        '$' => KeyCode::Key_Dollar,
        '%' => KeyCode::Key_Percent,
        '^' => KeyCode::Key_Circumflex,
        '&' => KeyCode::Key_Ampersand,
        '*' => KeyCode::Key_Asterisk,
        '(' => KeyCode::Key_LeftParen,
        '+' => KeyCode::Key_Plus,
        '-' => KeyCode::Key_Minus,
        '/' => KeyCode::Key_Slash,
        ',' => KeyCode::Key_Comma,
        '.' => KeyCode::Key_Period,
        ':' => KeyCode::Key_Colon,
        '"' => KeyCode::Key_DoubleQuote,
        '\'' => KeyCode::Key_Apostrophe,
        ';' => KeyCode::Key_Semicolon,
        '<' => KeyCode::Key_LessThan,
        '=' => KeyCode::Key_Equal,
        '>' => KeyCode::Key_GreaterThan,
        '?' => KeyCode::Key_QuestionMark,
        '[' => KeyCode::Key_LeftBracket,
        ']' => KeyCode::Key_RightBracket,
        '\\' => KeyCode::Key_Backslash,
        '_' => KeyCode::Key_Underscore,
        '{' => KeyCode::Key_LeftBrace,
        '}' => KeyCode::Key_RightBrace,
        '|' => KeyCode::Key_Pipe,
        '~' => KeyCode::Key_Tilde,
        '`' => KeyCode::Key_Backtick,
        _ => KeyCode::Key_Invalid,
    }
}

fn key_code_for_named_key(key: NamedKey, code: Code) -> KeyCode {
    match key {
        NamedKey::Backspace => KeyCode::Key_Backspace,
        NamedKey::Tab => KeyCode::Key_Tab,
        NamedKey::Enter => KeyCode::Key_Return,
        NamedKey::Shift if code == Code::ShiftRight => KeyCode::Key_RightShift,
        NamedKey::Shift => KeyCode::Key_LeftShift,
        NamedKey::Control if code == Code::ControlRight => KeyCode::Key_RightControl,
        NamedKey::Control => KeyCode::Key_LeftControl,
        NamedKey::Alt if code == Code::AltRight => KeyCode::Key_RightAlt,
        NamedKey::Alt => KeyCode::Key_LeftAlt,
        NamedKey::AltGraph => KeyCode::Key_AltGr,
        NamedKey::Meta if code == Code::MetaRight => KeyCode::Key_RightSuper,
        NamedKey::Meta => KeyCode::Key_LeftSuper,
        NamedKey::Pause => KeyCode::Key_PauseBreak,
        NamedKey::CapsLock => KeyCode::Key_CapsLock,
        NamedKey::Escape => KeyCode::Key_Escape,
        NamedKey::PageUp => KeyCode::Key_PageUp,
        NamedKey::PageDown => KeyCode::Key_PageDown,
        NamedKey::End => KeyCode::Key_End,
        NamedKey::Home => KeyCode::Key_Home,
        NamedKey::ArrowLeft => KeyCode::Key_Left,
        NamedKey::ArrowUp => KeyCode::Key_Up,
        NamedKey::ArrowRight => KeyCode::Key_Right,
        NamedKey::ArrowDown => KeyCode::Key_Down,
        NamedKey::PrintScreen => KeyCode::Key_PrintScreen,
        NamedKey::Delete => KeyCode::Key_Delete,
        NamedKey::Insert => KeyCode::Key_Insert,
        NamedKey::NumLock => KeyCode::Key_NumLock,
        NamedKey::ScrollLock => KeyCode::Key_ScrollLock,
        NamedKey::ContextMenu => KeyCode::Key_Menu,
        NamedKey::F1 => KeyCode::Key_F1,
        NamedKey::F2 => KeyCode::Key_F2,
        NamedKey::F3 => KeyCode::Key_F3,
        NamedKey::F4 => KeyCode::Key_F4,
        NamedKey::F5 => KeyCode::Key_F5,
        NamedKey::F6 => KeyCode::Key_F6,
        NamedKey::F7 => KeyCode::Key_F7,
        NamedKey::F8 => KeyCode::Key_F8,
        NamedKey::F9 => KeyCode::Key_F9,
        NamedKey::F10 => KeyCode::Key_F10,
        NamedKey::F11 => KeyCode::Key_F11,
        NamedKey::F12 => KeyCode::Key_F12,
        NamedKey::BrowserBack => KeyCode::Key_BrowserBack,
        NamedKey::BrowserForward => KeyCode::Key_BrowserForward,
        NamedKey::BrowserRefresh => KeyCode::Key_BrowserRefresh,
        NamedKey::BrowserStop => KeyCode::Key_BrowserStop,
        NamedKey::BrowserSearch => KeyCode::Key_BrowserSearch,
        NamedKey::BrowserFavorites => KeyCode::Key_BrowserFavorites,
        NamedKey::BrowserHome => KeyCode::Key_BrowserHome,
        NamedKey::AudioVolumeDown => KeyCode::Key_VolumeDown,
        NamedKey::AudioVolumeUp => KeyCode::Key_VolumeUp,
        NamedKey::AudioVolumeMute => KeyCode::Key_Mute,
        NamedKey::MediaPlayPause => KeyCode::Key_PlayPause,
        NamedKey::MediaTrackNext => KeyCode::Key_NextTrack,
        NamedKey::MediaTrackPrevious => KeyCode::Key_PreviousTrack,
        _ => KeyCode::Key_Invalid,
    }
}

fn is_keypad(code: Code) -> bool {
    matches!(
        code,
        Code::Numpad0
            | Code::Numpad1
            | Code::Numpad2
            | Code::Numpad3
            | Code::Numpad4
            | Code::Numpad5
            | Code::Numpad6
            | Code::Numpad7
            | Code::Numpad8
            | Code::Numpad9
            | Code::NumpadAdd
            | Code::NumpadSubtract
            | Code::NumpadMultiply
            | Code::NumpadDivide
            | Code::NumpadDecimal
            | Code::NumpadEnter
            | Code::NumpadEqual
    )
}

pub fn key_event(is_down: bool, key: &Key, code: Code, modifiers: Modifiers) -> Web_KeyEvent {
    let modifiers = modifiers_after_key(is_down, key, modifiers);
    let mut web_modifiers = key_modifiers(modifiers);
    if is_keypad(code) {
        web_modifiers = web_modifiers | KeyModifier::Mod_Keypad;
    }

    let (key_code, code_point) = match key {
        Key::Character(text) => {
            let character = text.chars().next().unwrap_or('\0');
            (key_code_for_character(character), character as u32)
        }
        // NB: Enter goes as '\n' everywhere, as it does from the Qt UI.
        Key::Named(NamedKey::Enter) => (KeyCode::Key_Return, '\n' as u32),
        Key::Named(NamedKey::Tab) => (KeyCode::Key_Tab, '\t' as u32),
        Key::Named(NamedKey::Backspace) => (KeyCode::Key_Backspace, 0x08),
        Key::Named(NamedKey::Escape) => (KeyCode::Key_Escape, 0x1B),
        Key::Named(NamedKey::Delete) => (KeyCode::Key_Delete, 0x7F),
        Key::Named(named) => (key_code_for_named_key(*named, code), 0),
    };

    // NB: A key that writes a character inserts it, unless a shortcut modifier makes it a command.
    let is_command = modifiers.contains(Modifiers::CONTROL) || modifiers.contains(Modifiers::META);
    let should_insert_text = is_down && matches!(key, Key::Character(_)) && !is_command;

    Web_KeyEvent {
        r#type: if is_down {
            Web_KeyEvent_Type::KeyDown
        } else {
            Web_KeyEvent_Type::KeyUp
        },
        key: key_code,
        physical_key: key_code,
        unmodified_key: key_code,
        modifiers: web_modifiers,
        code_point,
        repeat: false,
        should_insert_text,
        async_scroll_performed_default_action: false,
        user_input_scroll_count_with_nothing_to_scroll: None,
        id: 0,
        editing_commands: Vec::new(),
        native_editing_binding_resolved: false,
    }
}

pub fn mouse_button(button: MouseButton) -> WebMouseButton {
    match button {
        MouseButton::Left => WebMouseButton::Primary,
        MouseButton::Right => WebMouseButton::Secondary,
        MouseButton::Middle => WebMouseButton::Middle,
        MouseButton::Back => WebMouseButton::Backward,
        MouseButton::Forward => WebMouseButton::Forward,
        MouseButton::Other(_) => WebMouseButton::None,
    }
}

/// Translates Freya's wheel source and touch phase into Ladybird's [`Web_ScrollGesturePhase`].
///
/// Discrete line-stepped mouse wheels carry no gesture phase (`None`). Pixel-precision touchpad scrolls report
/// `Ongoing` while fingers are down (`Started`/`Moved`) and `Ended` when fingers lift (`Ended`/`Cancelled`).
pub fn scroll_gesture_phase(source: WheelSource, phase: TouchPhase) -> Web_ScrollGesturePhase {
    if matches!(source, WheelSource::Line) {
        return Web_ScrollGesturePhase::None;
    }
    match phase {
        TouchPhase::Started | TouchPhase::Moved => Web_ScrollGesturePhase::Ongoing,
        TouchPhase::Ended | TouchPhase::Cancelled => Web_ScrollGesturePhase::Ended,
    }
}

/// Builds a Ladybird [`Web_PinchEvent`] from a touchpad pinch step at device-pixel `position`.
pub fn pinch_event(
    position: Web_DevicePixelPoint,
    modifiers: KeyModifier,
    scale_delta: f64,
    continues_gesture: bool,
) -> Web_PinchEvent {
    Web_PinchEvent {
        position,
        modifiers,
        scale_delta,
        async_zoom_performed_default_action: false,
        wheel_event_was_dispatched: false,
        continues_gesture,
        id: 0,
    }
}

/// How long and how far apart two presses may be to make one double or triple click.
const MULTI_CLICK_INTERVAL: Duration = Duration::from_millis(500);
const MULTI_CLICK_DISTANCE: i32 = 4;

/// What the page needs to know of the mouse beyond each event: the buttons held down and the clicks in a row.
#[derive(Default)]
pub struct MouseState {
    pub buttons: WebMouseButton,
    pub modifiers: KeyModifier,
    last_press: Option<(Instant, Web_DevicePixelPoint, WebMouseButton)>,
    click_count: i32,
}

impl MouseState {
    fn event(
        &self,
        r#type: Web_MouseEvent_Type,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
        button: WebMouseButton,
    ) -> Web_MouseEvent {
        Web_MouseEvent {
            r#type,
            position,
            screen_position,
            button,
            buttons: self.buttons,
            modifiers: self.modifiers,
            wheel_delta_x: 0.0,
            wheel_delta_y: 0.0,
            wheel_tick_120ths_x: 0.0,
            wheel_tick_120ths_y: 0.0,
            wheel_delta_precision: Web_WheelDeltaPrecision::Discrete,
            scroll_gesture_phase: Web_ScrollGesturePhase::None,
            click_count: self.click_count,
            ends_middle_button_scroll: false,
            async_scroll_performed_default_action: false,
            id: 0,
            scrollbar_dragged_by_compositor: None,
            pointer_data: Web_PointerInputData { properties: None },
            wheel_gesture_mark: None,
            locked_pointer_movement: None,
        }
    }

    pub fn down(
        &mut self,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
        button: WebMouseButton,
    ) -> Web_MouseEvent {
        let now = Instant::now();
        let continues_clicks = self
            .last_press
            .as_ref()
            .is_some_and(|(at, last_position, last_button)| {
                *last_button == button
                    && now.duration_since(*at) <= MULTI_CLICK_INTERVAL
                    && (last_position.x - position.x).abs() <= MULTI_CLICK_DISTANCE
                    && (last_position.y - position.y).abs() <= MULTI_CLICK_DISTANCE
            });
        self.click_count = if continues_clicks { self.click_count + 1 } else { 1 };
        self.last_press = Some((now, position.clone(), button));
        self.buttons = self.buttons | button;
        self.event(Web_MouseEvent_Type::MouseDown, position, screen_position, button)
    }

    pub fn up(
        &mut self,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
        button: WebMouseButton,
    ) -> Web_MouseEvent {
        self.buttons = self.buttons & !button;
        self.event(Web_MouseEvent_Type::MouseUp, position, screen_position, button)
    }

    pub fn has_button(&self, button: WebMouseButton) -> bool {
        button != WebMouseButton::None && self.buttons.contains(button)
    }

    pub fn clear_button(&mut self, button: WebMouseButton) {
        self.buttons = self.buttons & !button;
    }

    pub fn pressed_buttons(&self) -> Vec<WebMouseButton> {
        [
            WebMouseButton::Primary,
            WebMouseButton::Secondary,
            WebMouseButton::Middle,
            WebMouseButton::Backward,
            WebMouseButton::Forward,
        ]
        .into_iter()
        .filter(|&button| self.buttons.contains(button))
        .collect()
    }

    pub fn moved(&self, position: Web_DevicePixelPoint, screen_position: Web_DevicePixelPoint) -> Web_MouseEvent {
        self.event(
            Web_MouseEvent_Type::MouseMove,
            position,
            screen_position,
            WebMouseButton::None,
        )
    }

    pub fn left(&mut self) -> Web_MouseEvent {
        self.event(
            Web_MouseEvent_Type::MouseLeave,
            Web_DevicePixelPoint { x: 0, y: 0 },
            Web_DevicePixelPoint { x: 0, y: 0 },
            WebMouseButton::None,
        )
    }

    /// A turn of the wheel or a swipe on a touchpad, matching Ladybird's `UI/Qt/WheelInput.cpp` and
    /// `Services/Compositor/Rust/src/input_event.rs`.
    ///
    /// Ladybird's Compositor and LibWeb expect `wheel_delta_x/y` in **CSS pixels** (never device pixels).
    /// Freya reports `Line` deltas multiplied by `53.0` per notch and `Pixel` deltas as winit physical pixels
    /// multiplied by `2.0`, positive toward the top/left of the page.
    #[allow(clippy::too_many_arguments)]
    pub fn wheel(
        &self,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
        delta_x: f64,
        delta_y: f64,
        source: WheelSource,
        phase: Web_ScrollGesturePhase,
        device_pixel_ratio: f64,
    ) -> Web_MouseEvent {
        #[cfg(target_os = "linux")]
        let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        #[cfg(not(target_os = "linux"))]
        let is_wayland = false;
        self.wheel_for_platform(
            position,
            screen_position,
            delta_x,
            delta_y,
            source,
            phase,
            device_pixel_ratio,
            is_wayland,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn wheel_for_platform(
        &self,
        position: Web_DevicePixelPoint,
        screen_position: Web_DevicePixelPoint,
        delta_x: f64,
        delta_y: f64,
        source: WheelSource,
        phase: Web_ScrollGesturePhase,
        device_pixel_ratio: f64,
        is_wayland: bool,
    ) -> Web_MouseEvent {
        const FREYA_PIXELS_PER_LINE: f64 = 53.0;
        const FREYA_TOUCHPAD_SPEED: f64 = 2.0;
        // Match `UI/Qt/WheelInput.cpp`: 3 lines of 40 CSS px per mouse wheel notch, 120 ticks per notch,
        // 40 CSS px per precise tick (3 units per CSS pixel), and 4x gain on Wayland touchpad axis units.
        const PIXELS_PER_NOTCH: f64 = 3.0 * 40.0;
        const PIXELS_PER_PRECISE_TICK: f64 = 40.0;
        const TICKS_PER_NOTCH: f64 = 120.0;
        const WAYLAND_TOUCHPAD_SCROLL_GAIN: f64 = 4.0;

        let dpr = if device_pixel_ratio.is_finite() && device_pixel_ratio > 0.0 {
            device_pixel_ratio
        } else {
            1.0
        };

        let mut event = self.event(
            Web_MouseEvent_Type::MouseWheel,
            position,
            screen_position,
            WebMouseButton::None,
        );
        event.scroll_gesture_phase = phase;
        match source {
            WheelSource::Line => {
                let notches_x = -delta_x / FREYA_PIXELS_PER_LINE;
                let notches_y = -delta_y / FREYA_PIXELS_PER_LINE;
                event.wheel_delta_x = notches_x * PIXELS_PER_NOTCH;
                event.wheel_delta_y = notches_y * PIXELS_PER_NOTCH;
                event.wheel_tick_120ths_x = notches_x * TICKS_PER_NOTCH;
                event.wheel_tick_120ths_y = notches_y * TICKS_PER_NOTCH;
                event.wheel_delta_precision = Web_WheelDeltaPrecision::Discrete;
            }
            _ => {
                // Undo Freya's 2x touchpad speed modifier and winit's `PhysicalPosition` scale factor
                // to recover logical CSS pixels; apply Ladybird's Wayland touchpad gain on Wayland.
                let gain = if is_wayland { WAYLAND_TOUCHPAD_SCROLL_GAIN } else { 1.0 };
                let scale = gain / (FREYA_TOUCHPAD_SPEED * dpr);
                event.wheel_delta_x = -delta_x * scale;
                event.wheel_delta_y = -delta_y * scale;
                event.wheel_tick_120ths_x = event.wheel_delta_x * (TICKS_PER_NOTCH / PIXELS_PER_PRECISE_TICK);
                event.wheel_tick_120ths_y = event.wheel_delta_y * (TICKS_PER_NOTCH / PIXELS_PER_PRECISE_TICK);
                event.wheel_delta_precision = Web_WheelDeltaPrecision::Precise;
            }
        }
        #[cfg(not(target_os = "macos"))]
        if (event.modifiers.0 & KeyModifier::Mod_Shift.0) != 0 && event.wheel_delta_x == 0.0 {
            std::mem::swap(&mut event.wheel_delta_x, &mut event.wheel_delta_y);
            std::mem::swap(&mut event.wheel_tick_120ths_x, &mut event.wheel_tick_120ths_y);
        }
        event
    }
}

/// Builds a discrete CSS-pixel wheel scroll event for Vim keyboard scroll motions
/// (`j`/`k`/`h`/`l`/`C-d`/`C-u`/`C-f`/`C-b`).
///
/// Sending this directly to Ladybird's compositor uses its native `ScrollAnimationKind::Wheel` path
/// with velocity-preserving `retarget_user_scroll`, so single taps glide smoothly and held/spammed
/// keys accelerate seamlessly without velocity resets, dropped presses, JS rAF loops, or layout reads.
/// Modifiers are explicitly cleared (`Mod_None`) so holding `Ctrl` for `C-d`/`C-u`/`C-f`/`C-b` is
/// never misinterpreted as `Ctrl+wheel` browser zoom.
pub fn keyboard_scroll_wheel_event(
    viewport_device_size: (i32, i32),
    delta_css_x: f64,
    delta_css_y: f64,
) -> Web_MouseEvent {
    let center = Web_DevicePixelPoint {
        x: viewport_device_size.0.max(0) / 2,
        y: viewport_device_size.1.max(0) / 2,
    };
    Web_MouseEvent {
        r#type: Web_MouseEvent_Type::MouseWheel,
        position: center.clone(),
        screen_position: center,
        button: WebMouseButton::None,
        buttons: WebMouseButton::None,
        modifiers: KeyModifier::Mod_None,
        wheel_delta_x: delta_css_x,
        wheel_delta_y: delta_css_y,
        wheel_tick_120ths_x: delta_css_x,
        wheel_tick_120ths_y: delta_css_y,
        wheel_delta_precision: Web_WheelDeltaPrecision::Discrete,
        scroll_gesture_phase: Web_ScrollGesturePhase::None,
        click_count: 0,
        ends_middle_button_scroll: false,
        async_scroll_performed_default_action: false,
        id: 0,
        scrollbar_dragged_by_compositor: None,
        pointer_data: Web_PointerInputData { properties: None },
        wheel_gesture_mark: None,
        locked_pointer_movement: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_gesture_phase_maps_wheel_sources_and_phases() {
        assert_eq!(
            scroll_gesture_phase(WheelSource::Line, TouchPhase::Started),
            Web_ScrollGesturePhase::None
        );
        assert_eq!(
            scroll_gesture_phase(WheelSource::Line, TouchPhase::Ended),
            Web_ScrollGesturePhase::None
        );
        assert_eq!(
            scroll_gesture_phase(WheelSource::Pixel, TouchPhase::Started),
            Web_ScrollGesturePhase::Ongoing
        );
        assert_eq!(
            scroll_gesture_phase(WheelSource::Pixel, TouchPhase::Moved),
            Web_ScrollGesturePhase::Ongoing
        );
        assert_eq!(
            scroll_gesture_phase(WheelSource::Pixel, TouchPhase::Ended),
            Web_ScrollGesturePhase::Ended
        );
        assert_eq!(
            scroll_gesture_phase(WheelSource::Pixel, TouchPhase::Cancelled),
            Web_ScrollGesturePhase::Ended
        );
    }

    #[test]
    fn mouse_wheel_matches_ladybird_css_pixel_units_and_ticks() {
        let mut mouse = MouseState::default();
        let pt = Web_DevicePixelPoint { x: 100, y: 200 };

        // Discrete mouse wheel notch is always 120 CSS px and 120 ticks regardless of DPR.
        let discrete = mouse.wheel_for_platform(
            pt.clone(),
            pt.clone(),
            0.0,
            -53.0,
            WheelSource::Line,
            scroll_gesture_phase(WheelSource::Line, TouchPhase::Moved),
            2.0,
            false,
        );
        assert_eq!(discrete.wheel_delta_precision, Web_WheelDeltaPrecision::Discrete);
        assert_eq!(discrete.scroll_gesture_phase, Web_ScrollGesturePhase::None);
        assert!((discrete.wheel_delta_y - 120.0).abs() < 1e-6);
        assert!((discrete.wheel_tick_120ths_y - 120.0).abs() < 1e-6);

        // Non-Wayland touchpad: Freya reports 2x winit physical pixels; dividing by 2*dpr yields CSS px,
        // and precise tick_120ths is 3 units per CSS pixel (120 / 40).
        let touchpad = mouse.wheel_for_platform(
            pt.clone(),
            pt.clone(),
            24.0,
            0.0,
            WheelSource::Pixel,
            scroll_gesture_phase(WheelSource::Pixel, TouchPhase::Moved),
            2.0,
            false,
        );
        assert_eq!(touchpad.wheel_delta_precision, Web_WheelDeltaPrecision::Precise);
        assert_eq!(touchpad.scroll_gesture_phase, Web_ScrollGesturePhase::Ongoing);
        assert!((touchpad.wheel_delta_x - -6.0).abs() < 1e-6);
        assert!((touchpad.wheel_tick_120ths_x - -18.0).abs() < 1e-6);

        // Wayland touchpad: applies Ladybird's 4x axis gain in CSS pixels (same across 1x and 2x DPR).
        let wayland_1x = mouse.wheel_for_platform(
            pt.clone(),
            pt.clone(),
            0.0,
            -2.0 * 10.0, // 10 logical Wayland units * FREYA_TOUCHPAD_SPEED (2.0) * 1.0 DPR
            WheelSource::Pixel,
            scroll_gesture_phase(WheelSource::Pixel, TouchPhase::Moved),
            1.0,
            true,
        );
        let wayland_2x = mouse.wheel_for_platform(
            pt.clone(),
            pt.clone(),
            0.0,
            -2.0 * 10.0 * 2.0, // 10 logical Wayland units * FREYA_TOUCHPAD_SPEED (2.0) * 2.0 DPR
            WheelSource::Pixel,
            scroll_gesture_phase(WheelSource::Pixel, TouchPhase::Moved),
            2.0,
            true,
        );
        assert!((wayland_1x.wheel_delta_y - 40.0).abs() < 1e-6);
        assert!((wayland_2x.wheel_delta_y - 40.0).abs() < 1e-6);
        assert!((wayland_2x.wheel_tick_120ths_y - 120.0).abs() < 1e-6);

        // Shift + vertical wheel transposes to horizontal on non-macOS (matching UI/Qt/WheelInput.cpp).
        #[cfg(not(target_os = "macos"))]
        {
            mouse.modifiers = KeyModifier::Mod_Shift;
            let shifted = mouse.wheel_for_platform(
                pt.clone(),
                pt,
                0.0,
                -53.0,
                WheelSource::Line,
                scroll_gesture_phase(WheelSource::Line, TouchPhase::Moved),
                1.0,
                false,
            );
            assert!((shifted.wheel_delta_x - 120.0).abs() < 1e-6);
            assert_eq!(shifted.wheel_delta_y, 0.0);
            assert!((shifted.wheel_tick_120ths_x - 120.0).abs() < 1e-6);
        }
    }

    #[test]
    fn pinch_event_preserves_position_modifiers_and_continuation() {
        let ev = pinch_event(
            Web_DevicePixelPoint { x: 320, y: 240 },
            KeyModifier::Mod_Ctrl,
            0.12,
            true,
        );
        assert_eq!(ev.position.x, 320);
        assert_eq!(ev.position.y, 240);
        assert_eq!(ev.modifiers, KeyModifier::Mod_Ctrl);
        assert!((ev.scale_delta - 0.12).abs() < 1e-9);
        assert!(ev.continues_gesture);
    }

    #[test]
    fn keyboard_scroll_wheel_event_uses_discrete_compositor_scroll_without_modifiers() {
        let ev = keyboard_scroll_wheel_event((1920, 1080), 0.0, 450.0);
        assert_eq!(ev.r#type, Web_MouseEvent_Type::MouseWheel);
        assert_eq!(ev.position.x, 960);
        assert_eq!(ev.position.y, 540);
        assert_eq!(ev.modifiers, KeyModifier::Mod_None);
        assert_eq!(ev.wheel_delta_precision, Web_WheelDeltaPrecision::Discrete);
        assert_eq!(ev.scroll_gesture_phase, Web_ScrollGesturePhase::None);
        assert!((ev.wheel_delta_y - 450.0).abs() < 1e-6);
        assert!((ev.wheel_tick_120ths_y - 450.0).abs() < 1e-6);
    }
}
