/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The Gamepad API's gamepads: the Hub asks the UI for the system's gamepads (`gamepad_start`), which gilrs reads
//! (evdev on Linux), with the standard mapping's buttons and axes. Connections and disconnections are reported as they
//! happen; states, at 60 Hz while a page polls (`gamepad_set_polling`). Rumble goes to the pad's force feedback.

use crate::hub;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::ipc_types::{
    Web_Gamepad_GamepadDescription, Web_Gamepad_GamepadInputDescriptor, Web_Gamepad_GamepadState,
};
use libipc_rust::wire::Utf8String;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

enum GamepadCommand {
    SetPolling(bool),
    Rumble {
        handle: u32,
        strong: u16,
        weak: u16,
        duration_ms: u32,
    },
}

fn commands() -> &'static OnceLock<Sender<GamepadCommand>> {
    static COMMANDS: OnceLock<Sender<GamepadCommand>> = OnceLock::new();
    &COMMANDS
}

// https://w3c.github.io/gamepad/#remapping: the standard gamepad's buttons, in order.
const STANDARD_BUTTONS: [gilrs::Button; 17] = [
    gilrs::Button::South,
    gilrs::Button::East,
    gilrs::Button::West,
    gilrs::Button::North,
    gilrs::Button::LeftTrigger,
    gilrs::Button::RightTrigger,
    gilrs::Button::LeftTrigger2,
    gilrs::Button::RightTrigger2,
    gilrs::Button::Select,
    gilrs::Button::Start,
    gilrs::Button::LeftThumb,
    gilrs::Button::RightThumb,
    gilrs::Button::DPadUp,
    gilrs::Button::DPadDown,
    gilrs::Button::DPadLeft,
    gilrs::Button::DPadRight,
    gilrs::Button::Mode,
];

// The standard gamepad's axes: the sticks, with up and left negative.
const STANDARD_AXES: [(gilrs::Axis, bool); 4] = [
    (gilrs::Axis::LeftStickX, false),
    (gilrs::Axis::LeftStickY, true),
    (gilrs::Axis::RightStickX, false),
    (gilrs::Axis::RightStickY, true),
];

const LOGICAL_MAXIMUM: i16 = i16::MAX;

fn description(handle: u32, gamepad: &gilrs::Gamepad<'_>) -> Web_Gamepad_GamepadDescription {
    let descriptor = |index: usize, minimum: i16| Web_Gamepad_GamepadInputDescriptor {
        canonical_index: Some(index as u32),
        logical_minimum: minimum,
        logical_maximum: LOGICAL_MAXIMUM,
    };
    Web_Gamepad_GamepadDescription {
        handle,
        id: Utf8String::from(gamepad.name()),
        has_standard_mapping: true,
        supports_dual_rumble: gamepad.is_ff_supported(),
        supports_trigger_rumble: false,
        axes: (0..STANDARD_AXES.len())
            .map(|index| descriptor(index, -LOGICAL_MAXIMUM))
            .collect(),
        buttons: (0..STANDARD_BUTTONS.len()).map(|index| descriptor(index, 0)).collect(),
    }
}

fn state(handle: u32, gamepad: &gilrs::Gamepad<'_>) -> Web_Gamepad_GamepadState {
    let scale = |value: f32| (value.clamp(-1.0, 1.0) * f32::from(LOGICAL_MAXIMUM)).round() as i16;
    Web_Gamepad_GamepadState {
        handle,
        axis_values: STANDARD_AXES
            .iter()
            .map(|(axis, inverted)| {
                let value = gamepad.value(*axis);
                scale(if *inverted { -value } else { value })
            })
            .collect(),
        button_values: STANDARD_BUTTONS
            .iter()
            .map(|button| match gamepad.button_data(*button) {
                Some(data) => scale(data.value()),
                None => 0,
            })
            .collect(),
    }
}

/// Starts reading the system's gamepads (`gamepad_start`). A run that ignores them (tests) reports none.
pub fn start(ignore_system_gamepads: bool) {
    if ignore_system_gamepads || commands().get().is_some() {
        return;
    }
    let (sender, receiver) = mpsc::channel::<GamepadCommand>();
    if commands().set(sender).is_err() {
        return;
    }
    std::thread::Builder::new()
        .name("zendia-gamepads".to_string())
        .spawn(move || {
            let Ok(mut gilrs) = gilrs::GilrsBuilder::new().set_update_state(true).build() else {
                eprintln!("zendia: gamepads are not available");
                return;
            };
            let mut next_handle = 1u32;
            let mut handles: HashMap<gilrs::GamepadId, u32> = HashMap::new();
            let mut last_states: HashMap<u32, Web_Gamepad_GamepadState> = HashMap::new();
            let mut polling = false;
            let mut effects: Vec<gilrs::ff::Effect> = Vec::new();

            let mut connect = |gilrs: &gilrs::Gilrs,
                               id: gilrs::GamepadId,
                               handles: &mut HashMap<gilrs::GamepadId, u32>,
                               last_states: &mut HashMap<u32, Web_Gamepad_GamepadState>| {
                let gamepad = gilrs.gamepad(id);
                let handle = next_handle;
                next_handle += 1;
                handles.insert(id, handle);
                let current = state(handle, &gamepad);
                last_states.insert(handle, current.clone());
                hub::connection().post_or_log(server::GamepadConnected {
                    description: description(handle, &gamepad),
                    state: current,
                });
            };
            let connected: Vec<gilrs::GamepadId> = gilrs.gamepads().map(|(id, _)| id).collect();
            for id in connected {
                connect(&gilrs, id, &mut handles, &mut last_states);
            }

            let handle_command = |command: GamepadCommand,
                                  polling: &mut bool,
                                  gilrs: &mut gilrs::Gilrs,
                                  handles: &HashMap<gilrs::GamepadId, u32>,
                                  effects: &mut Vec<gilrs::ff::Effect>| {
                match command {
                    GamepadCommand::SetPolling(value) => *polling = value,
                    GamepadCommand::Rumble {
                        handle,
                        strong,
                        weak,
                        duration_ms,
                    } => {
                        let Some(id) = handles.iter().find(|(_, h)| **h == handle).map(|(id, _)| *id) else {
                            return;
                        };
                        let duration = gilrs::ff::Ticks::from_ms(duration_ms);
                        let effect = gilrs::ff::EffectBuilder::new()
                            .add_effect(gilrs::ff::BaseEffect {
                                kind: gilrs::ff::BaseEffectType::Strong { magnitude: strong },
                                scheduling: gilrs::ff::Replay {
                                    play_for: duration,
                                    ..Default::default()
                                },
                                envelope: Default::default(),
                            })
                            .add_effect(gilrs::ff::BaseEffect {
                                kind: gilrs::ff::BaseEffectType::Weak { magnitude: weak },
                                scheduling: gilrs::ff::Replay {
                                    play_for: duration,
                                    ..Default::default()
                                },
                                envelope: Default::default(),
                            })
                            .gamepads(&[id])
                            .finish(gilrs);
                        if let Ok(effect) = effect {
                            let _ = effect.play();
                            effects.push(effect);
                            if effects.len() > 8 {
                                effects.remove(0);
                            }
                        }
                    }
                }
            };

            loop {
                if !polling {
                    // Zero wakeups/sec when no page is polling gamepads: park on the command channel
                    // instead of waking every 100 ms in `gilrs.next_event_blocking`.
                    let Ok(command) = receiver.recv() else {
                        break;
                    };
                    handle_command(command, &mut polling, &mut gilrs, &handles, &mut effects);
                }
                for command in receiver.try_iter() {
                    handle_command(command, &mut polling, &mut gilrs, &handles, &mut effects);
                }
                if !polling {
                    continue;
                }

                // Keep 60 Hz polling while a page actively polls connected gamepads, and 20 Hz while
                // waiting for a controller to be plugged in. Drain any connect/disconnect events queued
                // while parked first.
                let wait = if !handles.is_empty() {
                    Duration::from_millis(16)
                } else {
                    Duration::from_millis(50)
                };
                let mut process_event =
                    |event: gilrs::Event,
                     gilrs: &gilrs::Gilrs,
                     handles: &mut HashMap<gilrs::GamepadId, u32>,
                     last_states: &mut HashMap<u32, Web_Gamepad_GamepadState>| {
                        match event.event {
                            gilrs::EventType::Connected => {
                                if !handles.contains_key(&event.id) {
                                    connect(gilrs, event.id, handles, last_states);
                                }
                            }
                            gilrs::EventType::Disconnected => {
                                if let Some(handle) = handles.remove(&event.id) {
                                    last_states.remove(&handle);
                                    hub::connection().post_or_log(server::GamepadDisconnected { handle });
                                }
                            }
                            _ => {}
                        }
                    };
                if let Some(first) = gilrs.next_event_blocking(Some(wait)) {
                    process_event(first, &gilrs, &mut handles, &mut last_states);
                    while let Some(event) = gilrs.next_event() {
                        process_event(event, &gilrs, &mut handles, &mut last_states);
                    }
                }

                if polling {
                    let mut changed = Vec::new();
                    for (id, handle) in &handles {
                        let current = state(*handle, &gilrs.gamepad(*id));
                        if last_states.get(handle) != Some(&current) {
                            last_states.insert(*handle, current.clone());
                            changed.push(current);
                        }
                    }
                    if !changed.is_empty() {
                        hub::connection().post_or_log(server::GamepadStatesChanged { states: changed });
                    }
                }
            }
        })
        .ok();
}

/// `gamepad_set_polling`: a page reads the gamepads (or no longer does).
pub fn set_polling(polling: bool) {
    if let Some(sender) = commands().get() {
        let _ = sender.send(GamepadCommand::SetPolling(polling));
    }
}

/// `gamepad_rumble`: a page's `vibrationActuator.playEffect("dual-rumble")`.
pub fn rumble(handle: u32, strong: u16, weak: u16, duration_ms: u32) {
    if let Some(sender) = commands().get() {
        let _ = sender.send(GamepadCommand::Rumble {
            handle,
            strong,
            weak,
            duration_ms,
        });
    }
}
