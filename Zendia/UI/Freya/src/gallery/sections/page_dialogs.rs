/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Page dialogs gallery section: what pages ask of the user (`alert`, `confirm`, `prompt`, "Leave page?", other
//! applications for links, the colour and date pickers), a `title` tooltip and a form validation bubble, each over
//! a mock page.

use crate::gallery::registry::GalleryCore;
use crate::ui::page::page_dialog::PageDialogLayer;
use crate::ui::page::page_tips::{PageTips, PointerTrack};
use crate::ui::page::surface_store::{PageSurfaceData, ValidationBubble, use_provide_page_surfaces};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::sync::Arc;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::model::TabId;
use zendia_browser_core::page_dialog::{DateInputKind, PageDialogAnswer, PageDialogKind};

/// The tab every state's dialog belongs to (the first tab of the sample model).
const TAB: TabId = TabId(1);
/// The mock page's field the pickers belong to, in the page's pixels.
const FIELD: (i32, i32, i32, i32) = (48, 170, 240, 32);
/// The fake view the tooltip and validation states draw for.
const VIEW: u64 = 9_001;

#[derive(Clone)]
pub struct PageDialogsSection {
    pub state_id: String,
    pub gallery_core: Arc<GalleryCore>,
    key: DiffKey,
}

impl PartialEq for PageDialogsSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

impl KeyExt for PageDialogsSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl PageDialogsSection {
    pub fn new(state_id: impl Into<String>, gallery_core: Arc<GalleryCore>) -> Self {
        Self {
            state_id: state_id.into(),
            gallery_core,
            key: DiffKey::None,
        }
    }
}

fn date(input: DateInputKind, value: &str, min: &str, max: &str) -> PageDialogKind {
    PageDialogKind::Date {
        input,
        value: value.to_string(),
        min: min.to_string(),
        max: max.to_string(),
    }
}

/// Opens the state's dialog on the gallery's stub.
fn apply_state(gallery_core: &GalleryCore, state: &str) {
    let stub = gallery_core.stub();
    let mut model = super::gallery_sample_model();
    model.theme = stub.model().theme.clone();
    if let Some(tab) = model.tabs.iter_mut().find(|tab| tab.id == TAB) {
        tab.url = "https://news.example.org/article".to_string();
        tab.title = "Example News".to_string();
    }
    let focus_offer = state == "focus-offer";
    model.active_tab = if focus_offer {
        model.tabs.iter().map(|tab| tab.id).find(|id| *id != TAB)
    } else {
        Some(TAB)
    };
    stub.replace_model(model);
    let alert = || PageDialogKind::Alert {
        message: "Your session expires in 5 minutes. Save your work to keep it.".to_string(),
    };
    let kind = match state {
        "alert" | "focus-offer" => Some(alert()),
        "block-offer" => {
            let _ = stub.feed_page_dialog(TAB, alert(), None, None, None);
            let _ = zendia_browser_core::BrowserCore::invoke(
                stub.as_ref(),
                zendia_browser_core::commands::Command::PageDialogAnswer {
                    tab_id: Some(TAB),
                    accepted: true,
                    text: None,
                    color: None,
                    checked: false,
                },
            );
            Some(alert())
        }
        "confirm" => Some(PageDialogKind::Confirm {
            message: "Delete this comment? This can't be undone.".to_string(),
        }),
        "prompt" => Some(PageDialogKind::Prompt {
            message: "Name the new folder:".to_string(),
            text: "Untitled folder".to_string(),
        }),
        "leave" => Some(PageDialogKind::BeforeUnload),
        "external" => Some(PageDialogKind::ExternalUrl {
            url: "mailto:editor@example.org?subject=Hello".to_string(),
            scheme: "mailto".to_string(),
            application: "Thunderbird".to_string(),
            web_handlers: Vec::new(),
        }),
        "color" => Some(PageDialogKind::Color {
            rgba: [0x3d, 0x7a, 0x1f, 255],
            initial: [0x3d, 0x7a, 0x1f, 255],
        }),
        "date" => Some(date(DateInputKind::Date, "2026-12-07", "2026-12-02", "2027-01-20")),
        "month" => Some(date(DateInputKind::Month, "2026-12", "", "")),
        "week" => Some(date(DateInputKind::Week, "2026-W50", "", "")),
        "time" => Some(date(DateInputKind::Time, "13:05:09", "", "")),
        "datetime" => Some(date(DateInputKind::DateTimeLocal, "2026-12-24T18:30", "", "")),
        _ => None,
    };
    if state == "print" || state == "print-printer" {
        let mut model = stub.model().clone();
        crate::print::insert_job(900, crate::print::sample_job(3));
        let mut settings = zendia_browser_core::print::PrintSettings::default();
        if state == "print-printer" {
            settings.destination = zendia_browser_core::print::Destination::Printer("Office_Laser".to_string());
            settings.copies = 2;
            settings.orientation = zendia_browser_core::print::Orientation::Landscape;
        }
        model.print_dialog = Some(zendia_browser_core::print::PrintDialog {
            tab_id: TAB,
            job: 900,
            settings,
            status: zendia_browser_core::print::PrintStatus::Ready { sheets: 3 },
            title: "Example News".to_string(),
            url: "https://news.example.org/article".to_string(),
            printers: vec!["Office_Laser".to_string()],
            pages_error: None,
            page_count: 3,
            current_page: 0,
            has_selection: true,
        });
        stub.replace_model(model);
    }
    if let Some(retry) = match state {
        "http-auth" => Some(false),
        "http-auth-retry" => Some(true),
        _ => None,
    } {
        let mut model = stub.model().clone();
        model.http_auth_prompts.insert(
            TAB,
            zendia_browser_core::http_auth::HttpAuthPrompt {
                tab_id: TAB,
                seq: 1,
                origin: "http://intranet.example.org".to_string(),
                realm: "Staff directory".to_string(),
                scheme: zendia_browser_core::http_auth::AuthScheme::Basic,
                retry,
                username: if retry { "ana.lima".to_string() } else { String::new() },
                password: String::new(),
                insecure: true,
                offer_save: true,
                proxy: false,
            },
        );
        stub.replace_model(model);
    }
    if state.starts_with("web-share") {
        use zendia_browser_core::web_share::{SharedFile, WebSharePrompt, WebShareRequest, targets_for};
        let mut model = stub.model().clone();
        let files = if state == "web-share-files" {
            vec![
                SharedFile {
                    name: "harbour.jpg".to_string(),
                    mime: "image/jpeg".to_string(),
                    size: 1_840_000,
                    path: std::path::PathBuf::from("/tmp/harbour.jpg"),
                },
                SharedFile {
                    name: "timetable.pdf".to_string(),
                    mime: "application/pdf".to_string(),
                    size: 92_000,
                    path: std::path::PathBuf::from("/tmp/timetable.pdf"),
                },
            ]
        } else {
            Vec::new()
        };
        let request = WebShareRequest {
            view_id: 1,
            answer_id: 1,
            origin: "https://news.example.org".to_string(),
            title: Some("The boats are in".to_string()),
            text: Some("Forty fishing boats came home this morning after the storm.".to_string()),
            url: (state != "web-share-files").then(|| "https://news.example.org/harbour/boats-are-in".to_string()),
            files,
        };
        let targets = targets_for(&request, &model.chat_sites, true);
        model.web_share_prompts.insert(
            TAB,
            WebSharePrompt {
                tab_id: TAB,
                seq: 1,
                origin: request.origin.clone(),
                title: request.title.clone(),
                text: request.text.clone(),
                url: request.url.clone(),
                files: request.files.clone(),
                targets,
                showing_qr: state == "web-share-qr",
            },
        );
        stub.replace_model(model);
    }
    if let Some(kind) = kind {
        let answer_id = matches!(kind, PageDialogKind::BeforeUnload | PageDialogKind::ExternalUrl { .. }).then_some(1);
        let anchor = (!kind.is_modal()).then_some(FIELD);
        let answered: Option<PageDialogAnswer> = stub.feed_page_dialog(TAB, kind, answer_id, anchor, None);
        debug_assert!(answered.is_none(), "the gallery's dialogs are shown");
    }
}

impl Component for PageDialogsSection {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let page_ctx = use_provide_page_surfaces();
        let pointer = use_hook(PointerTrack::default);
        let mut applied = use_state(String::new);
        if *applied.peek() != self.state_id {
            apply_state(&self.gallery_core, &self.state_id);
            let mut surfaces = page_ctx.surfaces();
            let mut data = PageSurfaceData::default();
            if self.state_id == "tips" {
                data.tooltip = Some("Opens the full article in a new tab".to_string());
                data.validation = Some(ValidationBubble {
                    position: (FIELD.0, FIELD.1 + FIELD.3),
                    message: "Please fill out this field.".to_string(),
                    seq: 1,
                });
                // The pointer has rested over the headline's link long enough.
                pointer.moved(360.0, 96.0);
            }
            surfaces.write().insert(VIEW, data);
            applied.set(self.state_id.clone());
        }

        let viewport = (980.0, 640.0);
        let field_rect = rect()
            .position(Position::new_absolute().left(FIELD.0 as f32).top(FIELD.1 as f32))
            .width(Size::px(FIELD.2 as f32))
            .height(Size::px(FIELD.3 as f32))
            .corner_radius(CornerRadius::new_all(6.0))
            .background(Color::WHITE)
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(Color::from_rgb(160, 168, 180)),
            )
            .padding(Gaps::new(7.0, 10.0, 7.0, 10.0))
            .child(
                label()
                    .text("2026-12-07")
                    .font_size(13.0)
                    .color(Color::from_rgb(30, 36, 44)),
            );
        let mock_page = rect()
            .width(Size::px(viewport.0))
            .height(Size::px(viewport.1))
            .background(Color::from_rgb(246, 244, 239))
            .padding(Gaps::new(28.0, 48.0, 28.0, 48.0))
            .spacing(10.0)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(44.0))
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(Color::from_rgb(196, 64, 52)),
            )
            .child(
                label()
                    .text("Example News — City council approves the new riverside park")
                    .font_size(22.0)
                    .font_weight(FontWeight::BOLD)
                    .color(Color::from_rgb(28, 30, 36)),
            )
            .child(
                label()
                    .width(Size::fill())
                    .text(
                        "The council voted on Tuesday to turn the old freight yard into a park with playgrounds, a \
                         market hall and a path along the water. Work begins in spring.",
                    )
                    .font_size(14.0)
                    .color(Color::from_rgb(60, 64, 72)),
            );

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .padding(Gaps::new_all(16.0))
            .child(
                rect()
                    .width(Size::px(viewport.0))
                    .height(Size::px(viewport.1))
                    .corner_radius(CornerRadius::new_all(12.0))
                    .overflow(Overflow::Clip)
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(theme.color(ThemeRole::BorderSubtle)),
                    )
                    .child(mock_page)
                    .child(field_rect)
                    .child(PageTips::new(Some(VIEW), pointer.clone(), viewport, 1.0))
                    .child(PageDialogLayer::new(TAB, viewport).key(&self.state_id)),
            )
            .child(crate::ui::page::print_dialog::PrintDialogLayer)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
