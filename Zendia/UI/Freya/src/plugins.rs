/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Plugins: each installed plugin runs in its own `zendia-plugin-host` sandbox, which this module starts, stops and
//! answers (`Services/PluginHost`).
//!
//! A plugin is a folder in the profile's `plugins` folder holding `plugin.json` and its Luau script. Which plugins are
//! on is kept in `plugins-state.json` beside it. What a plugin registers (commands, keys, its panel) goes into the
//! core, which offers its commands in the palette and runs them back here (`plugin.run`). Every request a plugin makes
//! is checked again against the capabilities its manifest declares.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::Command;
use zendia_browser_core::events::Event;
use zendia_browser_core::modules::{PluginId, PluginInfo, PluginSetting, PluginStatus};
use zendia_browser_core::page_load::LoadOutcome;
use zendia_browser_core::stub::StubBackend;
use zendia_module_api::ui::UiAction;
use zendia_service::{
    Frame, FrameKind, ServiceConnection, find_service_executable, spawn_service, verify_service_handshake,
};

const HOST_BIN_NAME: &str = "zendia-plugin-host";
const SERVICE_NAME: &str = "plugin-host";
const PROTOCOL_VERSION: u32 = 1;
/// The events a plugin can subscribe to (`zendia.on`).
const EVENTS: [&str; 2] = ["page_loaded", "tab_activated"];
/// Commands no plugin may run through `zendia.invoke`: they manage plugins, extensions, settings, profiles, the
/// account, privacy data and secrets, or end the browser.
/// Opening Settings (`settings.open`) is allowed.
const FORBIDDEN_COMMAND_PREFIXES: [&str; 11] = [
    "plugin.",
    "extension.",
    "settings.",
    "profile",
    "password",
    "sync.",
    "account.",
    "passkey",
    "app.quit",
    "app.restart",
    "privacy.",
];

struct Host {
    connection: Arc<ServiceConnection>,
    child: Child,
    subscriptions: HashSet<String>,
    keymaps: Vec<(String, String, String)>,
}

/// One installed plugin, as its folder declares it.
#[derive(Clone)]
struct Installed {
    dir: PathBuf,
    info: PluginInfo,
}

pub struct PluginManager {
    core: Arc<StubBackend>,
    root: PathBuf,
    installed: Mutex<HashMap<String, Installed>>,
    hosts: Mutex<HashMap<String, Host>>,
    /// Counts each plugin's starts, so the end of an old host doesn't mark a newer one stopped.
    generations: Mutex<HashMap<String, u64>>,
}

static MANAGER: OnceLock<Arc<PluginManager>> = OnceLock::new();

/// The running plugin manager, once [`start`] ran.
pub fn manager() -> Option<&'static Arc<PluginManager>> {
    MANAGER.get()
}

/// Lists the plugins of the profile's `plugins` folder and starts the enabled ones.
pub fn start(core: Arc<StubBackend>) {
    let Some(root) = zendia_browser_core::profiles::active_profile_file("plugins") else {
        return;
    };
    let manager = Arc::new(PluginManager {
        core: Arc::clone(&core),
        root,
        installed: Mutex::new(HashMap::new()),
        hosts: Mutex::new(HashMap::new()),
        generations: Mutex::new(HashMap::new()),
    });
    if MANAGER.set(Arc::clone(&manager)).is_err() {
        return;
    }
    manager.scan();

    // Page loads and tab switches go to the plugins that asked for them.
    let subscription = core.subscribe();
    std::thread::Builder::new()
        .name("zendia-plugin-events".to_string())
        .spawn(move || {
            while let Ok(event) = subscription.recv_blocking() {
                manager.on_core_event(&event);
            }
        })
        .ok();
}

fn read_state(path: &Path) -> HashMap<String, bool> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.get("enabled").and_then(Value::as_object).cloned())
        .map(|map| {
            map.into_iter()
                .filter_map(|(id, on)| on.as_bool().map(|on| (id, on)))
                .collect()
        })
        .unwrap_or_default()
}

fn manifest_info(dir: &Path, enabled: bool) -> Option<PluginInfo> {
    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("plugin.json")).ok()?).ok()?;
    let id = manifest.get("id").and_then(Value::as_str)?.trim().to_string();
    if id.is_empty() || id.contains('/') || id.contains("..") {
        return None;
    }
    let text = |key: &str| {
        manifest
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let settings = manifest
        .get("settings")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|setting| {
                    Some(PluginSetting {
                        key: setting.get("key")?.as_str()?.to_string(),
                        label: setting
                            .get("label")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        value: setting
                            .get("default")
                            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
                            .unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(PluginInfo {
        id: PluginId::new(&id),
        name: Some(text("name"))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| id.clone()),
        version: text("version"),
        author: text("author"),
        description: text("description"),
        icon: Some(text("icon"))
            .filter(|icon| !icon.is_empty())
            .unwrap_or_else(|| "puzzle".to_string()),
        enabled,
        status: if enabled {
            PluginStatus::Restarting
        } else {
            PluginStatus::Disabled
        },
        capabilities: manifest
            .get("capabilities")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default(),
        panel_id: None,
        panel_ui: None,
        settings,
    })
}

fn capability_of(op: &str) -> Option<&'static str> {
    Some(match op {
        "register_command" => "commands",
        "keymap" => "keymaps",
        "invoke" => "browser",
        "toast" => "notify",
        "panel" => "panel",
        "subscribe" => "events",
        _ => return None,
    })
}

fn args_of(value: Option<&Value>) -> Vec<(String, String)> {
    value
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        value.as_str().map_or_else(|| value.to_string(), str::to_string),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

impl PluginManager {
    fn state_path(&self) -> PathBuf {
        self.root.with_file_name("plugins-state.json")
    }

    fn data_dir(&self, plugin_id: &str) -> PathBuf {
        self.root.with_file_name("plugin-data").join(plugin_id)
    }

    /// Reads the `plugins` folder again, feeds the list to the core and starts what should run.
    pub fn scan(self: &Arc<Self>) {
        let saved = read_state(&self.state_path());
        let mut installed = HashMap::new();
        if let Ok(entries) = std::fs::read_dir(&self.root) {
            for entry in entries.flatten() {
                let dir = entry.path();
                if !dir.is_dir() {
                    continue;
                }
                let Some(probe) = manifest_info(&dir, true) else {
                    eprintln!("zendia: plugins: {} has no valid plugin.json", dir.display());
                    continue;
                };
                let enabled = saved.get(&probe.id.0).copied().unwrap_or(true);
                if let Some(info) = manifest_info(&dir, enabled) {
                    installed.insert(info.id.0.clone(), Installed { dir, info });
                }
            }
        }
        let mut list: Vec<PluginInfo> = installed.values().map(|plugin| plugin.info.clone()).collect();
        list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        *self.installed.lock().unwrap_or_else(|e| e.into_inner()) = installed;
        self.core.feed_installed_plugins(list);
        let (all_enabled, plugins) = {
            let model = self.core.model();
            (model.plugins_enabled, model.plugins.clone())
        };
        self.sync(all_enabled, &plugins, None);
    }

    /// Starts the plugins that should run and stops the rest (the core's `plugins_changed`). A plugin no longer in
    /// the list was removed: its folder and data go too.
    pub fn sync(self: &Arc<Self>, all_enabled: bool, plugins: &[PluginInfo], restart: Option<&str>) {
        let removed: Vec<Installed> = {
            let mut installed = self.installed.lock().unwrap_or_else(|e| e.into_inner());
            let ids: HashSet<&str> = plugins.iter().map(|plugin| plugin.id.0.as_str()).collect();
            let gone: Vec<String> = installed
                .keys()
                .filter(|id| !ids.contains(id.as_str()))
                .cloned()
                .collect();
            gone.into_iter().filter_map(|id| installed.remove(&id)).collect()
        };
        for plugin in removed {
            self.stop(&plugin.info.id.0);
            if let Err(error) = std::fs::remove_dir_all(&plugin.dir) {
                eprintln!("zendia: plugins: could not remove {}: {error}", plugin.dir.display());
            }
            let _ = std::fs::remove_dir_all(self.data_dir(&plugin.info.id.0));
        }

        let state = json!({
            "enabled": plugins.iter().map(|plugin| (plugin.id.0.clone(), Value::Bool(plugin.enabled))).collect::<serde_json::Map<_, _>>(),
        });
        if let Some(parent) = self.state_path().parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(self.state_path(), state.to_string());

        for plugin in plugins {
            let id = plugin.id.0.as_str();
            let should_run = all_enabled && plugin.enabled;
            let running = self.hosts.lock().unwrap_or_else(|e| e.into_inner()).contains_key(id);
            if !should_run {
                if running {
                    self.stop(id);
                }
                continue;
            }
            if running && restart != Some(id) {
                continue;
            }
            if running {
                self.stop(id);
            }
            let manager = Arc::clone(self);
            let id = id.to_string();
            // NB: The handshake waits on the host; the core's lock is not held here, but the caller may be on the UI
            //     thread.
            std::thread::Builder::new()
                .name("zendia-plugin-start".to_string())
                .spawn(move || {
                    if let Err(error) = manager.launch(&id) {
                        eprintln!("zendia: plugins: {id}: {error}");
                        manager
                            .core
                            .feed_plugin_status(&id, PluginStatus::Stopped { reason: Some(error) });
                    }
                })
                .ok();
        }
    }

    fn launch(self: &Arc<Self>, plugin_id: &str) -> Result<(), String> {
        let dir = self
            .installed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(plugin_id)
            .map(|plugin| plugin.dir.clone())
            .ok_or_else(|| "not installed".to_string())?;
        let executable = find_service_executable(HOST_BIN_NAME, Some("ZENDIA_PLUGIN_HOST"))
            .map_err(|error| format!("unable to locate `{HOST_BIN_NAME}`: {error}"))?;
        let data_dir = self.data_dir(plugin_id);
        let spawned = spawn_service(
            &executable,
            &[
                dir.to_string_lossy().into_owned(),
                data_dir.to_string_lossy().into_owned(),
            ],
            false,
        )
        .map_err(|error| format!("failed to start the sandbox: {error}"))?;
        let mut child = spawned.child;
        let generation = {
            let mut generations = self.generations.lock().unwrap_or_else(|e| e.into_inner());
            let generation = generations.entry(plugin_id.to_string()).or_insert(0);
            *generation += 1;
            *generation
        };

        let weak = Arc::downgrade(self);
        let frame_id = plugin_id.to_string();
        let closed_id = plugin_id.to_string();
        let connection_slot: Arc<OnceLock<Arc<ServiceConnection>>> = Arc::new(OnceLock::new());
        let frame_slot = Arc::clone(&connection_slot);
        let connection = ServiceConnection::start(
            spawned.ui_stream,
            "zendia-plugin-ui",
            {
                let weak = weak.clone();
                move |frame| {
                    let (Some(manager), Some(connection)) = (weak.upgrade(), frame_slot.get()) else {
                        return;
                    };
                    manager.on_host_frame(&frame_id, connection, frame);
                }
            },
            move || {
                if let Some(manager) = weak.upgrade() {
                    manager.on_host_closed(&closed_id, generation);
                }
            },
        )
        .map_err(|error| {
            let _ = child.kill();
            let _ = child.wait();
            format!("failed to attach the sandbox: {error}")
        })?;
        let _ = connection_slot.set(Arc::clone(&connection));
        self.hosts.lock().unwrap_or_else(|e| e.into_inner()).insert(
            plugin_id.to_string(),
            Host {
                connection: Arc::clone(&connection),
                child,
                subscriptions: HashSet::new(),
                keymaps: Vec::new(),
            },
        );
        self.core.feed_plugin_status(plugin_id, PluginStatus::Running);
        // The script runs once the handshake is answered, and registers its commands from there.
        if let Err(error) = verify_service_handshake(&connection, SERVICE_NAME, PROTOCOL_VERSION) {
            self.stop(plugin_id);
            return Err(format!("handshake failed: {error}"));
        }
        Ok(())
    }

    fn stop(&self, plugin_id: &str) {
        let host = self.hosts.lock().unwrap_or_else(|e| e.into_inner()).remove(plugin_id);
        if let Some(mut host) = host {
            host.connection.shutdown();
            let _ = host.child.kill();
            let _ = host.child.wait();
            if !host.keymaps.is_empty() {
                self.publish_keymaps();
            }
        }
    }

    fn on_host_closed(&self, plugin_id: &str, generation: u64) {
        let current = self
            .generations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(plugin_id)
            .copied();
        if current != Some(generation) {
            return;
        }
        let had_host = self.hosts.lock().unwrap_or_else(|e| e.into_inner()).remove(plugin_id);
        if let Some(mut host) = had_host {
            let _ = host.child.wait();
            if !host.keymaps.is_empty() {
                self.publish_keymaps();
            }
            let enabled = self
                .core
                .model()
                .plugins
                .iter()
                .any(|plugin| plugin.id.0 == plugin_id && plugin.enabled);
            self.core.feed_plugin_status(
                plugin_id,
                if enabled {
                    PluginStatus::Stopped {
                        reason: Some("The plugin stopped".to_string()),
                    }
                } else {
                    PluginStatus::Disabled
                },
            );
        }
    }

    fn publish_keymaps(&self) {
        let keymaps: Vec<(String, String, String, String)> = self
            .hosts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .flat_map(|(id, host)| {
                host.keymaps
                    .iter()
                    .map(move |(mode, keys, command)| (mode.clone(), keys.clone(), id.clone(), command.clone()))
            })
            .collect();
        self.core.feed_plugin_keymaps(keymaps);
    }

    fn capabilities_of(&self, plugin_id: &str) -> Vec<String> {
        self.installed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(plugin_id)
            .map(|plugin| plugin.info.capabilities.clone())
            .unwrap_or_default()
    }

    fn on_host_frame(&self, plugin_id: &str, connection: &Arc<ServiceConnection>, frame: Frame) {
        let op = frame.op().unwrap_or_default().to_string();
        if frame.kind == FrameKind::Event {
            if op == "error" {
                let message = frame.json.get("message").and_then(Value::as_str).unwrap_or_default();
                eprintln!("zendia: plugin {plugin_id}: {message}");
            }
            return;
        }
        if frame.kind != FrameKind::Request {
            return;
        }
        let answer = |result: Result<Value, String>| {
            let _ = connection.send(&match result {
                Ok(data) => Frame::response_ok(frame.id, data),
                Err(error) => Frame::response_err(frame.id, error),
            });
        };
        if let Some(capability) = capability_of(&op)
            && !self.capabilities_of(plugin_id).iter().any(|held| held == capability)
        {
            answer(Err(format!("the plugin may not use `{capability}`")));
            return;
        }
        let json = &frame.json;
        let text = |key: &str| json.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
        match op.as_str() {
            "register_command" => {
                let name = text("name");
                if name.is_empty() {
                    answer(Err("a command needs a name".to_string()));
                    return;
                }
                let title = Some(text("title"))
                    .filter(|title| !title.is_empty())
                    .unwrap_or_else(|| name.clone());
                self.core.feed_plugin_command(plugin_id, &name, &title);
                answer(Ok(Value::Null));
            }
            "keymap" => {
                let (mode, keys, command) = (text("mode"), text("keys"), text("command"));
                if keys.is_empty() || command.is_empty() {
                    answer(Err("a keymap needs keys and a command".to_string()));
                    return;
                }
                let mode = if mode.is_empty() { "n".to_string() } else { mode };
                if let Some(host) = self.hosts.lock().unwrap_or_else(|e| e.into_inner()).get_mut(plugin_id) {
                    host.keymaps.retain(|(m, k, _)| !(*m == mode && *k == keys));
                    host.keymaps.push((mode, keys, command));
                }
                self.publish_keymaps();
                answer(Ok(Value::Null));
            }
            "invoke" => {
                let command = text("command");
                if command != "settings.open"
                    && FORBIDDEN_COMMAND_PREFIXES
                        .iter()
                        .any(|prefix| command.starts_with(prefix))
                {
                    answer(Err(format!("plugins may not run `{command}`")));
                    return;
                }
                let args = args_of(json.get("args"));
                let result = Command::from_name_and_args(&command, &args)
                    .map_err(|error| error.to_string())
                    .and_then(|command| match command {
                        Command::Custom { .. } => Err("unknown command".to_string()),
                        command => self.core.invoke(command).map_err(|error| error.to_string()),
                    });
                answer(result.map(|()| Value::Null));
            }
            "toast" => {
                let name = self
                    .installed
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(plugin_id)
                    .map(|plugin| plugin.info.name.clone())
                    .unwrap_or_default();
                let message = text("text");
                self.core.show_toast(
                    if name.is_empty() {
                        message
                    } else {
                        format!("{name}: {message}")
                    },
                    None,
                    Some(4000),
                );
                answer(Ok(Value::Null));
            }
            "panel" => {
                let owner = plugin_id.to_string();
                let resolve = move |name: &str, args: Vec<(String, String)>| -> Option<UiAction> {
                    let mut action = UiAction::new("plugin.run");
                    action.args.push(("plugin_id".to_string(), owner.clone()));
                    action.args.push(("name".to_string(), name.to_string()));
                    action.args.extend(args);
                    Some(action)
                };
                match json
                    .get("ui")
                    .and_then(|ui| zendia_module_api::ui_json::ui_node_from_json(ui, &resolve))
                {
                    Some(ui) => {
                        self.core.feed_plugin_panel(plugin_id, ui);
                        answer(Ok(Value::Null));
                    }
                    None => answer(Err("the panel is not a valid UI tree".to_string())),
                }
            }
            "subscribe" => {
                let event = text("event");
                if !EVENTS.contains(&event.as_str()) {
                    answer(Err(format!("no event `{event}`")));
                    return;
                }
                if let Some(host) = self.hosts.lock().unwrap_or_else(|e| e.into_inner()).get_mut(plugin_id) {
                    host.subscriptions.insert(event);
                }
                answer(Ok(Value::Null));
            }
            _ => answer(Err(format!("unknown operation {op}"))),
        }
    }

    /// Runs a command the plugin registered (`plugin.run`). The host answers on its own thread, so this never waits.
    pub fn run_command(&self, plugin_id: &str, name: &str, args: &[(String, String)]) {
        let Some(connection) = self
            .hosts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(plugin_id)
            .map(|host| Arc::clone(&host.connection))
        else {
            return;
        };
        let request = json!({
            "op": "run_command",
            "name": name,
            "args": args.iter().map(|(key, value)| (key.clone(), Value::String(value.clone()))).collect::<serde_json::Map<_, _>>(),
        });
        let plugin_id = plugin_id.to_string();
        std::thread::Builder::new()
            .name("zendia-plugin-run".to_string())
            .spawn(move || {
                if let Err(error) = connection.request_sync(request, Vec::new(), Duration::from_secs(30)) {
                    eprintln!("zendia: plugin {plugin_id}: {error}");
                }
            })
            .ok();
    }

    fn send_event(&self, name: &str, data: Value) {
        let targets: Vec<Arc<ServiceConnection>> = self
            .hosts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|host| host.subscriptions.contains(name))
            .map(|host| Arc::clone(&host.connection))
            .collect();
        for connection in targets {
            let request = json!({ "op": "event", "name": name, "data": data });
            std::thread::spawn(move || {
                let _ = connection.request_sync(request, Vec::new(), Duration::from_secs(30));
            });
        }
    }

    fn on_core_event(&self, event: &Event) {
        match event {
            Event::PageLoadChanged { tab_id, load } => {
                if !matches!(load.ended, Some((LoadOutcome::Finished, _))) {
                    return;
                }
                let (url, title) = {
                    let model = self.core.model();
                    let Some(tab) = model.tab(*tab_id) else {
                        return;
                    };
                    (tab.url.clone(), tab.title.clone())
                };
                self.send_event("page_loaded", json!({ "tab_id": tab_id.0, "url": url, "title": title }));
            }
            Event::TabActivated { tab_id: Some(tab_id) } => {
                let (url, title) = {
                    let model = self.core.model();
                    let Some(tab) = model.tab(*tab_id) else {
                        return;
                    };
                    (tab.url.clone(), tab.title.clone())
                };
                self.send_event(
                    "tab_activated",
                    json!({ "tab_id": tab_id.0, "url": url, "title": title }),
                );
            }
            _ => {}
        }
    }

    /// Stops every plugin, as the browser quits.
    pub fn shutdown(&self) {
        let ids: Vec<String> = self
            .hosts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        for id in ids {
            self.stop(&id);
        }
    }
}
