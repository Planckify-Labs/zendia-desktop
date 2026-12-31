/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Keeps the highlight of a result list on the result the user chose while the list changes under it, as when search
//! suggestions arrive late. The UI holds the highlight as a row number, which alone would come to mean another result.

use crate::address_bar::{AddressBarResult, AddressBarResultKind, ResolvedPaletteItem};

/// What tells one result from another, wherever it is in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultKey {
    id: String,
    /// The page the result opens. The same page can change its id, as when a history entry becomes an open tab.
    url: Option<String>,
}

impl From<&AddressBarResult> for ResultKey {
    fn from(result: &AddressBarResult) -> Self {
        let url = match &result.kind {
            AddressBarResultKind::NavigateUrl { url, .. }
            | AddressBarResultKind::SwitchToTab { url, .. }
            | AddressBarResultKind::SyncedTab { url, .. }
            | AddressBarResultKind::History { url, .. }
            | AddressBarResultKind::Bookmark { url, .. } => Some(url.clone()),
            AddressBarResultKind::Search { .. }
            | AddressBarResultKind::Folder { .. }
            | AddressBarResultKind::Action { .. } => None,
        };
        Self {
            id: result.id.clone(),
            url,
        }
    }
}

impl From<&ResolvedPaletteItem> for ResultKey {
    fn from(item: &ResolvedPaletteItem) -> Self {
        Self {
            id: item.id.clone(),
            url: None,
        }
    }
}

/// Remembers the result the user highlighted. `S` is what the list is for (the typed text, the filter and so on): when
/// it changes, the list is a new one and the choice is forgotten.
///
/// Until the user highlights a result, the highlight is only the default and stays on its row, whatever comes there.
#[derive(Clone, Debug)]
pub struct HighlightFollower<S> {
    scope: Option<S>,
    rows: Vec<ResultKey>,
    highlighted: Option<usize>,
    chosen: Option<ResultKey>,
}

impl<S> Default for HighlightFollower<S> {
    fn default() -> Self {
        Self {
            scope: None,
            rows: Vec::new(),
            highlighted: None,
            chosen: None,
        }
    }
}

impl<S: PartialEq> HighlightFollower<S> {
    /// Takes the list about to be shown and returns the row to highlight in it. `current` is the row the view holds: one
    /// that did not come from here, as when it opens with another row than the default, counts as a choice. `None` when
    /// the chosen result is no longer in the list, so that no other one runs in its place.
    pub fn show(
        &mut self,
        scope: S,
        rows: Vec<ResultKey>,
        default: Option<usize>,
        current: Option<usize>,
    ) -> Option<usize> {
        let first = self.scope.is_none();
        if !first && self.scope.as_ref() != Some(&scope) {
            self.chosen = None;
        } else if !first && current.is_some() && current != self.highlighted {
            self.choose(current);
        }
        self.scope = Some(scope);
        self.rows = rows;
        if first && current.is_some() && current != default {
            self.choose(current);
        }
        self.highlighted = match &self.chosen {
            Some(chosen) => self.find(chosen),
            None => default.filter(|&index| index < self.rows.len()),
        };
        self.highlighted
    }

    /// The user highlighted this row of the list on screen, even if it was highlighted already.
    pub fn choose(&mut self, row: Option<usize>) {
        self.chosen = row.and_then(|index| self.rows.get(index).cloned());
        self.highlighted = row;
    }

    fn find(&self, chosen: &ResultKey) -> Option<usize> {
        let has_id = |row: &ResultKey| row.id == chosen.id;
        self.highlighted
            .filter(|&index| self.rows.get(index).is_some_and(has_id))
            .or_else(|| self.rows.iter().position(has_id))
            .or_else(|| {
                let page = chosen.url.as_deref()?;
                self.rows
                    .iter()
                    .position(|row| row.url.as_deref().is_some_and(|url| is_same_page(url, page)))
            })
    }
}

/// Stricter than the comparison that removes duplicates from the list: the user chose one of two pages that look alike.
fn is_same_page(a: &str, b: &str) -> bool {
    a == b || matches!((url::Url::parse(a), url::Url::parse(b)), (Ok(a), Ok(b)) if a == b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address_bar::{AddressBarFilter, query_address_bar_with_autofill, query_palette};
    use crate::stub::sample_model;

    const TOP: Option<usize> = Some(0);

    fn rows(ids: &[&str]) -> Vec<ResultKey> {
        ids.iter()
            .map(|id| ResultKey {
                id: id.to_string(),
                url: None,
            })
            .collect()
    }

    fn page(id: &str, url: &str) -> ResultKey {
        ResultKey {
            id: id.to_string(),
            url: Some(url.to_string()),
        }
    }

    /// Shows `ids` for the text "zebra" with the top row as the default.
    fn show(follower: &mut HighlightFollower<&str>, ids: &[&str]) -> Option<usize> {
        let current = follower.highlighted;
        follower.show("zebra", rows(ids), TOP, current)
    }

    #[test]
    fn the_highlight_moves_with_the_chosen_result() {
        let mut follower = HighlightFollower::default();
        assert_eq!(show(&mut follower, &["search", "a", "b"]), Some(0));
        follower.choose(Some(1));
        assert_eq!(show(&mut follower, &["search", "a", "b"]), Some(1));
        assert_eq!(show(&mut follower, &["search", "new", "a", "b"]), Some(2));
        assert_eq!(show(&mut follower, &["a", "search"]), Some(0));
        // On the top row by being followed there, it is still the user's choice.
        assert_eq!(show(&mut follower, &["search", "a"]), Some(1));
    }

    #[test]
    fn the_default_highlight_stays_on_the_top_row() {
        let mut follower = HighlightFollower::default();
        assert_eq!(show(&mut follower, &[]), None);
        assert_eq!(
            show(&mut follower, &["search", "a"]),
            Some(0),
            "results that come later"
        );
        assert_eq!(show(&mut follower, &["autofill", "a", "search"]), Some(0));
        // Choosing the row that is highlighted already counts.
        follower.choose(Some(0));
        assert_eq!(show(&mut follower, &["search", "autofill"]), Some(1));
    }

    #[test]
    fn nothing_takes_the_place_of_a_chosen_result_that_left() {
        let mut follower = HighlightFollower::default();
        show(&mut follower, &["search", "a", "b"]);
        follower.choose(Some(1));
        assert_eq!(show(&mut follower, &["search", "b"]), None);
        assert_eq!(show(&mut follower, &["search", "b", "a"]), Some(2), "it came back");

        assert_eq!(show(&mut follower, &["search", "b"]), None);
        follower.choose(Some(1));
        assert_eq!(show(&mut follower, &["a", "search", "b"]), Some(2), "the user moved on");
    }

    #[test]
    fn a_list_for_other_text_starts_over() {
        let mut follower = HighlightFollower::default();
        show(&mut follower, &["search", "a", "b"]);
        follower.choose(Some(2));
        assert_eq!(
            follower.show("zebras", rows(&["search", "b", "c"]), TOP, Some(2)),
            Some(0)
        );
        assert_eq!(follower.show("", rows(&["a", "b"]), None, Some(0)), None);
    }

    #[test]
    fn a_view_can_open_on_another_row() {
        let mut follower = HighlightFollower::default();
        assert_eq!(follower.show("", rows(&["a", "b"]), None, Some(1)), Some(1));
    }

    #[test]
    fn only_the_very_same_page_stands_in_for_a_chosen_one() {
        let chosen = "https://zebra.example/Docs#stripes";
        let after = |url: &str| {
            let mut follower = HighlightFollower::default();
            follower.show("docs", vec![page("tab:1", chosen), page("tab:2", "x:")], TOP, TOP);
            follower.choose(Some(0));
            follower.show("docs", vec![page("tab:2", "x:"), page("history:7", url)], TOP, TOP)
        };
        assert_eq!(after("https://ZEBRA.example:443/Docs#stripes"), Some(1));
        for other in [
            "https://zebra.example/docs#stripes",
            "https://zebra.example/Docs#tail",
            "http://zebra.example/Docs#stripes",
        ] {
            assert_eq!(after(other), None, "{other}");
        }
    }

    #[test]
    fn real_results_can_be_told_apart() {
        let model = sample_model(true);
        let results = query_address_bar_with_autofill(&model, "", AddressBarFilter::Tabs, None, 10, false).results;
        assert!(!results.is_empty());
        for result in &results {
            let AddressBarResultKind::SwitchToTab { url, .. } = &result.kind else {
                panic!("{result:?}");
            };
            assert_eq!(ResultKey::from(result), page(&result.id, url));
        }
        let commands = crate::commands::builtin_command_descriptors();
        let palette: Vec<_> = query_palette(&model, &commands, "", None)
            .iter()
            .map(ResultKey::from)
            .collect();
        let ids: std::collections::HashSet<_> = palette.iter().map(|key| &key.id).collect();
        assert!(!palette.is_empty());
        assert_eq!(ids.len(), palette.len());
    }
}
