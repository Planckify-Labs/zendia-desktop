/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Stub backend command handlers, parsers, and descriptors for Phase 13: native settings, extensions, and background
//! service states.

use super::StubBackend;
use crate::commands::{
    ArgumentSchema, ArgumentType, Command, CommandDescriptor, CommandError, CommandResult, UblockAction,
};
use crate::contributions::ContributionSource;
use crate::events::{Event, ViewRequest};
use crate::model::{BrowserModel, ServiceId, ServiceState, ServiceStatus};
use crate::modules::{
    ExtensionId, SAMPLE_EXTENSION_ID, cycle_service_status, extension_to_toolbar_item, parse_service_id,
    parse_service_status, service_label, service_status_in, service_status_label, unpinned_site_extensions,
};
use crate::settings::{SettingsGroupId, apply_browser_setting, reset_browser_settings_group};
use crate::site_rules::{SiteChoice, SiteReach, SiteRules, display_site, parse_sites, site_of};
use crate::toasts::ToastAction;

fn is_ublock_extension(id: &str, name: &str) -> bool {
    id == SAMPLE_EXTENSION_ID || crate::ublock::is_ublock(id, name)
}

fn find_arg<'a>(args: &'a [(String, String)], key: &str) -> Option<&'a str> {
    args.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn parse_install_id(command: &str, args: &[(String, String)]) -> Result<u64, CommandError> {
    let raw = parse_required_string(command, args, "install_id")?;
    raw.parse::<u64>().map_err(|_| CommandError::InvalidArgument {
        command: command.to_string(),
        message: format!("argument `install_id` expected u64, got `{raw}`"),
    })
}

fn parse_site_choice(command: &str, args: &[(String, String)]) -> Result<Option<SiteChoice>, CommandError> {
    let Some(raw) = find_arg(args, "choice") else {
        return Ok(None);
    };
    SiteChoice::from_arg(raw)
        .map(Some)
        .ok_or_else(|| CommandError::InvalidArgument {
            command: command.to_string(),
            message: format!("argument `choice` must be `always`, `on_click` or `never`, got `{raw}`"),
        })
}

/// At least one website.
fn parse_sites_arg(command: &str, args: &[(String, String)]) -> Result<Vec<String>, CommandError> {
    let raw = parse_required_string(command, args, "site")?;
    parse_sites(&raw)
        .ok()
        .filter(|sites| !sites.is_empty())
        .ok_or_else(|| CommandError::InvalidArgument {
            command: command.to_string(),
            message: format!("argument `site` must name websites, got `{raw}`"),
        })
}

fn parse_bool_arg(command: &str, args: &[(String, String)], key: &str, default: bool) -> Result<bool, CommandError> {
    match find_arg(args, key) {
        None => Ok(default),
        Some("true") | Some("1") | Some("yes") => Ok(true),
        Some("false") | Some("0") | Some("no") => Ok(false),
        Some(other) => Err(CommandError::InvalidArgument {
            command: command.to_string(),
            message: format!("argument `{key}` expected boolean, got `{other}`"),
        }),
    }
}

fn parse_required_string(command: &str, args: &[(String, String)], key: &str) -> Result<String, CommandError> {
    find_arg(args, key)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| CommandError::InvalidArgument {
            command: command.to_string(),
            message: format!("missing required argument `{key}`"),
        })
}

/// Parses Phase 13 dotted command names (`settings.*`, `extension.*`, `service.*`, and `extensions.open`).
pub(crate) fn parse_command(name: &str, args: &[(String, String)]) -> Result<Option<Command>, CommandError> {
    match name {
        "settings.open" => {
            let group = match find_arg(args, "group") {
                None | Some("") => None,
                Some(raw) => Some(
                    SettingsGroupId::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("unknown settings group `{raw}`"),
                    })?,
                ),
            };
            Ok(Some(Command::SettingsOpen { group }))
        }
        "settings.close" => Ok(Some(Command::SettingsClose)),
        "extensions.open" => Ok(Some(Command::SettingsOpen {
            group: Some(SettingsGroupId::Extensions),
        })),
        "settings.set" => Ok(Some(Command::SettingsSet {
            key: parse_required_string(name, args, "key")?,
            value: find_arg(args, "value").unwrap_or("").to_string(),
        })),
        "settings.reset_group" => {
            let raw = parse_required_string(name, args, "group")?;
            let group = SettingsGroupId::parse(&raw).ok_or_else(|| CommandError::InvalidArgument {
                command: name.to_string(),
                message: format!("unknown settings group `{raw}`"),
            })?;
            Ok(Some(Command::SettingsResetGroup { group }))
        }
        "extension.toggle" => Ok(Some(Command::ExtensionToggle {
            extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
        })),
        "extension.set_enabled" => Ok(Some(Command::ExtensionSetEnabled {
            extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
            enabled: parse_bool_arg(name, args, "enabled", true)?,
        })),
        "extension.set_private_allowed" => Ok(Some(Command::ExtensionSetPrivateAllowed {
            extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
            allowed: parse_bool_arg(name, args, "allowed", true)?,
        })),
        "extension.set_toolbar_pinned" => Ok(Some(Command::ExtensionSetToolbarPinned {
            extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
            pinned: parse_bool_arg(name, args, "pinned", true)?,
        })),
        "extension.invoke_action" => {
            let extension_id = ExtensionId::new(parse_required_string(name, args, "extension_id")?);
            if parse_bool_arg(name, args, "from_keyboard", false)? {
                Ok(Some(Command::ExtensionInvokeActionFromKeyboard { extension_id }))
            } else {
                Ok(Some(Command::ExtensionInvokeAction { extension_id }))
            }
        }
        "extension.remove" => Ok(Some(Command::ExtensionRemove {
            extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
        })),
        "extension.uninstall" => Ok(Some(Command::ExtensionUninstall {
            extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
            report: parse_bool_arg(name, args, "report", false)?,
        })),
        "extension.move" => {
            let raw = parse_required_string(name, args, "direction")?;
            let delta = match raw.trim() {
                "up" | "-1" => -1,
                "down" | "1" => 1,
                other => {
                    return Err(CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("argument `direction` must be `up` or `down`, got `{other}`"),
                    });
                }
            };
            Ok(Some(Command::ExtensionMove {
                extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
                delta,
            }))
        }
        "extension.report" => Ok(Some(Command::ExtensionReport {
            extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
        })),
        "extension.set_site_access" => Ok(Some(Command::ExtensionSetSiteAccess {
            extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
            choice: match parse_site_choice(name, args)? {
                Some(choice) => choice,
                // How a key was bound to this before there was a "never".
                None if parse_bool_arg(name, args, "always", true)? => SiteChoice::On,
                None => SiteChoice::Click,
            },
        })),
        "extension.set_site_rule" => Ok(Some(Command::ExtensionSetSiteRule {
            extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
            sites: parse_sites_arg(name, args)?,
            choice: parse_site_choice(name, args)?,
        })),
        "extension.remove_site_rule" => Ok(Some(Command::ExtensionRemoveSiteRule {
            extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
            site: parse_sites_arg(name, args)?.swap_remove(0),
        })),
        "extension.set_only_listed" => Ok(Some(Command::ExtensionSetOnlyListed {
            extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
            only_listed: parse_bool_arg(name, args, "only_listed", true)?,
        })),
        "extension.choose_sites" => Ok(Some(Command::ExtensionChooseSites {
            extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
        })),
        "extension.reload" => Ok(Some(Command::ExtensionReload {
            extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
        })),
        "extension.install_path" => Ok(Some(Command::ExtensionInstallPath {
            path: parse_required_string(name, args, "path")?,
        })),
        "extension.open_options" => Ok(Some(Command::ExtensionOpenOptions {
            extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
        })),
        "extension.prompt_answer" => {
            let raw_token = parse_required_string(name, args, "token")?;
            let token = raw_token.parse::<u64>().map_err(|_| CommandError::InvalidArgument {
                command: name.to_string(),
                message: format!("argument `token` expected u64, got `{raw_token}`"),
            })?;
            Ok(Some(Command::ExtensionPromptAnswer {
                token,
                accepted: parse_bool_arg(name, args, "accepted", false)?,
            }))
        }
        "extension.install_cancel" => Ok(Some(Command::ExtensionInstallCancel {
            install_id: parse_install_id(name, args)?,
        })),
        "extension.install_retry" => Ok(Some(Command::ExtensionInstallRetry {
            install_id: parse_install_id(name, args)?,
        })),
        "extension.install_dismiss" => Ok(Some(Command::ExtensionInstallDismiss {
            install_id: parse_install_id(name, args)?,
        })),
        "extension.context_menu_click" => Ok(Some(Command::ExtensionContextMenuClick {
            extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
            item_id: parse_required_string(name, args, "item_id")?,
            target_json: find_arg(args, "target_json").unwrap_or("{}").to_string(),
        })),
        "extension.invoke_command" => Ok(Some(Command::ExtensionInvokeCommand {
            extension_id: ExtensionId::new(parse_required_string(name, args, "extension_id")?),
            name: parse_required_string(name, args, "name")?,
        })),
        "extensions.menu.toggle" => Ok(Some(Command::ExtensionsMenuToggle)),
        "service.set_state" => {
            let raw_service = parse_required_string(name, args, "service")?;
            let service = parse_service_id(&raw_service).ok_or_else(|| CommandError::InvalidArgument {
                command: name.to_string(),
                message: format!("unknown service `{raw_service}`"),
            })?;
            let raw_status = parse_required_string(name, args, "status")?;
            let reason = find_arg(args, "reason").map(str::to_string);
            let status = parse_service_status(&raw_status, reason).ok_or_else(|| CommandError::InvalidArgument {
                command: name.to_string(),
                message: format!("unknown service status `{raw_status}`"),
            })?;
            Ok(Some(Command::ServiceSetState { service, status }))
        }
        "service.cycle_state" => {
            let raw_service = parse_required_string(name, args, "service")?;
            let service = parse_service_id(&raw_service).ok_or_else(|| CommandError::InvalidArgument {
                command: name.to_string(),
                message: format!("unknown service `{raw_service}`"),
            })?;
            Ok(Some(Command::ServiceCycleState { service }))
        }
        "service.restart" => {
            let raw_service = parse_required_string(name, args, "service")?;
            let service = parse_service_id(&raw_service).ok_or_else(|| CommandError::InvalidArgument {
                command: name.to_string(),
                message: format!("unknown service `{raw_service}`"),
            })?;
            Ok(Some(Command::ServiceRestart { service }))
        }
        other if other.starts_with("extension.invoke_action:") => {
            let ext_id = other.trim_start_matches("extension.invoke_action:");
            Ok(Some(Command::ExtensionInvokeAction {
                extension_id: ExtensionId::new(ext_id),
            }))
        }
        other => Ok(UblockAction::parse(other).map(|action| Command::UblockInvoke { action })),
    }
}

/// Command descriptors registered in `BrowserCore::commands()` for Phase 13.
pub(crate) fn command_descriptors() -> Vec<CommandDescriptor> {
    vec![
        CommandDescriptor {
            name: "settings.open".to_string(),
            title: "Open Settings".to_string(),
            description: "Open Zendia's native settings window, optionally focused on a specific group".to_string(),
            arguments: vec![ArgumentSchema::new(
                "group",
                ArgumentType::String,
                false,
                "Settings group id (look-and-feel, tab-management, spaces, glance, vim, agents, webchat, extensions)",
            )],
        },
        CommandDescriptor {
            name: "settings.close".to_string(),
            title: "Close Settings".to_string(),
            description: "Close the native settings window".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "settings.set".to_string(),
            title: "Set Browser Setting".to_string(),
            description: "Update a profile setting by key and string value".to_string(),
            arguments: vec![
                ArgumentSchema::new("key", ArgumentType::String, true, "Setting key"),
                ArgumentSchema::new("value", ArgumentType::String, true, "Setting value"),
            ],
        },
        CommandDescriptor {
            name: "settings.reset_group".to_string(),
            title: "Reset Settings Group".to_string(),
            description: "Reset profile settings in a group back to their defaults".to_string(),
            arguments: vec![ArgumentSchema::new(
                "group",
                ArgumentType::String,
                true,
                "Settings group id",
            )],
        },
        CommandDescriptor {
            name: "extension.toggle".to_string(),
            title: "Toggle Extension".to_string(),
            description: "Enable or disable an installed WebExtension".to_string(),
            arguments: vec![ArgumentSchema::new(
                "extension_id",
                ArgumentType::String,
                true,
                "Extension id",
            )],
        },
        CommandDescriptor {
            name: "extension.set_enabled".to_string(),
            title: "Set Extension Enabled".to_string(),
            description: "Explicitly enable or disable an installed WebExtension".to_string(),
            arguments: vec![
                ArgumentSchema::new("extension_id", ArgumentType::String, true, "Extension id"),
                ArgumentSchema::new("enabled", ArgumentType::Bool, true, "Whether the extension is enabled"),
            ],
        },
        CommandDescriptor {
            name: "extension.set_private_allowed".to_string(),
            title: "Run Extension in Private Windows".to_string(),
            description: "Allow or forbid an installed WebExtension in private windows".to_string(),
            arguments: vec![
                ArgumentSchema::new("extension_id", ArgumentType::String, true, "Extension id"),
                ArgumentSchema::new(
                    "allowed",
                    ArgumentType::Bool,
                    true,
                    "Whether it runs in private windows",
                ),
            ],
        },
        CommandDescriptor {
            name: "extension.set_toolbar_pinned".to_string(),
            title: "Pin or Unpin Extension Button".to_string(),
            description: "Show or hide an extension's contributed toolbar button".to_string(),
            arguments: vec![
                ArgumentSchema::new("extension_id", ArgumentType::String, true, "Extension id"),
                ArgumentSchema::new("pinned", ArgumentType::Bool, true, "Whether pinned to toolbar"),
            ],
        },
        CommandDescriptor {
            name: "extension.uninstall".to_string(),
            title: "Remove Extension".to_string(),
            description: "Uninstall a WebExtension the user confirmed, optionally reporting it".to_string(),
            arguments: vec![
                ArgumentSchema::new("extension_id", ArgumentType::String, true, "Extension ID"),
                ArgumentSchema::new(
                    "report",
                    ArgumentType::Bool,
                    false,
                    "Open the report page after removal",
                ),
            ],
        },
        CommandDescriptor {
            name: "extension.move".to_string(),
            title: "Move Extension".to_string(),
            description: "Move an extension's tile in the site panel up or down".to_string(),
            arguments: vec![
                ArgumentSchema::new("extension_id", ArgumentType::String, true, "Extension ID"),
                ArgumentSchema::new("direction", ArgumentType::String, true, "`up` or `down`"),
            ],
        },
        CommandDescriptor {
            name: "extension.set_site_access".to_string(),
            title: "Set Extension Site Access".to_string(),
            description: "Run an extension on the active site always, only when clicked, or never".to_string(),
            arguments: vec![
                ArgumentSchema::new("extension_id", ArgumentType::String, true, "Extension ID"),
                ArgumentSchema::new(
                    "choice",
                    ArgumentType::String,
                    false,
                    "`always` (default), `on_click` or `never`",
                ),
            ],
        },
        CommandDescriptor {
            name: "extension.set_site_rule".to_string(),
            title: "Add Website to Extension".to_string(),
            description: "Set whether an extension runs on a website and everything under it".to_string(),
            arguments: vec![
                ArgumentSchema::new("extension_id", ArgumentType::String, true, "Extension ID"),
                ArgumentSchema::new("site", ArgumentType::String, true, "A website, or several with commas"),
                ArgumentSchema::new(
                    "choice",
                    ArgumentType::String,
                    false,
                    "`always`, `on_click` or `never`; without it the website joins the extension's list",
                ),
            ],
        },
        CommandDescriptor {
            name: "extension.remove_site_rule".to_string(),
            title: "Remove Website from Extension".to_string(),
            description: "Take a website out of an extension's list".to_string(),
            arguments: vec![
                ArgumentSchema::new("extension_id", ArgumentType::String, true, "Extension ID"),
                ArgumentSchema::new("site", ArgumentType::String, true, "The website"),
            ],
        },
        CommandDescriptor {
            name: "extension.set_only_listed".to_string(),
            title: "Run Extension Only on Listed Websites".to_string(),
            description: "Run an extension only on the websites in its list, or on every website except those"
                .to_string(),
            arguments: vec![
                ArgumentSchema::new("extension_id", ArgumentType::String, true, "Extension ID"),
                ArgumentSchema::new(
                    "only_listed",
                    ArgumentType::Bool,
                    false,
                    "Only the listed websites (default), or every website except them",
                ),
            ],
        },
        CommandDescriptor {
            name: "extension.choose_sites".to_string(),
            title: "Choose Extension Websites".to_string(),
            description: "Choose the websites an extension may run on".to_string(),
            arguments: vec![ArgumentSchema::new(
                "extension_id",
                ArgumentType::String,
                true,
                "Extension ID",
            )],
        },
        CommandDescriptor {
            name: "extension.report".to_string(),
            title: "Report Extension".to_string(),
            description: "Open the store page that reports an extension".to_string(),
            arguments: vec![ArgumentSchema::new(
                "extension_id",
                ArgumentType::String,
                true,
                "Extension ID",
            )],
        },
        CommandDescriptor {
            name: "extension.remove".to_string(),
            title: "Remove Extension".to_string(),
            description: "Uninstall a WebExtension".to_string(),
            arguments: vec![ArgumentSchema::new(
                "extension_id",
                ArgumentType::String,
                true,
                "Extension id",
            )],
        },
        CommandDescriptor {
            name: "extension.reload".to_string(),
            title: "Reload Extension".to_string(),
            description: "Reload an installed WebExtension".to_string(),
            arguments: vec![ArgumentSchema::new(
                "extension_id",
                ArgumentType::String,
                true,
                "Extension id",
            )],
        },
        CommandDescriptor {
            name: "extension.install_path".to_string(),
            title: "Install Extension From Path".to_string(),
            description: "Install an unpacked extension folder or .crx/.xpi/.zip package".to_string(),
            arguments: vec![ArgumentSchema::new(
                "path",
                ArgumentType::String,
                true,
                "Path to extension directory or package",
            )],
        },
        CommandDescriptor {
            name: "extension.open_options".to_string(),
            title: "Open Extension Options".to_string(),
            description: "Open an installed WebExtension's options page in a new tab".to_string(),
            arguments: vec![ArgumentSchema::new(
                "extension_id",
                ArgumentType::String,
                true,
                "Extension id",
            )],
        },
        CommandDescriptor {
            name: "extension.prompt_answer".to_string(),
            title: "Answer Extension Prompt".to_string(),
            description: "Accept or cancel a pending WebExtension consent prompt".to_string(),
            arguments: vec![
                ArgumentSchema::new("token", ArgumentType::Integer, true, "Prompt token"),
                ArgumentSchema::new("accepted", ArgumentType::Bool, true, "Whether user accepted"),
            ],
        },
        CommandDescriptor {
            name: "extension.install_cancel".to_string(),
            title: "Cancel Extension Install".to_string(),
            description: "Stop a running WebExtension install".to_string(),
            arguments: vec![ArgumentSchema::new(
                "install_id",
                ArgumentType::Integer,
                true,
                "Install id",
            )],
        },
        CommandDescriptor {
            name: "extension.install_retry".to_string(),
            title: "Retry Extension Install".to_string(),
            description: "Try a failed WebExtension install again".to_string(),
            arguments: vec![ArgumentSchema::new(
                "install_id",
                ArgumentType::Integer,
                true,
                "Install id",
            )],
        },
        CommandDescriptor {
            name: "extension.install_dismiss".to_string(),
            title: "Dismiss Extension Install".to_string(),
            description: "Close the extension install card, giving up a failed install".to_string(),
            arguments: vec![ArgumentSchema::new(
                "install_id",
                ArgumentType::Integer,
                true,
                "Install id",
            )],
        },
        CommandDescriptor {
            name: "extension.context_menu_click".to_string(),
            title: "Click Extension Context Menu Item".to_string(),
            description: "Invoke an extension-registered page context menu item".to_string(),
            arguments: vec![
                ArgumentSchema::new("extension_id", ArgumentType::String, true, "Extension id"),
                ArgumentSchema::new("item_id", ArgumentType::String, true, "Context menu item id"),
                ArgumentSchema::new("target_json", ArgumentType::String, false, "Serialized click target"),
            ],
        },
        CommandDescriptor {
            name: "extension.invoke_command".to_string(),
            title: "Invoke Extension Command".to_string(),
            description: "Invoke a manifest-declared extension keyboard command".to_string(),
            arguments: vec![
                ArgumentSchema::new("extension_id", ArgumentType::String, true, "Extension id"),
                ArgumentSchema::new("name", ArgumentType::String, true, "Command name"),
            ],
        },
        CommandDescriptor {
            name: "extensions.menu.toggle".to_string(),
            title: "Extensions Menu".to_string(),
            description: "Open the menu listing every installed extension".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "extension.invoke_action".to_string(),
            title: "Run Extension Toolbar Action".to_string(),
            description: "Trigger an installed WebExtension's toolbar button action".to_string(),
            arguments: vec![ArgumentSchema::new(
                "extension_id",
                ArgumentType::String,
                true,
                "Extension id",
            )],
        },
        CommandDescriptor {
            name: "service.set_state".to_string(),
            title: "Set Service State".to_string(),
            description: "Set a background service's status (running, restarting, stopped)".to_string(),
            arguments: vec![
                ArgumentSchema::new(
                    "service",
                    ArgumentType::String,
                    true,
                    "Service id (agent_server, input_server, extension_server)",
                ),
                ArgumentSchema::new(
                    "status",
                    ArgumentType::String,
                    true,
                    "Target status (running, restarting, stopped)",
                ),
                ArgumentSchema::new("reason", ArgumentType::String, false, "Optional stopped reason"),
            ],
        },
        CommandDescriptor {
            name: "service.cycle_state".to_string(),
            title: "Cycle Service State (Debug)".to_string(),
            description: "Cycle a background service through Running -> Restarting -> Stopped -> Running".to_string(),
            arguments: vec![ArgumentSchema::new(
                "service",
                ArgumentType::String,
                true,
                "Service id (agent_server, input_server, extension_server)",
            )],
        },
        CommandDescriptor {
            name: "service.restart".to_string(),
            title: "Restart Service".to_string(),
            description: "Restart a background service process back to Running".to_string(),
            arguments: vec![ArgumentSchema::new(
                "service",
                ArgumentType::String,
                true,
                "Service id (agent_server, input_server, extension_server)",
            )],
        },
        CommandDescriptor {
            name: "agent.select_and_open".to_string(),
            title: "Select Agent and Open Panel".to_string(),
            description: "Switch to an installed AI agent and open the Agent panel".to_string(),
            arguments: vec![ArgumentSchema::new("agent_id", ArgumentType::String, true, "Agent id")],
        },
        CommandDescriptor {
            name: "statusline.set_enabled".to_string(),
            title: "Show or Hide Vim Mode Indicator".to_string(),
            description: "Enable or disable showing Zendia's Vim mode indicator in the corner".to_string(),
            arguments: vec![ArgumentSchema::new(
                "enabled",
                ArgumentType::Bool,
                true,
                "Whether the Vim mode indicator is shown",
            )],
        },
        CommandDescriptor {
            name: "ublock.popup".to_string(),
            title: "uBlock Origin Popup".to_string(),
            description: "Open uBlock Origin's popup with keyboard hints".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "ublock.zapper".to_string(),
            title: "uBlock Element Zapper".to_string(),
            description: "Launch uBlock Origin's element zapper on the active page".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "ublock.picker".to_string(),
            title: "uBlock Element Picker".to_string(),
            description: "Launch uBlock Origin's element picker on the active page".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "ublock.logger".to_string(),
            title: "uBlock Logger".to_string(),
            description: "Open uBlock Origin's request logger".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "ublock.dashboard".to_string(),
            title: "uBlock Settings Dashboard".to_string(),
            description: "Open uBlock Origin's dashboard".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "ublock.relax".to_string(),
            title: "uBlock Relax Blocking".to_string(),
            description: "Relax uBlock Origin's blocking mode on the active page".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "ublock.toggle_cosmetic".to_string(),
            title: "uBlock Toggle Cosmetic Filtering".to_string(),
            description: "Toggle uBlock Origin cosmetic filtering on the active site".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "ublock.toggle_javascript".to_string(),
            title: "uBlock Toggle JavaScript".to_string(),
            description: "Toggle JavaScript blocking in uBlock Origin on the active site".to_string(),
            arguments: Vec::new(),
        },
    ]
}

/// Synchronizes extension toolbar items and site extensions inside `model` with current module and service states.
pub fn sync_module_contributions(model: &mut BrowserModel) {
    let ext_status = service_status_in(&model.services, ServiceId::ExtensionServer);

    // Replace only Extension-sourced toolbar items, preserving all built-in items and order.
    model
        .contributions
        .toolbar_items
        .retain(|item| !matches!(item.source, ContributionSource::Extension { .. }));
    for ext in &model.extensions {
        if ext.enabled && ext.pinned_to_toolbar {
            model
                .contributions
                .toolbar_items
                .push(extension_to_toolbar_item(ext, &ext_status));
        }
    }

    // Keep site panel extension tiles in sync with unpinned extensions (single-location rule).
    model.site_extensions = unpinned_site_extensions(&model.extensions);
    crate::modules::apply_extension_order(&mut model.site_extensions, &model.extension_order);
}

fn reload_action() -> ToastAction {
    ToastAction {
        label: "Reload".to_string(),
        command: "navigation.reload".to_string(),
        command_args: Vec::new(),
    }
}

impl StubBackend {
    /// Initializes live module contributions for the real browser window (`new_for_external_tabs`).
    ///
    /// Clears the gallery's sample WebExtension and sets `ExtensionServer` to `Starting` so the real
    /// `ExtensionServer` process owns installed extensions and service status.
    pub(crate) fn enable_live_modules(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.live_mode = true;
        state.model.extensions.clear();
        state.model.extension_commands.clear();
        state.model.pending_extension_prompt = None;
        state.model.conversations.clear();
        state.model.active_conversations.clear();
        state.model.agent_instructions.clear();
        state.model.agents.clear();
        state.model.models.clear();
        state.model.models_by_agent.clear();
        state.model.default_agent_id = None;
        for svc in &mut state.model.services {
            if matches!(svc.service, ServiceId::ExtensionServer | ServiceId::AgentServer) {
                svc.status = ServiceStatus::Starting;
            }
        }
        sync_module_contributions(&mut state.model);
    }

    /// Changes the websites `extension_id` may run on. ExtensionServer is told first, so that what the user sees is what
    /// holds; the model does not wait for its answer.
    fn edit_site_rules(&self, extension_id: &ExtensionId, edit: impl FnOnce(&mut SiteRules)) -> CommandResult {
        let unknown = || CommandError::Failed(format!("unknown extension `{}`", extension_id.0));
        let mut rules = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let ext = state.model.extension(extension_id).ok_or_else(unknown)?;
            ext.site_rules.clone()
        };
        edit(&mut rules);
        if let Some(source) = self.current_extension_source() {
            source.set_site_rules(extension_id, &rules)?;
        }
        let (extensions, contributions) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let ext = state.model.extensions.iter_mut().find(|ext| ext.id == *extension_id);
            ext.ok_or_else(unknown)?.site_rules = rules;
            sync_module_contributions(&mut state.model);
            (state.model.extensions.clone(), state.model.contributions.clone())
        };
        self.bus.publish(Event::ExtensionsChanged { extensions });
        self.bus.publish(Event::ContributionsChanged { contributions });
        Ok(())
    }

    /// A snapshot ExtensionServer took before it heard of the user's last edit must not undo it. The rules are sent again,
    /// in case that edit was lost with a server that stopped; one that has them does nothing.
    pub(super) fn keep_newer_site_rules(&self, incoming: &mut [crate::modules::ExtensionInfo]) {
        let mut newer = Vec::new();
        {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            for ext in incoming {
                if let Some(known) = state.model.extension(&ext.id)
                    && known.site_rules.revision > ext.site_rules.revision
                {
                    ext.site_rules = known.site_rules.clone();
                    newer.push((ext.id.clone(), ext.site_rules.clone()));
                }
            }
        }
        if let Some(source) = self.current_extension_source() {
            for (id, rules) in newer {
                let _ = source.set_site_rules(&id, &rules);
            }
        }
    }

    /// The extension, the site of the page the user is on and what the rules say of it there.
    fn extension_here(&self, id: &ExtensionId) -> Option<(crate::modules::ExtensionInfo, String, SiteChoice)> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let ext = state.model.extension(id)?.clone();
        let url = &state.model.active_tab()?.url;
        let choice = ext.choice_on(url)?;
        Some((ext, site_of(url)?, choice))
    }

    fn set_site_access_here(&self, extension_id: &ExtensionId, choice: SiteChoice) -> CommandResult {
        let Some((ext, site, current)) = self.extension_here(extension_id) else {
            return Err(CommandError::Failed(
                "the page is not one extensions run on".to_string(),
            ));
        };
        if choice == current {
            return Ok(());
        }
        self.edit_site_rules(extension_id, |rules| rules.set(&site, choice))?;
        let site = display_site(&site);
        let what = match choice {
            SiteChoice::On => format!("Always runs on {site}"),
            SiteChoice::Click => format!("Runs only when clicked on {site}"),
            SiteChoice::Off => format!("Off on {site}"),
        };
        self.show_extension_toast(&ext, what, ext.runs_by_itself.then(reload_action));
        Ok(())
    }

    /// Says what became of an extension on the site in front. Its name has a line of its own: a long one would push out what
    /// there is to say.
    fn show_extension_toast(&self, ext: &crate::modules::ExtensionInfo, what: String, action: Option<ToastAction>) {
        self.show_toast_with_description(ext.name.clone(), Some(what), action, Some(5000));
    }

    /// Runs an extension's action, and says so where the user's rules keep it from doing what a click asks for.
    fn invoke_extension_action(
        &self,
        extension_id: &ExtensionId,
        invoke: impl FnOnce() -> CommandResult,
    ) -> CommandResult {
        match self.extension_here(extension_id) {
            Some((ext, site, SiteChoice::Off)) if ext.popup_url.is_none() => {
                let run_here = ToastAction {
                    label: "Run Here".to_string(),
                    command: "extension.set_site_access".to_string(),
                    command_args: vec![
                        ("extension_id".to_string(), ext.id.0.clone()),
                        ("choice".to_string(), SiteChoice::On.as_arg().to_string()),
                    ],
                };
                self.show_extension_toast(&ext, format!("Off on {}", display_site(&site)), Some(run_here));
                Ok(())
            }
            // The click lets it in, and what it would have done as the page loaded is still to be done.
            Some((ext, site, SiteChoice::Click))
                if ext.runs_by_itself && ext.site_reach == SiteReach::Always && !ext.site_clicked =>
            {
                invoke()?;
                let what = format!("Runs for this visit to {}", display_site(&site));
                self.show_extension_toast(&ext, what, Some(reload_action()));
                Ok(())
            }
            _ => invoke(),
        }
    }

    fn extension_report_url(&self, extension_id: &ExtensionId) -> Option<String> {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state
            .model
            .extension(extension_id)
            .map(crate::modules::extension_report_url)
    }

    /// Moves `extension_id`'s tile one place (`delta` is -1 or 1) among the site panel's tiles, and saves the order.
    fn handle_extension_move(&self, extension_id: ExtensionId, delta: i32) -> CommandResult {
        let (order, path, record) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let mut order: Vec<ExtensionId> = state
                .model
                .site_extensions
                .iter()
                .filter_map(|tile| tile.extension_id())
                .collect();
            let Some(at) = order.iter().position(|id| *id == extension_id) else {
                return Err(CommandError::Failed(format!(
                    "`{}` has no tile in the site panel",
                    extension_id.0
                )));
            };
            let to = at as i64 + i64::from(delta.signum());
            if to < 0 || to >= order.len() as i64 {
                return Ok(());
            }
            order.swap(at, to as usize);
            state.model.extension_order = order.clone();
            let record = crate::site_store::record_from_sites(state.model.site_info.values(), &order);
            (order, state.site_store_path.clone(), record)
        };
        if let Some(path) = path
            && let Err(error) = crate::site_store::save_site_store_to(&path, &record)
        {
            eprintln!("zendia: failed to save site-settings.json: {error}");
        }
        self.bus.publish(Event::ExtensionOrderChanged { order });
        Ok(())
    }

    pub(crate) fn handle_settings_or_module_command(&self, command: Command) -> CommandResult {
        match command {
            Command::SettingsOpen { group } => {
                self.request_view(ViewRequest::SettingsOpen { group });
                Ok(())
            }
            Command::SettingsClose => {
                self.request_view(ViewRequest::SettingsClose);
                Ok(())
            }
            Command::SettingsSet { key, value } => {
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    apply_browser_setting(&mut state.model.settings, &key, &value).map_err(|message| {
                        CommandError::InvalidArgument {
                            command: "settings.set".to_string(),
                            message,
                        }
                    })?;
                    state.model.settings.clone()
                };
                if key == "vim.leader" {
                    self.refresh_active_vim_profile();
                }
                if matches!(key.as_str(), "ai.enabled" | "zendia.ai.enabled") && !settings.ai_enabled {
                    let window_ids: Vec<crate::model::WindowId> = {
                        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        state.model.windows.iter().map(|w| w.id).collect()
                    };
                    for id in [
                        crate::agent::AGENT_PANEL_ID,
                        crate::agent::AGENTS_PANEL_ID,
                        crate::webchat::WEBCHAT_PANEL_ID,
                    ] {
                        let request = ViewRequest::PanelClose {
                            panel_id: crate::contributions::SidePanelId::new(id),
                        };
                        self.track_panel_view_request(&request);
                        if window_ids.is_empty() {
                            self.bus.publish(Event::ViewRequested { window: None, request });
                        } else {
                            for wid in &window_ids {
                                self.bus.publish(Event::ViewRequested {
                                    window: Some(*wid),
                                    request: request.clone(),
                                });
                            }
                        }
                    }
                }
                if matches!(
                    key.as_str(),
                    "agent.loop_enabled"
                        | "agent.steal_focus"
                        | "agent.captcha_enabled"
                        | "zendia.captcha.agent"
                        | "agent.captcha_labels"
                        | "zendia.captcha.agent.labels"
                        | "agent.captcha_agent"
                        | "zendia.captcha.agent.driver"
                        | "agent.captcha_model"
                        | "zendia.captcha.agent.model"
                ) && let Some(source) = self.current_agent_source()
                {
                    source.sync_settings(crate::agent_source::AgentSyncSettings {
                        loop_enabled: settings.agent_loop_enabled,
                        steal_focus: settings.agent_steal_focus,
                        captcha_enabled: settings.agent_captcha_enabled,
                        captcha_labels: settings.agent_captcha_labels,
                        captcha_agent: settings.agent_captcha_agent.clone(),
                        captcha_model: settings.agent_captcha_model.clone(),
                    });
                }
                if key == "media.hardware_keys_enabled" {
                    self.sync_mpris();
                }
                if key == "pip.video_toggle_enabled" && !settings.pip_video_toggle_enabled {
                    self.feed_pip_hover_toggle(None);
                }
                if key == "migration.bookmarks_as_pinned_folders" {
                    let dialog = {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        state.model.import_dialog.bookmarks_as_pinned_folders =
                            settings.migration_bookmarks_as_pinned_folders;
                        state.model.import_dialog.clone()
                    };
                    self.bus.publish(Event::ImportDialogChanged { state: dialog });
                }
                if key == "spellcheck.enabled" {
                    self.sync_spellcheck_state_from_backend(false);
                }
                if key == "privacy.block_popups"
                    && let Some(source) = self.current_tab_source()
                {
                    let _ = source.set_blocks_pop_ups(settings.block_popups);
                }
                if key == "privacy.global_privacy_control" {
                    {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        state.model.privacy.global_privacy_control = settings.global_privacy_control;
                    }
                    if let Some(source) = self.current_tab_source() {
                        let _ = source.set_engine_setting(
                            "globalPrivacyControl",
                            if settings.global_privacy_control {
                                "true"
                            } else {
                                "false"
                            },
                        );
                    }
                    self.publish_privacy_state();
                }
                if key.starts_with("translations.") {
                    self.sync_translation_state_from_settings();
                }
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                self.notify_sync_local_change("prefs");
                self.notify_sync_local_change("zendia-prefs");
                if matches!(
                    key.as_str(),
                    "notifications.do_not_disturb" | "notifications.hold_in_fullscreen"
                ) {
                    self.flush_held_web_notifications_if_unheld();
                }
                Ok(())
            }
            Command::SettingsResetGroup { group } => {
                let settings = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    reset_browser_settings_group(&mut state.model.settings, group);
                    state.model.settings.clone()
                };
                if group == SettingsGroupId::Vim {
                    self.refresh_active_vim_profile();
                }
                if group == SettingsGroupId::Agents
                    && let Some(source) = self.current_agent_source()
                {
                    source.sync_settings(crate::agent_source::AgentSyncSettings {
                        loop_enabled: settings.agent_loop_enabled,
                        steal_focus: settings.agent_steal_focus,
                        captcha_enabled: settings.agent_captcha_enabled,
                        captcha_labels: settings.agent_captcha_labels,
                        captcha_agent: settings.agent_captcha_agent.clone(),
                        captcha_model: settings.agent_captcha_model.clone(),
                    });
                }
                if group == SettingsGroupId::Permissions {
                    let defaults = {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        state.model.permission_defaults = crate::permissions::PermissionDefaults::default();
                        state.model.permission_defaults
                    };
                    if let Some(source) = self.current_tab_source() {
                        for kind in [
                            crate::site_info::SitePermissionKind::Notifications,
                            crate::site_info::SitePermissionKind::Location,
                            crate::site_info::SitePermissionKind::Microphone,
                        ] {
                            let _ = source.set_permission_policy(kind, false);
                        }
                    }
                    self.bus.publish(Event::PermissionDefaultsChanged { defaults });
                }
                if group == SettingsGroupId::LookAndFeel {
                    self.handle_theme_set_websites(crate::model::ThemeScheme::default())?;
                    let theme = {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        state.model.theme = crate::model::ThemeSettings::default();
                        state.model.theme.clone()
                    };
                    self.bus.publish(Event::SettingsChanged { theme });
                    self.sync_mpris();
                }
                if group == SettingsGroupId::Privacy {
                    self.sync_privacy_reset_to_engine();
                }
                if group == SettingsGroupId::General {
                    let dialog = {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        state.model.import_dialog.bookmarks_as_pinned_folders =
                            settings.migration_bookmarks_as_pinned_folders;
                        state.model.import_dialog.clone()
                    };
                    self.bus.publish(Event::ImportDialogChanged { state: dialog });
                    self.sync_spellcheck_state_from_backend(true);
                    self.sync_translation_state_from_settings();
                }
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                if group == SettingsGroupId::Permissions {
                    self.flush_held_web_notifications_if_unheld();
                }
                Ok(())
            }
            Command::ExtensionToggle { extension_id } => {
                let next = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state
                        .model
                        .extensions
                        .iter()
                        .find(|e| e.id == extension_id)
                        .map(|e| !e.enabled)
                        .ok_or_else(|| CommandError::Failed(format!("unknown extension `{}`", extension_id.0)))?
                };
                self.handle_settings_or_module_command(Command::ExtensionSetEnabled {
                    extension_id,
                    enabled: next,
                })
            }
            Command::ExtensionSetPrivateAllowed { extension_id, allowed } => {
                if let Some(source) = self.current_extension_source() {
                    return source.set_private_allowed(&extension_id, allowed);
                }
                let extensions = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let Some(ext) = state.model.extensions.iter_mut().find(|e| e.id == extension_id) else {
                        return Err(CommandError::Failed(format!("unknown extension `{}`", extension_id.0)));
                    };
                    ext.private_allowed = allowed && ext.can_run_in_private;
                    state.model.extensions.clone()
                };
                self.bus.publish(Event::ExtensionsChanged { extensions });
                Ok(())
            }
            Command::ExtensionSetEnabled { extension_id, enabled } => {
                if let Some(source) = self.current_extension_source() {
                    let res = source.set_enabled(&extension_id, enabled);
                    if res.is_ok() {
                        let is_amo = {
                            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                            state
                                .model
                                .extensions
                                .iter()
                                .find(|e| e.id == extension_id)
                                .is_some_and(crate::sync::is_amo_syncable_extension)
                        };
                        if is_amo {
                            self.notify_sync_local_change("addons");
                        }
                    }
                    return res;
                }
                let (extensions, contributions, is_amo) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let Some(ext) = state.model.extensions.iter_mut().find(|e| e.id == extension_id) else {
                        return Err(CommandError::Failed(format!("unknown extension `{}`", extension_id.0)));
                    };
                    ext.enabled = enabled;
                    let is_amo = crate::sync::is_amo_syncable_extension(ext);
                    sync_module_contributions(&mut state.model);
                    (
                        state.model.extensions.clone(),
                        state.model.contributions.clone(),
                        is_amo,
                    )
                };
                self.bus.publish(Event::ExtensionsChanged { extensions });
                self.bus.publish(Event::ContributionsChanged { contributions });
                if is_amo {
                    self.notify_sync_local_change("addons");
                }
                Ok(())
            }
            Command::ExtensionSetToolbarPinned { extension_id, pinned } => {
                if let Some(source) = self.current_extension_source() {
                    return source.set_toolbar_pinned(&extension_id, pinned);
                }
                let (extensions, contributions) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let Some(ext) = state.model.extensions.iter_mut().find(|e| e.id == extension_id) else {
                        return Err(CommandError::Failed(format!("unknown extension `{}`", extension_id.0)));
                    };
                    ext.pinned_to_toolbar = pinned;
                    sync_module_contributions(&mut state.model);
                    (state.model.extensions.clone(), state.model.contributions.clone())
                };
                self.bus.publish(Event::ExtensionsChanged { extensions });
                self.bus.publish(Event::ContributionsChanged { contributions });
                Ok(())
            }
            Command::ExtensionInvokeActionFromKeyboard { extension_id } => {
                self.mark_extension_popup_from_keyboard();
                self.handle_settings_or_module_command(Command::ExtensionInvokeAction { extension_id })
            }
            Command::ExtensionInvokeAction { extension_id } => {
                if let Some(source) = self.current_extension_source() {
                    let status = {
                        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        service_status_in(&state.model.services, ServiceId::ExtensionServer)
                    };
                    if !matches!(status, ServiceStatus::Running) {
                        let ext_name = {
                            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                            state
                                .model
                                .extensions
                                .iter()
                                .find(|e| e.id == extension_id)
                                .map(|e| e.name.clone())
                                .unwrap_or_else(|| extension_id.0.clone())
                        };
                        self.show_toast(
                            format!("{ext_name} is paused — ExtensionServer is not running"),
                            None,
                            Some(2800),
                        );
                        return Ok(());
                    }
                    return self.invoke_extension_action(&extension_id, || source.invoke_action(&extension_id));
                }
                let (ext_name, service_status) = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let name = state
                        .model
                        .extensions
                        .iter()
                        .find(|e| e.id == extension_id)
                        .map(|e| e.name.clone())
                        .unwrap_or_else(|| extension_id.0.clone());
                    let status = service_status_in(&state.model.services, ServiceId::ExtensionServer);
                    (name, status)
                };
                let message = if matches!(service_status, ServiceStatus::Running) {
                    format!("{ext_name}: action triggered (ExtensionServer stub)")
                } else {
                    format!("{ext_name} is paused — ExtensionServer is not running")
                };
                self.show_toast(message, None, Some(2800));
                Ok(())
            }
            Command::ExtensionUninstall { extension_id, report } => {
                // Ask the store for the report page before the extension is gone.
                let report_url = report.then(|| self.extension_report_url(&extension_id)).flatten();
                let was_amo = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state
                        .model
                        .extensions
                        .iter()
                        .find(|e| e.id == extension_id)
                        .is_some_and(crate::sync::is_amo_syncable_extension)
                };
                if let Some(source) = self.current_extension_source() {
                    source.remove_confirmed(&extension_id)?;
                    if was_amo {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        state.sync_ids.mark_extension_deleted(&extension_id.0);
                        Self::save_sync_ids_locked(&state);
                        drop(state);
                        self.notify_sync_local_change("addons");
                    }
                } else {
                    self.handle_settings_or_module_command(Command::ExtensionRemove {
                        extension_id: extension_id.clone(),
                    })?;
                }
                if let Some(url) = report_url {
                    crate::BrowserCore::invoke(
                        self,
                        Command::TabNew {
                            url: Some(url),
                            after: None,
                            activate: true,
                        },
                    )?;
                }
                Ok(())
            }
            Command::ExtensionMove { extension_id, delta } => self.handle_extension_move(extension_id, delta),
            Command::ExtensionSetSiteAccess { extension_id, choice } => {
                self.set_site_access_here(&extension_id, choice)
            }
            Command::ExtensionSetSiteRule {
                extension_id,
                sites,
                choice,
            } => self.edit_site_rules(&extension_id, |rules| {
                let choice = choice.unwrap_or_else(|| rules.listed_choice());
                for site in &sites {
                    rules.set(site, choice);
                }
            }),
            Command::ExtensionRemoveSiteRule { extension_id, site } => {
                self.edit_site_rules(&extension_id, |rules| rules.remove(&site))
            }
            Command::ExtensionSetOnlyListed {
                extension_id,
                only_listed,
            } => self.edit_site_rules(&extension_id, |rules| rules.set_only_listed(only_listed)),
            Command::ExtensionChooseSites { extension_id } => {
                self.request_view(ViewRequest::OpenExtensionSites { extension_id });
                Ok(())
            }
            Command::ExtensionReport { extension_id } => match self.extension_report_url(&extension_id) {
                Some(url) => crate::BrowserCore::invoke(
                    self,
                    Command::TabNew {
                        url: Some(url),
                        after: None,
                        activate: true,
                    },
                ),
                None => Err(CommandError::Failed(format!("unknown extension `{}`", extension_id.0))),
            },
            Command::ExtensionRemove { extension_id } => {
                if let Some(source) = self.current_extension_source() {
                    let (removed_ublock, was_amo) = {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        let was_ublock = state
                            .model
                            .extensions
                            .iter()
                            .any(|e| e.id == extension_id && is_ublock_extension(&e.id.0, &e.name));
                        let was_amo = state
                            .model
                            .extensions
                            .iter()
                            .find(|e| e.id == extension_id)
                            .is_some_and(crate::sync::is_amo_syncable_extension);
                        if was_ublock {
                            state.model.shield_enabled = false;
                        }
                        if was_amo {
                            state.sync_ids.mark_extension_deleted(&extension_id.0);
                            Self::save_sync_ids_locked(&state);
                        }
                        (was_ublock, was_amo)
                    };
                    // Removing uBlock turns the Shield off and keeps it off (saved), as the old Zendia did.
                    if removed_ublock {
                        self.bus.publish(Event::ShieldChanged { enabled: false });
                    }
                    let res = source.remove(&extension_id);
                    if res.is_ok() && was_amo {
                        self.notify_sync_local_change("addons");
                    }
                    return res;
                }
                let (extensions, contributions, removed_ublock, was_amo) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let was_ublock = state
                        .model
                        .extensions
                        .iter()
                        .any(|e| e.id == extension_id && is_ublock_extension(&e.id.0, &e.name));
                    let was_amo = state
                        .model
                        .extensions
                        .iter()
                        .find(|e| e.id == extension_id)
                        .is_some_and(crate::sync::is_amo_syncable_extension);
                    let before = state.model.extensions.len();
                    state.model.extensions.retain(|e| e.id != extension_id);
                    if state.model.extensions.len() == before {
                        return Err(CommandError::Failed(format!("unknown extension `{}`", extension_id.0)));
                    }
                    if was_ublock {
                        state.model.shield_enabled = false;
                    }
                    if was_amo {
                        state.sync_ids.mark_extension_deleted(&extension_id.0);
                        Self::save_sync_ids_locked(&state);
                    }
                    sync_module_contributions(&mut state.model);
                    (
                        state.model.extensions.clone(),
                        state.model.contributions.clone(),
                        was_ublock,
                        was_amo,
                    )
                };
                self.bus.publish(Event::ExtensionsChanged { extensions });
                self.bus.publish(Event::ContributionsChanged { contributions });
                if removed_ublock {
                    self.bus.publish(Event::ShieldChanged { enabled: false });
                }
                if was_amo {
                    self.notify_sync_local_change("addons");
                }
                Ok(())
            }
            Command::UblockInvoke { action } => {
                let target_ext = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let running = matches!(
                        service_status_in(&state.model.services, ServiceId::ExtensionServer),
                        ServiceStatus::Running
                    );
                    if !running {
                        None
                    } else {
                        state
                            .model
                            .extensions
                            .iter()
                            .find(|e| e.enabled && is_ublock_extension(&e.id.0, &e.name))
                            .map(|e| e.id.clone())
                    }
                };
                let Some(extension_id) = target_ext else {
                    self.show_toast(
                        "uBlock Origin is turned off or not installed.".to_string(),
                        None,
                        Some(2800),
                    );
                    return Ok(());
                };
                match action.manifest_command() {
                    None => {
                        self.mark_extension_popup_from_keyboard();
                        self.handle_settings_or_module_command(Command::ExtensionInvokeAction { extension_id })
                    }
                    Some(cmd_name) => self.handle_settings_or_module_command(Command::ExtensionInvokeCommand {
                        extension_id,
                        name: cmd_name.to_string(),
                    }),
                }
            }
            Command::ExtensionReload { extension_id } => {
                if let Some(source) = self.current_extension_source() {
                    return source.reload(&extension_id);
                }
                self.show_toast(format!("Reloaded extension {}", extension_id.0), None, Some(2000));
                Ok(())
            }
            Command::ExtensionInstallPath { path } => {
                if let Some(source) = self.current_extension_source() {
                    return source.install_path(&path);
                }
                self.show_toast(
                    format!("Extension install requires ExtensionServer ({path})"),
                    None,
                    Some(2600),
                );
                Ok(())
            }
            Command::ExtensionOpenOptions { extension_id } => {
                let options_url = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state
                        .model
                        .extensions
                        .iter()
                        .find(|e| e.id == extension_id)
                        .and_then(|e| e.options_url.clone())
                };
                let Some(url) = options_url else {
                    return Err(CommandError::Failed(format!(
                        "extension `{}` has no options page",
                        extension_id.0
                    )));
                };
                use crate::BrowserCore;
                self.invoke(Command::TabNew {
                    url: Some(url),
                    after: None,
                    activate: true,
                })
            }
            Command::ExtensionPromptAnswer { token, accepted } => {
                self.feed_extension_prompt(None);
                if let Some(source) = self.current_extension_source() {
                    return source.answer_prompt(token, accepted);
                }
                Ok(())
            }
            Command::ExtensionInstallCancel { install_id } => {
                use crate::BrowserCore;
                let running = self
                    .model()
                    .extension_install
                    .is_some_and(|i| i.install_id == install_id && i.stage.is_running());
                if running {
                    self.feed_extension_install(None);
                }
                if let Some(source) = self.current_extension_source() {
                    return source.cancel_install(install_id);
                }
                Ok(())
            }
            Command::ExtensionInstallRetry { install_id } => {
                if let Some(source) = self.current_extension_source() {
                    return source.retry_install(install_id);
                }
                Ok(())
            }
            Command::ExtensionInstallDismiss { install_id } => {
                use crate::BrowserCore;
                let current = self.model().extension_install;
                if current.as_ref().is_some_and(|i| i.install_id == install_id) {
                    self.feed_extension_install(None);
                }
                // A failed install still holds the store page's request; giving up answers it.
                let failed = current.is_some_and(|i| {
                    i.install_id == install_id
                        && matches!(i.stage, crate::modules::ExtensionInstallStage::Failed { .. })
                });
                if failed && let Some(source) = self.current_extension_source() {
                    return source.cancel_install(install_id);
                }
                Ok(())
            }
            Command::ExtensionContextMenuClick {
                extension_id,
                item_id,
                target_json,
            } => {
                if let Some(source) = self.current_extension_source() {
                    return source.context_menu_clicked(&extension_id, &item_id, &target_json);
                }
                Ok(())
            }
            Command::ExtensionInvokeCommand { extension_id, name } => {
                if let Some(source) = self.current_extension_source() {
                    return source.invoke_command(&extension_id, &name);
                }
                Ok(())
            }
            Command::ExtensionsMenuToggle => {
                self.request_view(ViewRequest::ExtensionsMenuToggle);
                Ok(())
            }
            Command::ServiceSetState { service, status } => {
                self.apply_service_status(service, status);
                Ok(())
            }
            Command::ServiceCycleState { service } => {
                let current = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    service_status_in(&state.model.services, service)
                };
                let next = cycle_service_status(service, &current);
                let label = service_label(service);
                let status_text = service_status_label(&next);
                self.apply_service_status(service, next);
                self.show_toast(format!("{label}: {status_text}"), None, Some(2200));
                Ok(())
            }
            Command::ServiceRestart { service } => {
                if service == ServiceId::ExtensionServer
                    && let Some(source) = self.current_extension_source()
                {
                    self.apply_service_status(service, ServiceStatus::Restarting);
                    source.restart_service()?;
                    self.show_toast("Restarting ExtensionServer…".to_string(), None, Some(2200));
                    return Ok(());
                }
                if service == ServiceId::AgentServer {
                    if !self.ai_features_enabled() {
                        self.show_toast("AI features are turned off.".to_string(), None, Some(2200));
                        return Ok(());
                    }
                    if let Some(source) = self.current_agent_source() {
                        self.apply_service_status(service, ServiceStatus::Restarting);
                        source.restart_service()?;
                        self.show_toast("Restarting AgentServer…".to_string(), None, Some(2200));
                        return Ok(());
                    }
                }
                self.apply_service_status(service, ServiceStatus::Running);
                self.show_toast(format!("{} restarted", service_label(service)), None, Some(2200));
                Ok(())
            }
            _ => unreachable!("non-settings/module command routed to settings_modules handler"),
        }
    }

    pub(crate) fn apply_service_status_pub(&self, service: ServiceId, status: ServiceStatus) {
        self.apply_service_status(service, status);
    }

    fn apply_service_status(&self, service: ServiceId, status: ServiceStatus) {
        let (svc_state, contributions_update) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let svc_state = ServiceState {
                service,
                status: status.clone(),
            };
            if let Some(existing) = state.model.services.iter_mut().find(|s| s.service == service) {
                *existing = svc_state.clone();
            } else {
                state.model.services.push(svc_state.clone());
            }

            let mut contributions_update = None;

            if service == ServiceId::ExtensionServer {
                sync_module_contributions(&mut state.model);
                contributions_update = Some(state.model.contributions.clone());
            }

            (svc_state, contributions_update)
        };

        self.bus.publish(Event::ServiceStateChanged { state: svc_state });
        if let Some(contributions) = contributions_update {
            self.bus.publish(Event::ContributionsChanged { contributions });
        }
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {

    /// Remembers the rules it is told, like the ExtensionServer.
    #[derive(Default)]
    struct Rules {
        told: std::sync::Mutex<Vec<SiteRules>>,
        invoked: std::sync::Mutex<usize>,
        offered: std::sync::Mutex<Vec<std::path::PathBuf>>,
        gone: std::sync::atomic::AtomicBool,
    }

    impl crate::extension_source::ExtensionSource for Rules {
        fn invoke_action(&self, _: &ExtensionId) -> CommandResult {
            *self.invoked.lock().unwrap() += 1;
            Ok(())
        }
        fn set_site_rules(&self, _: &ExtensionId, rules: &SiteRules) -> CommandResult {
            if self.gone.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(CommandError::Failed("no server".to_string()));
            }
            self.told.lock().unwrap().push(rules.clone());
            Ok(())
        }
        fn set_enabled(&self, _: &ExtensionId, _: bool) -> CommandResult {
            Ok(())
        }
        fn set_toolbar_pinned(&self, _: &ExtensionId, _: bool) -> CommandResult {
            Ok(())
        }
        fn remove(&self, _: &ExtensionId) -> CommandResult {
            Ok(())
        }
        fn reload(&self, _: &ExtensionId) -> CommandResult {
            Ok(())
        }
        fn install_path(&self, _: &str) -> CommandResult {
            Ok(())
        }
        fn offer_package(&self, path: &std::path::Path) -> CommandResult {
            self.offered.lock().unwrap().push(path.to_path_buf());
            Ok(())
        }
        fn answer_prompt(&self, _: u64, _: bool) -> CommandResult {
            Ok(())
        }
        fn context_menu_items(&self, _: &str) -> Vec<crate::modules::ExtensionContextMenuItem> {
            Vec::new()
        }
        fn context_menu_clicked(&self, _: &ExtensionId, _: &str, _: &str) -> CommandResult {
            Ok(())
        }
        fn invoke_command(&self, _: &ExtensionId, _: &str) -> CommandResult {
            Ok(())
        }
        fn restart_service(&self) -> CommandResult {
            Ok(())
        }
    }

    /// A download folder that remembers which files were opened with the system's apps.
    #[derive(Default)]
    struct Opener(std::sync::Mutex<Vec<std::path::PathBuf>>);

    impl crate::download_source::DownloadSource for Opener {
        fn default_download_dir(&self) -> std::path::PathBuf {
            std::env::temp_dir()
        }
        fn start(&self, _: &crate::model::Download, _: zendia_download_protocol::DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn pause(&self, _: &crate::model::Download) -> CommandResult {
            Ok(())
        }
        fn resume(&self, _: &crate::model::Download, _: zendia_download_protocol::DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn retry(&self, _: &crate::model::Download, _: zendia_download_protocol::DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn cancel(&self, _: &crate::model::Download) -> CommandResult {
            Ok(())
        }
        fn remove(&self, _: &crate::model::Download, _: bool) -> CommandResult {
            Ok(())
        }
        fn open_file(&self, path: &std::path::Path) -> CommandResult {
            self.0.lock().unwrap().push(path.to_path_buf());
            Ok(())
        }
    }

    #[test]
    fn a_downloaded_extension_opens_with_the_install_prompt() {
        let (core, extensions, _) = on_page("https://example.org/");
        let opener = std::sync::Arc::new(Opener::default());
        core.attach_download_source(opener.clone());
        let dir = std::env::temp_dir().join(format!("zendia-open-download-{}", crate::passwords::new_guid()));
        std::fs::create_dir_all(&dir).unwrap();
        let open = |name: &str| {
            let path = dir.join(name);
            std::fs::write(&path, "x").unwrap();
            core.invoke(Command::DebugSampleDownload).unwrap();
            let id = {
                let mut state = core.lock_state();
                let download = state.model.downloads.last_mut().unwrap();
                download.simulated = false;
                download.status = crate::model::DownloadStatus::Completed;
                download.filename = name.to_string();
                download.target_path = Some(path.to_string_lossy().into_owned());
                download.id
            };
            core.invoke(Command::DownloadOpen { download_id: id }).unwrap();
            path
        };
        let packages = vec![open("dark_reader.xpi"), open("Tool.CRX")];
        let others = vec![open("archive.zip"), open("notes.txt")];
        assert_eq!(*extensions.offered.lock().unwrap(), packages);
        assert_eq!(*opener.0.lock().unwrap(), others);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A browser with one extension, on `url`.
    fn on_page(url: &str) -> (StubBackend, std::sync::Arc<Rules>, crate::modules::ExtensionInfo) {
        let core = StubBackend::new();
        let source = std::sync::Arc::new(Rules::default());
        core.attach_extension_source(source.clone());
        let ext = crate::modules::sample_extensions().remove(0);
        let mut state = core.state.lock().unwrap();
        state.model.extensions = vec![ext.clone()];
        state.model.toasts.clear();
        for service in &mut state.model.services {
            service.status = ServiceStatus::Running;
        }
        let active = state.model.active_tab().unwrap().id;
        state.model.tabs.iter_mut().find(|tab| tab.id == active).unwrap().url = url.to_string();
        drop(state);
        (core, source, ext)
    }

    fn run(
        core: &StubBackend,
        name: &str,
        ext: &crate::modules::ExtensionInfo,
        args: &[(&str, &str)],
    ) -> CommandResult {
        let mut all = vec![("extension_id".to_string(), ext.id.0.clone())];
        all.extend(args.iter().map(|(key, value)| (key.to_string(), value.to_string())));
        core.invoke(Command::from_name_and_args(name, &all)?)
    }

    #[test]
    fn site_commands_edit_the_rules_and_tell_the_server() {
        let (core, source, ext) = on_page("https://www.youtube.com/watch?v=1");
        let rules = || core.model().extensions[0].site_rules.clone();
        run(&core, "extension.set_site_access", &ext, &[("choice", "never")]).unwrap();
        assert_eq!(rules().choice_for("youtube.com"), SiteChoice::Off);
        assert_eq!(source.told.lock().unwrap().last(), Some(&rules()));
        let toast = core.model().toasts.last().cloned().unwrap();
        assert_eq!(toast.message, ext.name);
        assert_eq!(toast.description.as_deref(), Some("Off on youtube.com"));
        assert_eq!(toast.action.unwrap().command, "navigation.reload");

        run(
            &core,
            "extension.set_site_rule",
            &ext,
            &[("site", "a.com, https://www.b.com/x")],
        )
        .unwrap();
        assert_eq!(rules().sentence(), "Runs on every website except 3 websites");
        run(&core, "extension.remove_site_rule", &ext, &[("site", "a.com")]).unwrap();
        run(&core, "extension.set_only_listed", &ext, &[]).unwrap();
        run(&core, "extension.set_site_rule", &ext, &[("site", "c.com")]).unwrap();
        assert_eq!(rules().sentence(), "Runs only on c.com");
        assert!(run(&core, "extension.set_site_rule", &ext, &[("site", "not a site")]).is_err());
        assert!(run(&core, "extension.set_site_access", &ext, &[("choice", "perhaps")]).is_err());

        let before = rules();
        source.gone.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(run(&core, "extension.remove_site_rule", &ext, &[("site", "c.com")]).is_err());
        assert_eq!(rules(), before, "what the server never heard of is not shown as done");
    }

    #[test]
    fn an_older_snapshot_does_not_undo_an_edit() {
        let (core, source, ext) = on_page("https://a.com/");
        run(&core, "extension.set_site_rule", &ext, &[("site", "a.com")]).unwrap();
        let edited = core.model().extensions[0].site_rules.clone();
        core.feed_extensions_snapshot(vec![ext.clone()], Vec::new());
        assert_eq!(core.model().extensions[0].site_rules, edited);
        assert_eq!(
            *source.told.lock().unwrap(),
            [edited.clone(), edited.clone()],
            "told again"
        );
        let mut newer = ext.clone();
        newer.site_rules = SiteRules {
            revision: 9,
            ..SiteRules::default()
        };
        core.feed_extensions_snapshot(vec![newer.clone()], Vec::new());
        assert_eq!(core.model().extensions[0].site_rules, newer.site_rules);
        assert_eq!(source.told.lock().unwrap().len(), 2);
    }

    #[test]
    fn clicking_an_extension_that_is_off_offers_to_run_it() {
        let (core, source, ext) = on_page("https://a.com/");
        let click = || run(&core, "extension.invoke_action", &ext, &[]).unwrap();
        let toast = || core.model().toasts.last().cloned();
        run(&core, "extension.set_site_rule", &ext, &[("site", "a.com")]).unwrap();
        click();
        assert_eq!(*source.invoked.lock().unwrap(), 0);
        let offer = toast().unwrap().action.unwrap();
        assert_eq!(offer.label, "Run Here");
        core.invoke(Command::from_name_and_args(&offer.command, &offer.command_args).unwrap())
            .unwrap();
        assert_eq!(
            core.model().extensions[0].site_rules.choice_for("a.com"),
            SiteChoice::On
        );

        run(&core, "extension.set_site_access", &ext, &[("always", "false")]).unwrap();
        click();
        assert_eq!(*source.invoked.lock().unwrap(), 1);
        assert_eq!(
            toast().unwrap().description.as_deref(),
            Some("Runs for this visit to a.com")
        );
        core.state.lock().unwrap().model.extensions[0].site_clicked = true;
        core.state.lock().unwrap().model.toasts.clear();
        click();
        assert!(toast().is_none(), "said once a visit");
    }

    #[test]
    fn private_windows_show_only_extensions_allowed_in_them() {
        let core = StubBackend::new();
        let ext = crate::modules::sample_extensions().remove(0);
        let id = ext.id.clone();
        {
            let mut state = core.state.lock().unwrap();
            state.model.extensions = vec![ext];
            sync_module_contributions(&mut state.model);
        }
        let shows = |core: &StubBackend| {
            let model = core.model();
            (
                model.extension_shows_here(&id),
                model.toolbar_items_here().len() == model.contributions.toolbar_items.len(),
            )
        };
        assert_eq!(shows(&core), (true, true));
        core.invoke(Command::from_name_and_args("window.new_private", &[]).unwrap())
            .unwrap();
        assert!(core.model().is_private_window());
        assert_eq!(shows(&core), (true, true), "allowed in private windows");
        core.invoke(Command::ExtensionSetPrivateAllowed {
            extension_id: id.clone(),
            allowed: false,
        })
        .unwrap();
        assert!(!core.model().extension_shows_here(&id));
        let model = core.model();
        assert!(!model.toolbar_items_here().iter().any(|item| matches!(
            &item.source,
            crate::contributions::ContributionSource::Extension { extension_id } if extension_id == id.as_str()
        )));
    }

    use super::*;
    use crate::BrowserCore;
    use crate::modules::SAMPLE_EXTENSION_ID;
    use crate::settings::{GlanceTrigger, PinnedTabCloseBehavior};

    #[test]
    fn settings_open_and_set_commands_round_trip() {
        let core = StubBackend::new();
        let sub = core.subscribe();

        let open_cmd = Command::from_name_and_args("settings.open", &[("group".into(), "glance".into())]).unwrap();
        core.invoke(open_cmd).unwrap();
        assert_eq!(
            sub.try_recv(),
            Ok(Event::ViewRequested {
                window: None,
                request: ViewRequest::SettingsOpen {
                    group: Some(SettingsGroupId::Glance),
                },
            })
        );

        let set_cmd = Command::from_name_and_args(
            "settings.set",
            &[("key".into(), "glance.trigger".into()), ("value".into(), "ctrl".into())],
        )
        .unwrap();
        core.invoke(set_cmd).unwrap();
        assert_eq!(core.model().settings.glance_trigger, GlanceTrigger::Ctrl);

        let set_pinned = Command::SettingsSet {
            key: "pinned.close_shortcut_behavior".to_string(),
            value: "close".to_string(),
        };
        core.invoke(set_pinned).unwrap();
        assert_eq!(
            core.model().settings.pinned_tab_close_behavior,
            PinnedTabCloseBehavior::Close
        );

        let mut model = core.model();
        core.invoke(Command::SettingsResetGroup {
            group: SettingsGroupId::Glance,
        })
        .unwrap();
        while let Ok(ev) = sub.try_recv() {
            model.apply_event(&ev);
        }
        assert_eq!(model.settings.glance_trigger, GlanceTrigger::Alt);
    }

    #[test]
    fn extension_and_service_cycle_commands_update_model_and_contributions() {
        let core = StubBackend::new();
        let sub = core.subscribe();
        let mut view_model = core.model();

        // Start ExtensionServer and pin sample extension to toolbar.
        core.invoke(Command::ServiceSetState {
            service: ServiceId::ExtensionServer,
            status: ServiceStatus::Running,
        })
        .unwrap();
        core.invoke(Command::ExtensionSetToolbarPinned {
            extension_id: ExtensionId::new(SAMPLE_EXTENSION_ID),
            pinned: true,
        })
        .unwrap();
        while let Ok(ev) = sub.try_recv() {
            view_model.apply_event(&ev);
        }
        let ext_item = view_model
            .contributions
            .toolbar_items
            .iter()
            .find(|item| matches!(item.source, ContributionSource::Extension { .. }))
            .expect("pinned sample extension should contribute a toolbar button");
        assert!(ext_item.enabled);
        assert!(
            view_model.site_extensions.is_empty(),
            "pinned extension must leave the site panel (single-location rule)"
        );

        // Cycle ExtensionServer -> Restarting -> Stopped -> Running.
        core.invoke(Command::ServiceCycleState {
            service: ServiceId::ExtensionServer,
        })
        .unwrap();
        assert_eq!(
            service_status_in(&core.model().services, ServiceId::ExtensionServer),
            ServiceStatus::Restarting
        );
        core.invoke(Command::ServiceCycleState {
            service: ServiceId::ExtensionServer,
        })
        .unwrap();
        assert!(matches!(
            service_status_in(&core.model().services, ServiceId::ExtensionServer),
            ServiceStatus::Stopped { .. }
        ));
        let paused_item = core
            .model()
            .contributions
            .toolbar_items
            .into_iter()
            .find(|item| matches!(item.source, ContributionSource::Extension { .. }))
            .unwrap();
        assert!(!paused_item.enabled);

        // Unpin extension removes it from toolbar contributions and restores it to the site panel.
        core.invoke(Command::ExtensionSetToolbarPinned {
            extension_id: ExtensionId::new(SAMPLE_EXTENSION_ID),
            pinned: false,
        })
        .unwrap();
        while let Ok(ev) = sub.try_recv() {
            view_model.apply_event(&ev);
        }
        assert!(
            !core
                .model()
                .contributions
                .toolbar_items
                .iter()
                .any(|item| matches!(item.source, ContributionSource::Extension { .. }))
        );
        assert_eq!(
            view_model.site_extensions.len(),
            1,
            "unpinned extension must return to the site panel in view model"
        );
        assert_eq!(view_model.site_extensions[0].badge_text.as_deref(), Some("4"));
    }

    #[test]
    fn extensions_open_parses_to_settings_extensions_group() {
        let cmd = Command::from_name_and_args("extensions.open", &[]).unwrap();
        assert_eq!(
            cmd,
            Command::SettingsOpen {
                group: Some(SettingsGroupId::Extensions),
            }
        );
    }

    #[test]
    fn ublock_popup_marks_compact_auto_toggle_and_panel_rules_match_fork() {
        use crate::agent::AGENT_PANEL_ID;
        use crate::contributions::{SidePanelId, SidePanelLayout};
        use crate::model::CompactHide;
        use crate::webchat::WEBCHAT_PANEL_ID;

        let core = StubBackend::new();
        let sub = core.subscribe();

        // CFG-03: Enabling vim mode auto-enables compact mode (`Both`) until user customizes compact mode.
        assert!(!core.model().layout.compact_mode);
        core.invoke(Command::VimSetEnabled { enabled: true }).unwrap();
        assert!(core.model().layout.compact_mode);
        assert_eq!(core.model().layout.compact_hide, CompactHide::Both);
        core.invoke(Command::VimSetEnabled { enabled: false }).unwrap();
        assert!(!core.model().layout.compact_mode);

        core.invoke(Command::LayoutSetCompactMode { enabled: false }).unwrap();
        assert!(core.user_customized_compact());
        core.invoke(Command::VimSetEnabled { enabled: true }).unwrap();
        assert!(!core.model().layout.compact_mode);
        core.invoke(Command::from_name_and_args("layout.reset", &[]).unwrap())
            .unwrap();
        assert!(!core.user_customized_compact());
        assert!(core.model().layout.compact_mode);

        // EXT-06 & EXT-01: When ExtensionServer is stopped, ublock.popup toasts; when running, marks popup keyboard-opened.
        core.invoke(Command::ServiceSetState {
            service: ServiceId::ExtensionServer,
            status: ServiceStatus::Stopped { reason: None },
        })
        .unwrap();
        core.invoke(Command::from_name_and_args("ublock.popup", &[]).unwrap())
            .unwrap();
        assert!(
            core.model()
                .toasts
                .iter()
                .any(|t| t.message == "uBlock Origin is turned off or not installed.")
        );

        core.invoke(Command::ServiceSetState {
            service: ServiceId::ExtensionServer,
            status: ServiceStatus::Running,
        })
        .unwrap();
        while sub.try_recv().is_ok() {}
        core.invoke(Command::from_name_and_args("ublock.popup", &[]).unwrap())
            .unwrap();
        core.open_extension_popup(ExtensionId::new(SAMPLE_EXTENSION_ID), "ext://popup.html".to_string());
        let mut saw_kbd_popup = false;
        while let Ok(ev) = sub.try_recv() {
            if let Event::ViewRequested {
                request: ViewRequest::ExtensionPopupOpen { from_keyboard, .. },
                ..
            } = ev
            {
                saw_kbd_popup = from_keyboard;
            }
        }
        assert!(saw_kbd_popup, "ublock.popup should mark popup as keyboard-opened");

        // AGK-06 & AGK-07: `agent.select_and_open` selects the agent and closes WebChat; Explorer closes non-Split Agent panel.
        core.invoke(Command::PanelOpen {
            panel_id: SidePanelId::new(WEBCHAT_PANEL_ID),
            focus: true,
        })
        .unwrap();
        while sub.try_recv().is_ok() {}
        core.invoke(
            Command::from_name_and_args("agent.select_and_open", &[("agent_id".into(), "codex".into())]).unwrap(),
        )
        .unwrap();
        assert_eq!(core.model().default_agent_id.unwrap().0, "codex");
        let mut closed_webchat = false;
        while let Ok(ev) = sub.try_recv() {
            if matches!(
                ev,
                Event::ViewRequested {
                    request: ViewRequest::PanelClose { ref panel_id },
                    ..
                } if panel_id.as_str() == WEBCHAT_PANEL_ID
            ) {
                closed_webchat = true;
            }
        }
        assert!(closed_webchat);

        core.invoke(Command::ExplorerOpen).unwrap();
        let mut closed_float_agent = false;
        while let Ok(ev) = sub.try_recv() {
            if matches!(
                ev,
                Event::ViewRequested {
                    request: ViewRequest::PanelClose { ref panel_id },
                    ..
                } if panel_id.as_str() == AGENT_PANEL_ID
            ) {
                closed_float_agent = true;
            }
        }
        assert!(closed_float_agent, "floating agent panel should close on Explorer open");
        core.invoke(Command::ExplorerClose).unwrap();

        core.invoke(Command::PanelSetLayout {
            panel_id: SidePanelId::new(AGENT_PANEL_ID),
            layout: SidePanelLayout::Split,
        })
        .unwrap();
        core.invoke(Command::PanelOpen {
            panel_id: SidePanelId::new(AGENT_PANEL_ID),
            focus: true,
        })
        .unwrap();
        while sub.try_recv().is_ok() {}
        core.invoke(Command::ExplorerOpen).unwrap();
        let mut closed_split_agent = false;
        while let Ok(ev) = sub.try_recv() {
            if matches!(
                ev,
                Event::ViewRequested {
                    request: ViewRequest::PanelClose { ref panel_id },
                    ..
                } if panel_id.as_str() == AGENT_PANEL_ID
            ) {
                closed_split_agent = true;
            }
        }
        assert!(!closed_split_agent, "split agent panel must stay open on Explorer open");
    }
}
