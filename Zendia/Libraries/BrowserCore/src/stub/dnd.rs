/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Stub backend handlers for the unified drag-and-drop commands (`tab.new_at`, `space.open_url`, `dnd.drop`).

use super::StubBackend;
use crate::BrowserCore;
use crate::commands::{Command, CommandError, CommandResult};
use crate::dnd::{self, DragPayload, DropTarget};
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

    fn handle_dnd_drop(&self, target: DropTarget, payload: DragPayload, in_background: bool) -> CommandResult {
        if !dnd::accepts_drop(&target, &payload) {
            return Err(CommandError::InvalidArgument {
                command: "dnd.drop".to_string(),
                message: "drop target does not accept this payload".to_string(),
            });
        }
        let search_engine = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.search_engine.clone()
        };
        let commands = dnd::commands_for_drop(&target, &payload, &search_engine, in_background);
        for cmd in commands {
            self.invoke(cmd)?;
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
}
