/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The panel with the websites an extension may run on (`Documentation/ExtensionSites.md`): every website but the ones
//! listed, or only those. What is chosen holds at once; pages already open show it when they are loaded again, which the
//! foot offers.

use crate::ui::chrome::sidebar::favicon::TabFavicon;
use crate::ui::core_view::use_core;
use crate::ui::downloads::fields::WellField;
use crate::ui::downloads::sheet::{
    Notice, SHEET_PADDING, Sheet, SheetHead, gap, sheet_foot, sheet_inside, use_openings,
};
use crate::ui::extensions::ExtensionIconView;
use crate::ui::kit::tile::{Plate, plate_color, plate_edge};
use crate::ui::kit::{
    CapsuleButton, DiscTone, IconButton, IconSize, PickTiles, Pickable, Pressable, Segment, Segmented, Tile,
    focus_ring_border, use_last_some,
};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::{BrowserModel, FaviconImage, TabId};
use zendia_browser_core::modules::{ExtensionId, ExtensionInfo};
use zendia_browser_core::site_rules::{
    FILES, SiteChoice, SiteRow, SiteRules, display_site, parse_sites, site_of, sites_named_by,
};

const WIDTH: f32 = 480.0;
const ROW_HEIGHT: f32 = 44.0;
/// How far an exception stands in from the site it is one to.
const EXCEPTION_INDENT: f32 = 26.0;
/// The most sites offered to add.
const OFFERS: usize = 5;

/// Which extension's websites are being chosen; window view state.
#[derive(Clone, Copy, PartialEq)]
pub struct ExtensionSitesState(pub State<Option<ExtensionId>>);

pub fn use_provide_extension_sites_state() -> ExtensionSitesState {
    let open = use_state(|| None::<ExtensionId>);
    use_provide_context(|| ExtensionSitesState(open))
}

/// The site the page in front belongs to, when the user keeps `ext` off it.
pub fn off_here(model: &BrowserModel, ext: &ExtensionInfo) -> Option<String> {
    let url = &model.active_tab()?.url;
    (ext.choice_on(url)? == SiteChoice::Off).then(|| site_of(url).map(|site| display_site(&site)))?
}

/// A site to offer, with the icon of a tab that shows it.
#[derive(Clone, Debug, PartialEq)]
struct Offer {
    site: String,
    favicon: Option<FaviconImage>,
}

fn favicon_of(model: &BrowserModel, site: &str) -> Option<FaviconImage> {
    let on_site = |url: &str| site_of(url).is_some_and(|open| open == site || open.ends_with(&format!(".{site}")));
    model
        .tabs
        .iter()
        .find(|tab| tab.favicon_image.is_some() && on_site(&tab.url))?
        .favicon_image
        .clone()
}

/// What the user is likely to add: the page in front, the other open ones, and the sites the extension names itself. Only
/// those adding would change something for.
fn offers(model: &BrowserModel, ext: &ExtensionInfo) -> Vec<Offer> {
    let rules = &ext.site_rules;
    let open = model.active_tab().into_iter().chain(model.tabs.iter());
    let mut sites: Vec<String> = open
        .filter_map(|tab| site_of(&tab.url))
        .filter(|site| site != FILES)
        .collect();
    if rules.only_listed {
        // An extension made for one site is most often wanted there.
        sites.splice(0..0, sites_named_by(ext));
    }
    let mut offers: Vec<Offer> = Vec::new();
    for site in sites {
        if offers.len() < OFFERS
            && rules.choice_for(&site) != rules.listed_choice()
            && !rules
                .sites
                .get(&site)
                .is_some_and(|choice| *choice != rules.inherited(&site))
            && !offers.iter().any(|offer| offer.site == site)
        {
            let favicon = favicon_of(model, &site);
            offers.push(Offer { site, favicon });
        }
    }
    offers
}

/// The loaded tabs whose page was opened under other rules than hold now.
fn outdated_tabs(model: &BrowserModel, before: &SiteRules, now: &SiteRules) -> Vec<TabId> {
    model
        .tabs
        .iter()
        .filter(|tab| !model.unloaded_tabs.contains(&tab.id))
        .filter(|tab| site_of(&tab.url).is_some_and(|site| before.choice_for(&site) != now.choice_for(&site)))
        .map(|tab| tab.id)
        .collect()
}

/// What the line under the field says of what is typed, and whether it is a complaint.
fn field_hint(draft: &str, rules: &SiteRules, tried: bool) -> (String, bool) {
    match parse_sites(draft) {
        Err(piece) if tried => (format!("\u{201c}{piece}\u{201d} is not a website"), true),
        Ok(sites) if !sites.is_empty() => {
            let new: Vec<&String> = sites.iter().filter(|site| !lists(rules, site)).collect();
            let hint = match new.as_slice() {
                [] if sites.len() == 1 => format!("{} is in the list already", display_site(&sites[0])),
                [] => "They are in the list already".to_string(),
                [one] if one.as_str() == FILES => "Covers the files on this computer".to_string(),
                [one] => format!("Covers {} and everything under it", display_site(one)),
                more => format!("Adds {} websites", more.len()),
            };
            (hint, false)
        }
        _ => ("A website, a copied address, or several at once".to_string(), false),
    }
}

/// Whether the list says of `site` what adding it would.
fn lists(rules: &SiteRules, site: &str) -> bool {
    rules.sites.get(site) == Some(&rules.listed_choice()) && rules.inherited(site) != rules.listed_choice()
}

/// The two choices worth offering for a row: not the one that would hold without it.
fn row_choices(inherited: SiteChoice) -> [SiteChoice; 2] {
    match inherited {
        SiteChoice::On => [SiteChoice::Off, SiteChoice::Click],
        SiteChoice::Off => [SiteChoice::On, SiteChoice::Click],
        SiteChoice::Click => [SiteChoice::On, SiteChoice::Off],
    }
}

fn choice_width(choice: SiteChoice) -> f32 {
    match choice {
        SiteChoice::Click => 98.0,
        _ => 62.0,
    }
}

#[derive(Clone, PartialEq)]
pub struct ExtensionSitesLayer;

impl Component for ExtensionSitesLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let state = try_consume_context::<ExtensionSitesState>();
        let ext = {
            let open = state.and_then(|state| state.0.read().clone());
            open.and_then(|id| {
                core.read_slices(crate::ui::core_view::SliceMask::EXTENSIONS)
                    .extension(&id)
                    .cloned()
            })
        };
        let is_open = ext.is_some();
        let opening = use_openings(is_open);
        let shown = use_last_some(&ext);
        let mut draft = use_state(String::new);
        let mut tried = use_state(|| false);
        // The rules the open pages were loaded under.
        let mut loaded_under = use_state(SiteRules::default);
        let mut for_opening = use_state(|| 0u64);
        let close = move || {
            if let Some(state) = state {
                let mut open = state.0;
                open.set(None);
            }
        };

        let Some(ext) = shown else {
            return rect().into_element();
        };
        if *for_opening.peek() != opening {
            for_opening.set(opening);
            draft.set(String::new());
            tried.set(false);
            loaded_under.set(ext.site_rules.clone());
        }
        Sheet {
            open: is_open,
            opening,
            name: "Websites",
            width: WIDTH,
            closes_beside: true,
            on_close: EventHandler::new(move |()| close()),
        }
        .show(SitesTiles {
            ext,
            draft,
            tried,
            loaded_under,
            opening,
            room: Sheet::room(),
            on_close: EventHandler::new(move |()| close()),
        })
    }
}

#[derive(Clone, PartialEq)]
struct SitesTiles {
    ext: ExtensionInfo,
    draft: State<String>,
    /// Something that names no website was given: say so until it is changed.
    tried: State<bool>,
    loaded_under: State<SiteRules>,
    opening: u64,
    room: f32,
    on_close: EventHandler<()>,
}

impl Component for SitesTiles {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let muted = theme.color(ThemeRole::TextMuted);
        let ext = self.ext.clone();
        let rules = ext.site_rules.clone();
        let id = ext.id.clone();
        let mut draft = self.draft;
        let mut tried = self.tried;
        let mut to_field = use_state(|| 0u64);

        let icon = rect()
            .width(Size::px(46.0))
            .height(Size::px(46.0))
            .corner_radius(CornerRadius::new_all(23.0))
            .background(plate_color(&theme, Plate::Rest))
            .center()
            .child(ExtensionIconView::new(
                format!("sites-ext-{}", id.as_str()),
                ext.icon.clone(),
                ext.icon_data.clone(),
                24.0,
                ThemeRole::Text,
            ));
        let head = SheetHead::new("globe", ext.name.clone(), rules.sentence(), self.on_close.clone()).mark(icon);

        let mode = {
            let (core, id) = (core.clone(), id.clone());
            let now = rules.only_listed;
            PickTiles::new(
                vec![
                    Pickable {
                        icon: "globe".to_string(),
                        label: "Every website".to_string(),
                        detail: "Except the ones you list".to_string(),
                    },
                    Pickable {
                        icon: "filter".to_string(),
                        label: "Only some".to_string(),
                        detail: "Just the ones you list".to_string(),
                    },
                ],
                Some(usize::from(rules.only_listed)),
                WIDTH - 2.0 * SHEET_PADDING,
                move |index| {
                    if (index == 1) != now {
                        core.invoke_or_log(Command::ExtensionSetOnlyListed {
                            extension_id: id.clone(),
                            only_listed: index == 1,
                        });
                    }
                },
            )
        };

        let add = {
            let (core, id) = (core.clone(), id.clone());
            move |sites: Vec<String>| {
                core.invoke_or_log(Command::ExtensionSetSiteRule {
                    extension_id: id.clone(),
                    sites,
                    choice: None,
                });
            }
        };
        let submit = {
            let add = add.clone();
            move || {
                let typed = draft.peek().clone();
                match parse_sites(&typed) {
                    Ok(sites) if sites.is_empty() => {}
                    Ok(sites) => {
                        add(sites);
                        draft.set(String::new());
                        tried.set(false);
                    }
                    Err(_) => tried.set(true),
                }
                let next = *to_field.peek() + 1;
                to_field.set(next);
            }
        };
        let submit_enter = submit.clone();
        let typed = draft.read().clone();
        // A complaint is about what was given; it goes once that is changed.
        let mut complained_of = use_state(String::new);
        if *tried.read() {
            if complained_of.peek().is_empty() {
                complained_of.set(typed.clone());
            } else if *complained_of.peek() != typed {
                complained_of.set(String::new());
                tried.set(false);
            }
        } else if !complained_of.peek().is_empty() {
            complained_of.set(String::new());
        }
        let (hint, complaint) = field_hint(&typed, &rules, *tried.read());
        let chips = {
            let offers = offers(&core.model().read(), &ext);
            (!offers.is_empty()).then(|| {
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::wrap())
                    .spacing(6.0)
                    .children(offers.into_iter().map(|offer| {
                        let add = add.clone();
                        let site = offer.site.clone();
                        OfferChip {
                            offer,
                            on_press: EventHandler::new(move |()| add(vec![site.clone()])),
                        }
                        .into_element()
                    }))
            })
        };
        let adding = Tile::new()
            .spacing(9.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(6.0)
                    .key(self.opening)
                    .child(
                        WellField::new(
                            draft,
                            if rules.only_listed {
                                "Add a website to run it on"
                            } else {
                                "Add a website to keep it off"
                            },
                        )
                        .focused()
                        .focus_again(*to_field.read())
                        .on_submit(move |_: String| submit_enter.clone()()),
                    )
                    .child(
                        CapsuleButton::new("Add", move |()| submit.clone()())
                            .height(32.0)
                            .disabled(typed.trim().is_empty()),
                    ),
            )
            .child(
                label()
                    .width(Size::fill())
                    .margin(Gaps::new(0.0, 0.0, 0.0, 11.0))
                    .text(hint)
                    .font_size(12.0)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(if complaint {
                        theme.color(ThemeRole::Danger)
                    } else {
                        muted
                    }),
            )
            .maybe_child(chips);

        let rows = rules.rows();
        let list: Element = if !rows.is_empty() {
            Tile::new()
                .padding(Gaps::new(4.0, 6.0, 4.0, 12.0))
                .spacing(0.0)
                .children(rows.into_iter().map(|row| {
                    let favicon = favicon_of(&core.model().read(), &row.site);
                    SiteLine {
                        extension_id: id.clone(),
                        row,
                        favicon,
                    }
                    .into_element()
                }))
                .into_element()
        } else if rules.only_listed {
            Notice {
                icon: "warning",
                tone: DiscTone::Busy,
                title: "It runs nowhere yet".to_string(),
                words: "Add the websites it may run on.".to_string(),
            }
            .into_element()
        } else {
            rect()
                .width(Size::fill())
                .padding(Gaps::new(10.0, 12.0, 10.0, 12.0))
                .child(
                    label()
                        .width(Size::fill())
                        .text("No exceptions yet")
                        .text_align(TextAlign::Center)
                        .font_size(12.5)
                        .color(muted),
                )
                .into_element()
        };

        let outdated = if ext.runs_by_itself && ext.enabled {
            outdated_tabs(&core.model().read(), &self.loaded_under.read(), &rules)
        } else {
            Vec::new()
        };
        let note = match outdated.len() {
            0 => "Where it is off, it can\u{2019}t see the page, its requests or its cookies".to_string(),
            1 => "1 open page changes once reloaded".to_string(),
            many => format!("{many} open pages change once reloaded"),
        };
        let mut buttons = Vec::new();
        if !outdated.is_empty() {
            let core = core.clone();
            let mut loaded_under = self.loaded_under;
            buttons.push(
                CapsuleButton::new("Reload", move |()| {
                    for tab in &outdated {
                        core.invoke_or_log(Command::NavigationReload {
                            tab_id: Some(*tab),
                            bypass_cache: false,
                        });
                    }
                    loaded_under.set(rules.clone());
                })
                .icon("reload")
                .into_element(),
            );
        }
        let on_done = self.on_close.clone();
        buttons.push(
            CapsuleButton::new("Done", move |()| on_done.call(()))
                .primary(true)
                .into_element(),
        );
        sheet_inside(
            self.room,
            rect()
                .child(head)
                .child(gap())
                .child(mode)
                .child(gap())
                .child(adding)
                .child(gap())
                .child(list),
            sheet_foot(&theme, note, buttons),
        )
    }
}

/// A site one press adds.
#[derive(Clone, PartialEq)]
struct OfferChip {
    offer: Offer,
    on_press: EventHandler<()>,
}

impl Component for OfferChip {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let on_press = self.on_press.clone();
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let name = display_site(&self.offer.site);
        rect()
            // Between wrapped lines.
            .margin(Gaps::new(0.0, 0.0, 6.0, 0.0))
            .child(
                Pressable::new(14.0).child(
                    rect()
                        .a11y_id(a11y_id)
                        .a11y_focusable(true)
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt(format!("Add {name}"))
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            on_press.call(());
                        })
                        .height(Size::px(28.0))
                        .max_width(Size::px(200.0))
                        .padding(Gaps::new(0.0, 11.0, 0.0, 7.0))
                        .corner_radius(CornerRadius::new_all(14.0))
                        .background(plate_color(&theme, Plate::Rest))
                        .border(focus_ring_border(
                            focus() == Focus::Keyboard,
                            &theme,
                            plate_edge(&theme),
                        ))
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(6.0)
                        .child(
                            TabFavicon::new(self.offer.favicon.clone(), Some("globe".to_string()))
                                .tile(16.0, 14.0, 4.0),
                        )
                        .child(
                            label()
                                .max_width(Size::px(156.0))
                                .text(name)
                                .font_size(12.0)
                                .font_weight(FontWeight::MEDIUM)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(theme.color(ThemeRole::Text)),
                        ),
                ),
            )
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.offer.site)
    }
}

/// A site in the list: what holds there, and the way out of the list.
#[derive(Clone, PartialEq)]
struct SiteLine {
    extension_id: ExtensionId,
    row: SiteRow,
    favicon: Option<FaviconImage>,
}

impl Component for SiteLine {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let row = &self.row;
        let name = display_site(&row.site);
        let choices = row_choices(row.inherited);
        let segments = choices.map(|choice| Segment::new(choice.label(), choice_width(choice)));
        let selected = choices.iter().position(|choice| *choice == row.choice).unwrap_or(0);
        let choose = {
            let (core, id, site) = (core.clone(), self.extension_id.clone(), row.site.clone());
            move |index: usize| {
                if index != selected {
                    core.invoke_or_log(Command::ExtensionSetSiteRule {
                        extension_id: id.clone(),
                        sites: vec![site.clone()],
                        choice: Some(choices[index]),
                    });
                }
            }
        };
        let remove = {
            let (id, site) = (self.extension_id.clone(), row.site.clone());
            move |_| {
                core.invoke_or_log(Command::ExtensionRemoveSiteRule {
                    extension_id: id.clone(),
                    site: site.clone(),
                });
            }
        };
        let indent = if row.under.is_some() { EXCEPTION_INDENT } else { 0.0 };
        rect()
            .width(Size::fill())
            .height(Size::px(ROW_HEIGHT))
            .padding(Gaps::new(0.0, 0.0, 0.0, indent))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(9.0)
            .child(TabFavicon::new(self.favicon.clone(), Some("globe".to_string())).tile(20.0, 16.0, 5.0))
            .child(
                label()
                    .width(Size::flex(1.0))
                    .text(if row.site == FILES {
                        "Files on this computer".to_string()
                    } else {
                        name.clone()
                    })
                    .font_size(13.0)
                    .font_weight(FontWeight::MEDIUM)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(theme.color(ThemeRole::Text)),
            )
            .child(Segmented::new(segments.to_vec(), selected, choose).height(30.0))
            .child(
                IconButton::new("close", format!("Remove {name}"))
                    .size(28.0)
                    .icon_size(IconSize::Small)
                    .on_press(remove),
            )
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.row.site)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(only_listed: bool, sites: &[(&str, SiteChoice)]) -> SiteRules {
        let mut rules = SiteRules::default();
        rules.set_only_listed(only_listed);
        for (site, choice) in sites {
            rules.set(site, *choice);
        }
        rules
    }

    fn on(urls: &[&str]) -> BrowserModel {
        let mut model = crate::gallery::sections::gallery_sample_model();
        let sample = model.active_tab().unwrap().clone();
        model.tabs.clear();
        for (index, url) in urls.iter().enumerate() {
            let mut tab = sample.clone();
            if index > 0 {
                tab.id = TabId(900 + index as u64);
            }
            tab.url = url.to_string();
            model.tabs.push(tab);
        }
        model
    }

    fn offered(model: &BrowserModel, ext: &ExtensionInfo) -> Vec<String> {
        offers(model, ext).into_iter().map(|offer| offer.site).collect()
    }

    #[test]
    fn offers_what_is_open_and_not_listed() {
        let model = on(&[
            "https://www.a.com/x",
            "about:newtab",
            "https://b.com/",
            "https://a.com/y",
            "https://c.com/",
        ]);
        let mut ext = zendia_browser_core::modules::sample_extensions().remove(0);
        assert_eq!(offered(&model, &ext), ["a.com", "b.com", "c.com"]);
        ext.site_rules = rules(false, &[("a.com", SiteChoice::Off), ("b.com", SiteChoice::Click)]);
        assert_eq!(offered(&model, &ext), ["c.com"]);
        ext.site_rules = rules(true, &[("a.com", SiteChoice::On)]);
        ext.permissions = vec!["*://*.maker.com/*".to_string()];
        assert_eq!(offered(&model, &ext), ["maker.com", "b.com", "c.com"]);
    }

    #[test]
    fn counts_the_pages_a_change_is_for() {
        let mut model = on(&["https://a.com/", "https://b.com/", "https://x.a.com/"]);
        let (before, now) = (rules(false, &[]), rules(false, &[("a.com", SiteChoice::Off)]));
        assert_eq!(outdated_tabs(&model, &before, &now).len(), 2);
        assert_eq!(outdated_tabs(&model, &now, &now), []);
        let asleep = model.tabs[2].id;
        model.unloaded_tabs.insert(asleep);
        assert_eq!(outdated_tabs(&model, &before, &now).len(), 1);
    }

    #[test]
    fn the_field_says_what_adding_would_do() {
        let r = rules(false, &[("a.com", SiteChoice::Off)]);
        let hint = |draft: &str, tried| field_hint(draft, &r, tried);
        assert_eq!(hint("www.b.com/x", false).0, "Covers b.com and everything under it");
        assert_eq!(hint("a.com", false).0, "a.com is in the list already");
        assert_eq!(hint("b.com c.com a.com", false).0, "Adds 2 websites");
        assert!(!hint("yout", false).1, "no complaint while typing");
        assert_eq!(
            hint("yout", true),
            ("\u{201c}yout\u{201d} is not a website".to_string(), true)
        );
    }
}
