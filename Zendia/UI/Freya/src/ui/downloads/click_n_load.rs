// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The panel that asks before links a page sent with Click'n'Load go into the grabber.

use crate::ui::core_view::use_core;
use crate::ui::downloads::sheet::{
    AddressList, Sheet, SheetHead, counted, gap, sheet_foot, sheet_inside, use_openings,
};
use crate::ui::kit::{CapsuleButton, ControlTile, Tile, use_last_some};
use crate::ui::theme::use_theme;
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::display_host;
use zendia_browser_core::downloads::grabber::ClickNLoadOffer;

const WIDTH: f32 = 484.0;

#[derive(Clone, PartialEq)]
pub struct ClickNLoadLayer;

impl Component for ClickNLoadLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let offer = core
            .read_slices(crate::ui::core_view::SliceMask::DOWNLOADS)
            .grabber
            .offers
            .first()
            .cloned();
        let is_open = offer.is_some();
        let opening = use_openings(is_open);
        let shown = use_last_some(&offer);
        let Some(offer) = shown else {
            return rect().into_element();
        };
        let id = offer.id;
        let answer = EventHandler::new(move |accept: bool| {
            core.invoke_or_log(Command::DownloadClickNLoadAnswer { id, accept });
        });
        let refuse = answer.clone();
        Sheet {
            open: is_open,
            opening,
            name: "Click'n'Load",
            width: WIDTH,
            closes_beside: false,
            on_close: EventHandler::new(move |()| refuse.call(false)),
        }
        .show(OfferTiles {
            offer,
            room: Sheet::room(),
            on_answer: answer,
        })
    }
}

#[derive(Clone, PartialEq)]
struct OfferTiles {
    offer: ClickNLoadOffer,
    room: f32,
    /// Whether the links are taken.
    on_answer: EventHandler<bool>,
}

impl Component for OfferTiles {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let package = &self.offer.package;
        let site = if package.source.contains("://") {
            display_host(&package.source)
        } else {
            package.source.clone()
        };
        let head = SheetHead::new(
            "link-list",
            format!("{} from {site}", counted(package.links.len(), "link", "links")),
            if package.name.is_empty() {
                "Sent with Click'n'Load".to_string()
            } else {
                format!("“{}”, sent with Click'n'Load", package.name)
            },
            {
                let answer = self.on_answer.clone();
                move |()| answer.call(false)
            },
        );
        let passwords = (!package.passwords.is_empty()).then(|| {
            rect().width(Size::fill()).child(gap()).child(
                ControlTile::new(
                    "key",
                    counted(package.passwords.len(), "archive password", "archive passwords"),
                    "Remembered for opening these archives",
                )
                .width(Size::fill()),
            )
        });
        let (refuse, take) = (self.on_answer.clone(), self.on_answer.clone());
        let foot = sheet_foot(
            &theme,
            "Nothing is added unless you say so.",
            vec![
                CapsuleButton::new("Refuse", move |()| refuse.call(false)).into_element(),
                CapsuleButton::new("Add to grabber", move |()| take.call(true))
                    .icon("add")
                    .primary(true)
                    .into_element(),
            ],
        );
        sheet_inside(
            self.room,
            rect()
                .child(head)
                .child(gap())
                .child(Tile::new().padding(Gaps::new_all(8.0)).child(AddressList {
                    addresses: package.links.clone(),
                    rows: 7.5,
                }))
                .maybe_child(passwords),
            foot,
        )
    }
}
