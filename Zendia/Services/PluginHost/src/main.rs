/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! PluginHost: Runs one plugin in its sandbox, with only the capabilities the user approved.
//!
//! A plugin is a folder with `plugin.json` (its id, name, version, author, description, capabilities and entry script)
//! and a Luau script, which runs in Luau's sandbox (no files, processes or network; `print` goes to the log). The
//! script reaches the browser through the `zendia` table alone, and each part of it needs its capability:
//!
//! | Call | Capability |
//! | --- | --- |
//! | `zendia.command(name, title, fn)`: a command in the palette, keymaps and panels (`plugin.run`) | `commands` |
//! | `zendia.keymap(mode, keys, name)`: a key for one of its commands | `keymaps` |
//! | `zendia.invoke(command, args)`: runs a browser command, returns its result | `browser` |
//! | `zendia.toast(text)` | `notify` |
//! | `zendia.panel(ui)`: the plugin's side panel, a declared UI tree (`zendia_module_api::ui::UiNode`) | `panel` |
//! | `zendia.on(event, fn)`: `page_loaded`, `tab_activated` | `events` |
//! | `zendia.storage.get(key)`, `zendia.storage.set(key, value)`: the plugin's own JSON store | `storage` |
//!
//! The UI process holds the approved capabilities and checks them again. See `Zendia/Documentation/Architecture.md`,
//! "Plugins".

#[macro_use]
extern crate zendia_print;

use mlua::{Function, Lua, LuaSerdeExt, RegistryKey, Table, Value as LuaValue};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;
use zendia_service::{ENV_UI_SOCKET_FD, Frame, FrameKind, ServiceConnection, take_inherited_stream};

pub const SERVICE_NAME: &str = "plugin-host";
pub const PROTOCOL_VERSION: u32 = 1;

struct Plugin {
    id: String,
    capabilities: HashSet<String>,
    data_path: PathBuf,
}

struct State {
    commands: HashMap<String, RegistryKey>,
    handlers: HashMap<String, Vec<RegistryKey>>,
}

fn load_manifest(dir: &Path) -> Result<(Value, String), String> {
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("plugin.json")).map_err(|error| format!("plugin.json: {error}"))?,
    )
    .map_err(|error| format!("plugin.json: {error}"))?;
    let entry = manifest.get("entry").and_then(Value::as_str).unwrap_or("main.luau");
    if entry.contains("..")
        || entry.starts_with('/')
        || entry.starts_with('\\')
        || entry.contains(':')
        || Path::new(entry).is_absolute()
    {
        return Err("the entry script must be inside the plugin".to_string());
    }
    let script = std::fs::read_to_string(dir.join(entry)).map_err(|error| format!("{entry}: {error}"))?;
    Ok((manifest, script))
}

/// JSON as Lua, with null as `nil` (not mlua's null sentinel), so `zendia.storage.get(key) or default` works.
fn to_lua(lua: &Lua, value: &Value) -> mlua::Result<LuaValue> {
    lua.to_value_with(
        value,
        mlua::SerializeOptions::new()
            .serialize_none_to_null(false)
            .serialize_unit_to_null(false),
    )
}

fn load_store(path: &Path) -> serde_json::Map<String, Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let (Some(plugin_dir), Some(data_dir)) = (args.next(), args.next()) else {
        eprintln!("zendia-plugin-host: usage: zendia-plugin-host <plugin folder> <data folder>");
        return ExitCode::FAILURE;
    };
    let ui_stream = match take_inherited_stream(ENV_UI_SOCKET_FD) {
        Ok(stream) => stream,
        Err(error) => {
            eprintln!("zendia-plugin-host: {error}");
            return ExitCode::FAILURE;
        }
    };
    match run(Path::new(&plugin_dir), Path::new(&data_dir), ui_stream) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("zendia-plugin-host: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(plugin_dir: &Path, data_dir: &Path, ui_stream: zendia_service::IpcStream) -> Result<(), String> {
    let (manifest, script) = load_manifest(plugin_dir)?;
    let plugin = Rc::new(Plugin {
        id: manifest
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        capabilities: manifest
            .get("capabilities")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default(),
        data_path: data_dir.join("storage.json"),
    });

    // The UI process's requests and events go to the Lua thread, which alone touches the script.
    let (incoming_sender, incoming) = mpsc::channel::<Frame>();
    let (closed_sender, closed) = mpsc::channel::<()>();
    let connection: Arc<ServiceConnection> = ServiceConnection::start(
        ui_stream,
        "plugin-host-ui",
        move |frame| {
            let _ = incoming_sender.send(frame);
        },
        move || {
            let _ = closed_sender.send(());
        },
    )
    .map_err(|error| error.to_string())?;

    let lua = Lua::new();
    let state = Rc::new(RefCell::new(State {
        commands: HashMap::new(),
        handlers: HashMap::new(),
    }));
    install_api(&lua, &plugin, &state, &connection).map_err(|error| error.to_string())?;
    // Luau's sandbox: the libraries and the `zendia` table are read-only, and the script gets globals of its own.
    lua.sandbox(true).map_err(|error| error.to_string())?;

    // The handshake comes first; then the script runs, and what it registers goes to the UI process.
    let mut started = false;
    loop {
        if closed.try_recv().is_ok() {
            return Ok(());
        }
        let frame = match incoming.recv_timeout(Duration::from_millis(200)) {
            Ok(frame) => frame,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        };
        let op = frame.op().unwrap_or_default().to_string();
        let reply = |data: Result<Value, String>| {
            if frame.kind != FrameKind::Request {
                return;
            }
            let _ = connection.send(&match data {
                Ok(data) => Frame::response_ok(frame.id, data),
                Err(error) => Frame::response_err(frame.id, error),
            });
        };
        match op.as_str() {
            "hello" => {
                reply(Ok(
                    json!({ "service": SERVICE_NAME, "protocolVersion": PROTOCOL_VERSION, "plugin": plugin.id }),
                ));
                if !started {
                    started = true;
                    if let Err(error) = lua.load(&script).set_name("main").exec() {
                        let _ = connection.send_event(json!({ "op": "error", "message": error.to_string() }));
                    }
                }
            }
            "run_command" => {
                let name = frame
                    .json
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let args = frame.json.get("args").cloned().unwrap_or(Value::Null);
                let function = state
                    .borrow()
                    .commands
                    .get(&name)
                    .and_then(|key| lua.registry_value::<Function>(key).ok());
                let result = match function {
                    Some(function) => to_lua(&lua, &args)
                        .and_then(|args| function.call::<LuaValue>(args))
                        .and_then(|value| lua.from_value::<Value>(value))
                        .map_err(|error| error.to_string()),
                    None => Err(format!("no command {name}")),
                };
                if let Err(error) = &result {
                    let _ = connection.send_event(json!({ "op": "error", "message": error }));
                }
                reply(result);
            }
            "event" => {
                let name = frame
                    .json
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let data = frame.json.get("data").cloned().unwrap_or(Value::Null);
                let handlers: Vec<Function> = state
                    .borrow()
                    .handlers
                    .get(&name)
                    .map(|keys| {
                        keys.iter()
                            .filter_map(|key| lua.registry_value::<Function>(key).ok())
                            .collect()
                    })
                    .unwrap_or_default();
                for handler in handlers {
                    if let Err(error) = to_lua(&lua, &data).and_then(|data| handler.call::<()>(data)) {
                        let _ = connection.send_event(json!({ "op": "error", "message": error.to_string() }));
                    }
                }
                reply(Ok(Value::Null));
            }
            _ => reply(Err(format!("unknown operation {op}"))),
        }
    }
}

fn install_api(
    lua: &Lua,
    plugin: &Rc<Plugin>,
    state: &Rc<RefCell<State>>,
    connection: &Arc<ServiceConnection>,
) -> mlua::Result<()> {
    let zendia: Table = lua.create_table()?;
    let require = |capability: &'static str| {
        let plugin = Rc::clone(plugin);
        move || -> mlua::Result<()> {
            if plugin.capabilities.contains(capability) {
                Ok(())
            } else {
                Err(mlua::Error::runtime(format!("the plugin may not use `{capability}`")))
            }
        }
    };
    let send = {
        let connection = Arc::clone(connection);
        move |json: Value| -> mlua::Result<Value> {
            let reply = connection
                .request_sync(json, Vec::new(), Duration::from_secs(15))
                .map_err(|error| mlua::Error::runtime(error.to_string()))?;
            if reply.json.get("ok").and_then(Value::as_bool) != Some(true) {
                let message = reply
                    .json
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("refused")
                    .to_string();
                return Err(mlua::Error::runtime(message));
            }
            Ok(reply.json.get("data").cloned().unwrap_or(Value::Null))
        }
    };

    {
        let check = require("commands");
        let state = Rc::clone(state);
        let send = send.clone();
        zendia.set(
            "command",
            lua.create_function(move |lua, (name, title, function): (String, String, Function)| {
                check()?;
                state
                    .borrow_mut()
                    .commands
                    .insert(name.clone(), lua.create_registry_value(function)?);
                send(json!({ "op": "register_command", "name": name, "title": title }))?;
                Ok(())
            })?,
        )?;
    }
    {
        let check = require("keymaps");
        let send = send.clone();
        zendia.set(
            "keymap",
            lua.create_function(move |_, (mode, keys, name): (String, String, String)| {
                check()?;
                send(json!({ "op": "keymap", "mode": mode, "keys": keys, "command": name }))?;
                Ok(())
            })?,
        )?;
    }
    {
        let check = require("browser");
        let send = send.clone();
        zendia.set(
            "invoke",
            lua.create_function(move |lua, (command, args): (String, Option<LuaValue>)| {
                check()?;
                let args: Value = match args {
                    Some(args) => lua.from_value(args)?,
                    None => json!({}),
                };
                let result = send(json!({ "op": "invoke", "command": command, "args": args }))?;
                to_lua(lua, &result)
            })?,
        )?;
    }
    {
        let check = require("notify");
        let send = send.clone();
        zendia.set(
            "toast",
            lua.create_function(move |_, text: String| {
                check()?;
                send(json!({ "op": "toast", "text": text }))?;
                Ok(())
            })?,
        )?;
    }
    {
        let check = require("panel");
        let send = send.clone();
        zendia.set(
            "panel",
            lua.create_function(move |lua, ui: LuaValue| {
                check()?;
                let ui: Value = lua.from_value(ui)?;
                send(json!({ "op": "panel", "ui": ui }))?;
                Ok(())
            })?,
        )?;
    }
    {
        let check = require("events");
        let state = Rc::clone(state);
        let send = send.clone();
        zendia.set(
            "on",
            lua.create_function(move |lua, (event, function): (String, Function)| {
                check()?;
                let first = !state.borrow().handlers.contains_key(&event);
                state
                    .borrow_mut()
                    .handlers
                    .entry(event.clone())
                    .or_default()
                    .push(lua.create_registry_value(function)?);
                if first {
                    send(json!({ "op": "subscribe", "event": event }))?;
                }
                Ok(())
            })?,
        )?;
    }
    {
        let storage = lua.create_table()?;
        let check = require("storage");
        let path = plugin.data_path.clone();
        storage.set(
            "get",
            lua.create_function(move |lua, key: String| {
                check()?;
                let store = load_store(&path);
                to_lua(lua, store.get(&key).unwrap_or(&Value::Null))
            })?,
        )?;
        let check = require("storage");
        let path = plugin.data_path.clone();
        storage.set(
            "set",
            lua.create_function(move |lua, (key, value): (String, LuaValue)| {
                check()?;
                let mut store = load_store(&path);
                let value: Value = lua.from_value(value)?;
                if value.is_null() {
                    store.remove(&key);
                } else {
                    store.insert(key, value);
                }
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(mlua::Error::external)?;
                }
                std::fs::write(&path, Value::Object(store).to_string()).map_err(mlua::Error::external)?;
                Ok(())
            })?,
        )?;
        zendia.set("storage", storage)?;
    }
    {
        let id = plugin.id.clone();
        zendia.set(
            "log",
            lua.create_function(move |_, text: String| {
                eprintln!("plugin {id}: {text}");
                Ok(())
            })?,
        )?;
    }
    zendia.set("plugin_id", plugin.id.clone())?;
    lua.globals().set("zendia", zendia)?;
    Ok(())
}
