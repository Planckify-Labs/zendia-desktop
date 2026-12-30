/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Stub backend handlers for the unified drag-and-drop commands (`tab.new_at`, `space.open_url`, `dnd.drop`).

use super::StubBackend;
use crate::BrowserCore;
use crate::commands::{Command, CommandError, CommandResult};
use crate::dnd::{self, DragPayload, DropAskTarget, DropTarget};
use crate::model::{SpaceId, TabId, TabMoveTarget};
use crate::tab_source::TabSource;
use std::sync::Arc;

impl StubBackend {
    pub(super) fn handle_dnd_command(&self, command: Command, tab_source: Option<Arc<dyn TabSource>>) -> CommandResult {
        match command {
            Command::TabNewAt { url, target, activate } => {
                self.handle_tab_new_at(url, target, activate, tab_source.as_ref())
            }
            Command::SpaceOpenUrl {
                space_id,
                url,
                activate,
            } => self.handle_space_open_url(space_id, url, activate, tab_source.as_ref()),
            Command::DndDrop {
                target,
                payload,
                in_background,
            } => self.handle_dnd_drop(target, payload, in_background),
            Command::DndAsk {
                payload,
                target,
                prompt_id,
            } => self.handle_dnd_ask(payload, target, prompt_id),
            other => Err(CommandError::UnknownCommand(other.name().to_string())),
        }
    }

    fn open_tab_in_current_window(
        &self,
        command: &str,
        url: Option<&str>,
        tab_source: Option<&Arc<dyn TabSource>>,
    ) -> Result<TabId, CommandError> {
        let wid = self.invoking_or_focused_window();
        let is_private = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.last_opened_tab = None;
            state.suppress_bg_tab_toast = true;
            state.model.window(wid).is_some_and(|w| w.is_private)
        };
        let open_result = match tab_source {
            Some(source) => source.new_tab_in_window(wid, url, None, false, is_private),
            None => self.handle_stub_tab_new_in_window(wid, url.map(str::to_string), None, false),
        };
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.suppress_bg_tab_toast = false;
        open_result?;
        state
            .last_opened_tab
            .take()
            .ok_or_else(|| CommandError::Failed(format!("{command}: no tab was opened")))
    }

    fn handle_tab_new_at(
        &self,
        url: Option<String>,
        target: TabMoveTarget,
        activate: bool,
        tab_source: Option<&Arc<dyn TabSource>>,
    ) -> CommandResult {
        let new_tab = self.open_tab_in_current_window("tab.new_at", url.as_deref(), tab_source)?;
        self.handle_tab_move(new_tab, target)?;
        if activate {
            if let TabMoveTarget::Normal {
                space_id: Some(space_id),
                ..
            }
            | TabMoveTarget::Pinned {
                space_id: Some(space_id),
                ..
            } = target
            {
                let needs_switch = {
                    let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.model.active_space != Some(space_id) && state.model.space(space_id).is_some()
                };
                if needs_switch {
                    let _ = self.handle_space_switch(space_id);
                }
            }
            self.invoke(Command::TabActivate { tab_id: new_tab })?;
        }
        Ok(())
    }

    fn handle_space_open_url(
        &self,
        space_id: SpaceId,
        url: String,
        activate: bool,
        tab_source: Option<&Arc<dyn TabSource>>,
    ) -> CommandResult {
        {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.model.space(space_id).is_none() {
                return Err(CommandError::TargetNotFound {
                    command: "space.open_url".to_string(),
                    target: format!("space {}", space_id.0),
                });
            }
        }
        let target = TabMoveTarget::Normal {
            space_id: Some(space_id),
            index: usize::MAX,
        };
        self.handle_tab_new_at(Some(url), target, activate, tab_source)
    }

    fn handle_dnd_ask(&self, payload: DragPayload, target: DropAskTarget, prompt_id: Option<String>) -> CommandResult {
        let refused = |message: &str| CommandError::InvalidArgument {
            command: "dnd.ask".to_string(),
            message: message.to_string(),
        };
        let accepted = match &target {
            DropAskTarget::Agent => dnd::accepts_drop(&DropTarget::AgentComposer, &payload),
            DropAskTarget::WebChat { site_id, .. } => dnd::accepts_drop(
                &DropTarget::WebChat {
                    site_id: site_id.clone(),
                },
                &payload,
            ),
        };
        if !accepted {
            return Err(refused("the agent and web chat do not take this payload"));
        }
        if let Some(ref id) = prompt_id {
            let kind = dnd::drop_ask_kind(&payload).ok_or_else(|| refused("this payload takes no prompt"))?;
            let custom_json = {
                let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.model.settings.webchat_custom_prompts_json.clone()
            };
            let fits = crate::webchat::find_prompt(id, kind, &custom_json)
                .is_some_and(|prompt| prompt.on.is_empty() || prompt.on.contains(&kind));
            if !fits {
                return Err(refused(&format!("no prompt `{id}` for this payload")));
            }
        }
        if let DropAskTarget::WebChat {
            site_id: Some(site_id), ..
        } = &target
        {
            let known = {
                let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.model.chat_sites.iter().any(|s| &s.id == site_id)
            };
            if !known {
                return Err(refused(&format!("unknown web chat site `{}`", site_id.0)));
            }
        }
        // Tabs dropped on the agent are mentioned, not read: the agent works on the live tab.
        if target == DropAskTarget::Agent
            && prompt_id.is_none()
            && let DragPayload::Tabs { tab_ids } = &payload
        {
            return self.invoke(Command::AgentMention {
                tab_ids: tab_ids.clone(),
            });
        }
        self.request_view(crate::events::ViewRequest::DndAsk {
            payload,
            target,
            prompt_id,
        });
        Ok(())
    }

    fn handle_dnd_drop(&self, target: DropTarget, payload: DragPayload, in_background: bool) -> CommandResult {
        if !dnd::accepts_drop(&target, &payload) {
            return Err(CommandError::InvalidArgument {
                command: "dnd.drop".to_string(),
                message: "drop target does not accept this payload".to_string(),
            });
        }
        let (search_engine, bg_tab_target) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let bg = match target {
                DropTarget::Tab { tab_id } if state.model.is_background_tab(tab_id) => {
                    Some((tab_id, state.model.is_tab_unloaded(tab_id)))
                }
                _ => None,
            };
            (state.model.search_engine.clone(), bg)
        };
        if let Some((tab_id, is_unloaded)) = bg_tab_target {
            if matches!(payload, DragPayload::Tabs { .. }) {
                return Err(CommandError::InvalidArgument {
                    command: "dnd.drop".to_string(),
                    message: "cannot group main sidebar tabs onto a background tab".to_string(),
                });
            }
            if is_unloaded {
                self.invoke(Command::BackgroundTabWake { tab_id })?;
            }
        }
        let commands = dnd::commands_for_drop(&target, &payload, &search_engine, in_background);
        for cmd in commands {
            let effective = if bg_tab_target.is_some() {
                match cmd {
                    Command::TabNew { url, .. } => Command::BackgroundTabNew { url, open_ui: false },
                    other => other,
                }
            } else {
                cmd
            };
            self.invoke(effective)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dnd::{DragPayload, DropTarget};
    use crate::model::{HistoryEntryId, SpaceId, TabMoveTarget};
    use crate::split::DropZone;

    #[test]
    fn dnd_ask_parses_checks_and_reaches_the_view() {
        let core = StubBackend::new();
        let rx = core.subscribe();
        let site = core.model().chat_sites[0].id.clone();
        let cmd = Command::from_name_and_args(
            "dnd.ask",
            &[
                ("target".to_string(), "webchat".to_string()),
                ("site_id".to_string(), site.0.clone()),
                ("kind".to_string(), "text".to_string()),
                ("text".to_string(), "hello".to_string()),
                ("prompt_id".to_string(), "explain".to_string()),
            ],
        )
        .unwrap();
        core.invoke(cmd).unwrap();
        let mut seen = false;
        while let Ok(event) = rx.try_recv() {
            if let crate::events::Event::ViewRequested {
                request: crate::events::ViewRequest::DndAsk { prompt_id, target, .. },
                ..
            } = event
            {
                assert_eq!(prompt_id.as_deref(), Some("explain"));
                assert_eq!(
                    target,
                    DropAskTarget::WebChat {
                        site_id: Some(site.clone()),
                        all: false
                    }
                );
                seen = true;
            }
        }
        assert!(seen);
        // A prompt that does not fit the payload, files with a prompt, and unknown sites are refused.
        let text = DragPayload::Text { text: "hi".into() };
        assert!(
            core.invoke(Command::DndAsk {
                payload: text.clone(),
                target: DropAskTarget::Agent,
                prompt_id: Some("describe".into()),
            })
            .is_err()
        );
        assert!(
            core.invoke(Command::DndAsk {
                payload: DragPayload::Files {
                    paths: vec!["/tmp/x.pdf".into()]
                },
                target: DropAskTarget::Agent,
                prompt_id: Some("summarize".into()),
            })
            .is_err()
        );
        assert!(
            core.invoke(Command::DndAsk {
                payload: text,
                target: DropAskTarget::WebChat {
                    site_id: Some(crate::model::ChatSiteId::new("nope")),
                    all: false
                },
                prompt_id: None,
            })
            .is_err()
        );
    }

    #[test]
    fn tab_new_at_inserts_at_requested_index_in_space() {
        let core = StubBackend::new();
        let active_space = core.model().active_space.unwrap();
        let before: Vec<TabId> = core
            .model()
            .normal_tabs_in_space(active_space)
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert!(!before.is_empty());

        core.invoke(Command::TabNewAt {
            url: Some("https://dropped.example/at-start".into()),
            target: TabMoveTarget::Normal {
                space_id: Some(active_space),
                index: 0,
            },
            activate: true,
        })
        .unwrap();

        let after = core.model();
        let normals = after.normal_tabs_in_space(active_space);
        assert_eq!(normals.len(), before.len() + 1);
        assert_eq!(normals[0].url, "https://dropped.example/at-start");
        assert_eq!(after.active_tab, Some(normals[0].id));
    }

    #[test]
    fn space_open_url_opens_in_target_space_and_switches() {
        let core = StubBackend::new();
        let other_space = SpaceId(2);
        assert!(core.model().space(other_space).is_some());
        let before_count = core.model().normal_tabs_in_space(other_space).len();

        core.invoke(Command::SpaceOpenUrl {
            space_id: other_space,
            url: "https://work.example/task".into(),
            activate: true,
        })
        .unwrap();

        let model = core.model();
        assert_eq!(model.active_space, Some(other_space));
        let normals = model.normal_tabs_in_space(other_space);
        assert_eq!(normals.len(), before_count + 1);
        assert_eq!(normals.last().unwrap().url, "https://work.example/task");
        assert_eq!(model.active_tab, Some(normals.last().unwrap().id));
    }

    #[test]
    fn dnd_drop_handles_tab_load_split_edge_and_address_bar_search() {
        let core = StubBackend::new();
        let active = core.model().active_tab.unwrap();

        // Drop a history entry onto a tab -> loads URL in that tab.
        core.invoke(Command::DndDrop {
            target: DropTarget::Tab { tab_id: active },
            payload: DragPayload::HistoryEntry {
                entry_id: HistoryEntryId(1),
                url: "https://history.example/page".into(),
                title: "History Page".into(),
            },
            in_background: false,
        })
        .unwrap();
        assert_eq!(core.model().tab(active).unwrap().url, "https://history.example/page");

        // Drop a link onto the Left split edge -> creates a split group with the new tab on the left.
        core.invoke(Command::DndDrop {
            target: DropTarget::SplitEdge {
                target_tab_id: active,
                zone: DropZone::Left,
            },
            payload: DragPayload::Link {
                url: "https://split.example/left".into(),
                title: Some("Split Left".into()),
            },
            in_background: false,
        })
        .unwrap();
        let model = core.model();
        let group = model.active_split_group().expect("split group created");
        assert_eq!(group.tab_ids.len(), 2);
        assert_eq!(model.tab(group.tab_ids[0]).unwrap().url, "https://split.example/left");
        assert_eq!(group.tab_ids[1], active);

        // Drop plain text onto the address bar -> searches with active search engine.
        core.invoke(Command::DndDrop {
            target: DropTarget::AddressBar,
            payload: DragPayload::Text {
                text: "ladybird browser".into(),
            },
            in_background: false,
        })
        .unwrap();
        let active_url = core.model().active_tab().unwrap().url.clone();
        assert!(
            active_url.contains("ladybird") && active_url.contains("browser"),
            "expected search URL, got {active_url}"
        );
    }

    #[test]
    fn dnd_drop_rejects_javascript_uri() {
        let core = StubBackend::new();
        let result = core.invoke(Command::DndDrop {
            target: DropTarget::AddressBar,
            payload: DragPayload::Link {
                url: "javascript:alert(1)".into(),
                title: None,
            },
            in_background: false,
        });
        assert!(result.is_err());
    }

    #[test]
    fn command_parser_roundtrips_split_open_url_zone_and_dnd_drop() {
        let cmd = Command::from_name_and_args(
            "split.open_url",
            &[
                ("url".into(), "https://example.org".into()),
                ("zone".into(), "top".into()),
            ],
        )
        .unwrap();
        assert_eq!(
            cmd,
            Command::SplitOpenUrl {
                tab_id: None,
                url: "https://example.org".into(),
                zone: Some(DropZone::Top),
            }
        );

        let drop_cmd = Command::from_name_and_args(
            "dnd.drop",
            &[
                ("target".into(), "space".into()),
                ("space_id".into(), "2".into()),
                ("kind".into(), "link".into()),
                ("url".into(), "https://example.org/x".into()),
            ],
        )
        .unwrap();
        assert_eq!(drop_cmd.name(), "dnd.drop");
    }

    #[test]
    fn dnd_drop_onto_webchat_publishes_attach_and_drop_data_view_requests() {
        use crate::events::{Event, ViewRequest};
        use crate::model::ChatSiteId;
        use std::path::PathBuf;

        let core = StubBackend::new();
        let sub = core.subscribe();

        // File drop -> WebChatAttach view request.
        core.invoke(Command::DndDrop {
            target: DropTarget::WebChat {
                site_id: Some(ChatSiteId::new("chatgpt")),
            },
            payload: DragPayload::Files {
                paths: vec![PathBuf::from("/tmp/sample.txt")],
            },
            in_background: false,
        })
        .unwrap();

        let mut saw_file_attach = false;
        while let Ok(ev) = sub.try_recv() {
            if let Event::ViewRequested {
                request: ViewRequest::WebChatAttach { site_id, paths, image },
                ..
            } = ev
            {
                assert_eq!(site_id, Some(ChatSiteId::new("chatgpt")));
                assert_eq!(paths, vec![PathBuf::from("/tmp/sample.txt")]);
                assert!(image.is_none());
                saw_file_attach = true;
            }
        }
        assert!(saw_file_attach);

        // Image drop -> WebChatAttach with image payload and source tab.
        let img_cmd = Command::from_name_and_args(
            "dnd.drop",
            &[
                ("target".into(), "webchat".into()),
                ("site_id".into(), "claude".into()),
                ("kind".into(), "image".into()),
                ("url".into(), "https://example.org/pic.png".into()),
                ("tab_id".into(), "7".into()),
            ],
        )
        .unwrap();
        core.invoke(img_cmd).unwrap();

        let mut saw_image_attach = false;
        while let Ok(ev) = sub.try_recv() {
            if let Event::ViewRequested {
                request:
                    ViewRequest::WebChatAttach {
                        site_id,
                        paths,
                        image: Some(img),
                    },
                ..
            } = ev
            {
                assert_eq!(site_id, Some(ChatSiteId::new("claude")));
                assert!(paths.is_empty());
                assert_eq!(img.url.as_deref(), Some("https://example.org/pic.png"));
                assert_eq!(img.source_tab_id, Some(TabId(7)));
                saw_image_attach = true;
            }
        }
        assert!(saw_image_attach);

        // Text drop -> WebChatDropData view request.
        core.invoke(Command::DndDrop {
            target: DropTarget::WebChat { site_id: None },
            payload: DragPayload::Text {
                text: "dropped note".into(),
            },
            in_background: false,
        })
        .unwrap();

        let mut saw_text_drop = false;
        while let Ok(ev) = sub.try_recv() {
            if let Event::ViewRequested {
                request: ViewRequest::WebChatDropData { text, urls, .. },
                ..
            } = ev
            {
                assert_eq!(text.as_deref(), Some("dropped note"));
                assert!(urls.is_empty());
                saw_text_drop = true;
            }
        }
        assert!(saw_text_drop);

        // Unknown site rejected.
        let err = core.invoke(Command::WebChatAttach {
            site_id: Some(ChatSiteId::new("nonexistent")),
            paths: vec![PathBuf::from("/tmp/a.txt")],
            image: None,
        });
        assert!(err.is_err());
    }

    #[test]
    fn tab_drop_on_tab_groups_into_folder_instead_of_splitting() {
        let core = StubBackend::new();
        let active_space = core.model().active_space.unwrap();
        let normals: Vec<TabId> = core
            .model()
            .normal_tabs_in_space(active_space)
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert!(normals.len() >= 2);
        let target = normals[0];
        let dragged = normals[1];
        let folders_before = core.model().folders.len();
        let splits_before = core.model().split_groups.len();

        core.invoke(Command::DndDrop {
            target: DropTarget::Tab { tab_id: target },
            payload: DragPayload::Tabs { tab_ids: vec![dragged] },
            in_background: false,
        })
        .unwrap();

        let model = core.model();
        assert_eq!(model.split_groups.len(), splits_before);
        assert_eq!(model.folders.len(), folders_before + 1);
        let folder = model.folders.last().unwrap();
        assert_eq!(folder.tab_ids, vec![target, dragged]);
        assert_eq!(model.tab(target).unwrap().folder_id, Some(folder.id));
        assert_eq!(model.tab(dragged).unwrap().folder_id, Some(folder.id));
    }

    #[test]
    fn tab_drop_on_split_edge_still_splits_and_space_icon_does_not_switch_space() {
        let core = StubBackend::new();
        let active_space = core.model().active_space.unwrap();
        let other_space = SpaceId(2);
        let normals: Vec<TabId> = core
            .model()
            .normal_tabs_in_space(active_space)
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert!(normals.len() >= 2);

        // Dropping a tab on the view area split edge creates a split group.
        core.invoke(Command::DndDrop {
            target: DropTarget::SplitEdge {
                target_tab_id: normals[0],
                zone: DropZone::Right,
            },
            payload: DragPayload::Tabs {
                tab_ids: vec![normals[1]],
            },
            in_background: false,
        })
        .unwrap();
        let group = core.model().split_group_for_tab(normals[0]).cloned();
        assert!(group.is_some());

        // Dropping a tab on another space icon does not switch active_space.
        let tab_to_move = normals[0];
        core.invoke(Command::DndDrop {
            target: DropTarget::SpaceIcon { space_id: other_space },
            payload: DragPayload::Tabs {
                tab_ids: vec![tab_to_move],
            },
            in_background: false,
        })
        .unwrap();
        assert_eq!(core.model().active_space, Some(active_space));
        assert_eq!(core.model().tab(tab_to_move).unwrap().space_id, Some(other_space));
    }

    #[test]
    fn unloaded_tabs_can_be_grouped_into_a_folder() {
        let core = StubBackend::new();
        let active_space = core.model().active_space.unwrap();
        let normals: Vec<TabId> = core
            .model()
            .normal_tabs_in_space(active_space)
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert!(normals.len() >= 2);
        let unloaded_target = normals[0];
        let dragged_tab = normals[1];
        core.invoke(Command::TabUnload {
            tab_id: Some(unloaded_target),
        })
        .unwrap();
        assert!(core.model().is_tab_unloaded(unloaded_target));

        core.invoke(Command::FolderGroupTabs {
            name: None,
            tab_ids: vec![unloaded_target, dragged_tab],
            force_new: false,
            parent_folder_id: None,
        })
        .unwrap();

        let model = core.model();
        let folder = model.folders.last().unwrap();
        assert_eq!(folder.tab_ids, vec![unloaded_target, dragged_tab]);
        assert_eq!(model.tab(unloaded_target).unwrap().folder_id, Some(folder.id));
        assert_eq!(model.tab(dragged_tab).unwrap().folder_id, Some(folder.id));
    }

    #[test]
    fn multi_selected_tab_menu_groups_into_new_or_nested_folder_and_moves_to_existing() {
        use crate::menus::build_tab_context_menu_for_tabs;

        let core = StubBackend::new();
        let active_space = core.model().active_space.unwrap();
        let normals: Vec<TabId> = core
            .model()
            .normal_tabs_in_space(active_space)
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert!(normals.len() >= 2);
        let selected = [normals[0], normals[1]];

        // 1. Right-click multi-selected ungrouped tabs -> "Move 2 Tabs to Folder" -> "New Folder…"
        let menu = build_tab_context_menu_for_tabs(&core.model(), &selected, None);
        let move_menu = menu
            .iter()
            .find(|i| i.id.as_str() == "zendia.tab.move_to_folder")
            .unwrap();
        assert_eq!(move_menu.label, "Move 2 Tabs to Folder");
        let new_item = move_menu
            .children
            .iter()
            .find(|i| i.id.as_str() == "zendia.tab.move_to_folder.new")
            .unwrap();
        assert_eq!(new_item.label, "New Folder…");
        assert_eq!(new_item.command, "folder.group_tabs");

        let cmd = Command::from_name_and_args(&new_item.command, &new_item.command_args).unwrap();
        core.invoke(cmd).unwrap();
        let outer_folder = core.model().folders.last().unwrap().id;
        assert_eq!(core.model().folder(outer_folder).unwrap().tab_ids, selected);

        // 2. Right-click those same selected tabs now inside `outer_folder` -> "New Subfolder…" creates a nested folder!
        let nested_menu = build_tab_context_menu_for_tabs(&core.model(), &selected, None);
        let nested_move = nested_menu
            .iter()
            .find(|i| i.id.as_str() == "zendia.tab.move_to_folder")
            .unwrap();
        let new_sub = nested_move
            .children
            .iter()
            .find(|i| i.id.as_str() == "zendia.tab.move_to_folder.new")
            .unwrap();
        assert_eq!(new_sub.label, "New Subfolder…");
        assert!(new_sub.enabled);

        let nested_cmd = Command::from_name_and_args(&new_sub.command, &new_sub.command_args).unwrap();
        core.invoke(nested_cmd).unwrap();
        let model = core.model();
        let inner_folder = model.folders.last().unwrap().id;
        assert_ne!(inner_folder, outer_folder);
        assert_eq!(model.folder_parent(inner_folder), Some(outer_folder));
        assert_eq!(model.folder(inner_folder).unwrap().tab_ids, selected);
        assert_eq!(model.tab(selected[0]).unwrap().folder_id, Some(inner_folder));
        assert_eq!(model.tab(selected[1]).unwrap().folder_id, Some(inner_folder));

        // 3. Move both selected tabs back to `outer_folder` via existing folder menu item.
        let move_back_menu = build_tab_context_menu_for_tabs(&model, &selected, None);
        let move_back = move_back_menu
            .iter()
            .find(|i| i.id.as_str() == "zendia.tab.move_to_folder")
            .unwrap();
        let outer_item = move_back
            .children
            .iter()
            .find(|i| i.id.as_str() == format!("zendia.tab.move_to_folder.{}", outer_folder.0))
            .unwrap();
        assert!(outer_item.enabled);
        let back_cmd = Command::from_name_and_args(&outer_item.command, &outer_item.command_args).unwrap();
        core.invoke(back_cmd).unwrap();
        assert_eq!(core.model().tab(selected[0]).unwrap().folder_id, Some(outer_folder));
        assert_eq!(core.model().tab(selected[1]).unwrap().folder_id, Some(outer_folder));
    }

    #[test]
    fn dnd_drop_multiple_files_on_background_tab_stays_in_background_tabs() {
        let core = StubBackend::new();
        let initial_main_count = core.model().tabs_in_active_space_order().len();

        core.invoke(Command::BackgroundTabNew {
            url: Some("https://example.com".to_string()),
            open_ui: false,
        })
        .unwrap();
        let bg_tab = core
            .model()
            .tabs
            .iter()
            .find(|t| t.kind == crate::model::TabKind::Background)
            .unwrap()
            .id;

        // Put the background tab to sleep first to verify drop wakes it cleanly too.
        core.invoke(Command::BackgroundTabSleep { tab_id: bg_tab }).unwrap();
        assert!(core.model().is_tab_unloaded(bg_tab));

        core.invoke(Command::DndDrop {
            target: DropTarget::Tab { tab_id: bg_tab },
            payload: DragPayload::Files {
                paths: vec![
                    std::path::PathBuf::from("/tmp/first.pdf"),
                    std::path::PathBuf::from("/tmp/second.png"),
                ],
            },
            in_background: false,
        })
        .unwrap();

        let model = core.model();
        // Main sidebar tab count must remain completely unchanged.
        assert_eq!(model.tabs_in_active_space_order().len(), initial_main_count);
        // Sleeping background tab woke and navigated to the first file.
        assert!(!model.is_tab_unloaded(bg_tab));
        assert_eq!(model.tab(bg_tab).unwrap().url, "file:///tmp/first.pdf");
        // Second dropped file opened as a new background tab, never a main tab.
        let bg_tabs: Vec<_> = model
            .tabs
            .iter()
            .filter(|t| t.kind == crate::model::TabKind::Background)
            .collect();
        assert_eq!(bg_tabs.len(), 2);
        assert!(bg_tabs.iter().any(|t| t.url == "file:///tmp/second.png"));
    }
}
