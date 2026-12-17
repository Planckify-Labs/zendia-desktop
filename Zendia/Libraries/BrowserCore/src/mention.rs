/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tab mentions in agent requests (`Documentation/TabMentions.md`): the `@name` tokens in the composer, the wire form
//! `@[name](zendia-tab:ID)` a prompt carries them in, and what the `@` picker offers.

use crate::model::{BrowserModel, SpaceId, Tab, TabId, TabKind};
use std::ops::Range;

/// What the wire form's link starts with, after the label.
const SCHEME_OPEN: &str = "](zendia-tab:";
/// The longest label made from a title.
const LABEL_MAX_CHARS: usize = 28;
/// The longest query the picker filters by.
const QUERY_MAX_CHARS: usize = 40;
/// The most tabs one group mentions.
pub const GROUP_MAX_TABS: usize = 20;

/// The tabs the composer's `@name` tokens stand for. Labels are unique, so one book serves every draft.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MentionBook {
    entries: Vec<(String, TabId)>,
}

/// One `@name` token found in a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionSpan {
    /// Byte range of the token, the `@` included.
    pub range: Range<usize>,
    pub label: String,
    pub tab_id: TabId,
}

/// A prompt split into its plain text and its mentions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Segment<'a> {
    Text(&'a str),
    Mention { label: &'a str, tab_id: TabId },
}

/// The label a tab is mentioned by: the first part of its title, or its host.
fn base_label(title: &str, url: &str) -> String {
    let title = title.trim();
    let source = if title.is_empty() || title == url {
        let host = host_of(url);
        if host.is_empty() { title } else { host }
    } else {
        title
    };
    // An unread count ("(3) Inbox") says nothing about which tab it is.
    let source = match source.strip_prefix('(').and_then(|rest| rest.split_once(')')) {
        Some((count, rest)) if !count.is_empty() && count.chars().all(|c| c.is_ascii_digit() || c == '+') => rest,
        _ => source,
    };
    let head = [" - ", " | ", " \u{2014} ", " \u{2013} ", " \u{00b7} ", ": "]
        .iter()
        .filter_map(|sep| source.find(sep))
        .min()
        .map(|at| &source[..at])
        .filter(|head| head.trim().chars().count() >= 3)
        .unwrap_or(source);
    let cleaned: String = head
        .chars()
        .map(|c| if "[]()@\n\r\t".contains(c) { ' ' } else { c })
        .collect();
    let mut label = String::new();
    for word in cleaned.split_whitespace() {
        let extra = word.chars().count() + usize::from(!label.is_empty());
        if !label.is_empty() && label.chars().count() + extra > LABEL_MAX_CHARS {
            break;
        }
        if !label.is_empty() {
            label.push(' ');
        }
        label.push_str(word);
    }
    let label: String = label.chars().take(LABEL_MAX_CHARS).collect();
    if label.is_empty() { "Tab".to_string() } else { label }
}

/// The host of `url` without `www.`, or empty.
pub fn host_of(url: &str) -> &str {
    let Some((_, rest)) = url.split_once("://") else {
        return "";
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    host.strip_prefix("www.").unwrap_or(host)
}

impl MentionBook {
    /// Binds a label to `tab_id` and returns it: the one it already has while its title still gives that name, else a
    /// new one no other tab holds.
    pub fn bind(&mut self, tab_id: TabId, title: &str, url: &str) -> String {
        let base = base_label(title, url);
        let numbered = format!("{base} (");
        if let Some((label, _)) = self
            .entries
            .iter()
            .rev()
            .find(|(label, id)| *id == tab_id && (*label == base || label.starts_with(&numbered)))
        {
            return label.clone();
        }
        let label = self.free_label(&base, tab_id);
        self.entries.push((label.clone(), tab_id));
        label
    }

    /// `base`, numbered until no other tab holds it.
    fn free_label(&self, base: &str, tab_id: TabId) -> String {
        let mut label = base.to_string();
        let mut n = 2;
        while self
            .entries
            .iter()
            .any(|(held, id)| held.eq_ignore_ascii_case(&label) && *id != tab_id)
        {
            label = format!("{base} ({n})");
            n += 1;
        }
        label
    }

    /// The `@name` tokens in `text`, in order.
    pub fn spans(&self, text: &str) -> Vec<MentionSpan> {
        let mut spans = Vec::new();
        let mut from = 0;
        while let Some(at) = text[from..].find('@').map(|i| from + i) {
            from = at + 1;
            if text[..at].chars().next_back().is_some_and(is_word_char) {
                continue;
            }
            let rest = &text[at + 1..];
            let found = self
                .entries
                .iter()
                .filter(|(label, _)| {
                    rest.starts_with(label.as_str()) && !rest[label.len()..].chars().next().is_some_and(is_word_char)
                })
                .max_by_key(|(label, _)| label.len());
            if let Some((label, tab_id)) = found {
                let end = at + 1 + label.len();
                spans.push(MentionSpan {
                    range: at..end,
                    label: label.clone(),
                    tab_id: *tab_id,
                });
                from = end;
            }
        }
        spans
    }

    /// The prompt to send for `text`: each token in its wire form, and anything typed that looks like one broken apart.
    pub fn encode(&self, text: &str) -> String {
        let text = neutralize(text);
        let mut out = String::with_capacity(text.len());
        let mut from = 0;
        for span in self.spans(&text) {
            out.push_str(&text[from..span.range.start]);
            out.push_str(&format!("@[{}{SCHEME_OPEN}{})", span.label, span.tab_id.0));
            from = span.range.end;
        }
        out.push_str(&text[from..]);
        out
    }

    /// The composer text for a sent prompt (a stopped run gives its queued messages back), its mentions bound again.
    pub fn adopt(&mut self, prompt: &str) -> String {
        let mut out = String::with_capacity(prompt.len());
        for segment in segments(prompt) {
            match segment {
                Segment::Text(text) => out.push_str(text),
                Segment::Mention { label, tab_id } => {
                    let label = self.free_label(label, tab_id);
                    if !self.entries.iter().any(|(held, id)| *held == label && *id == tab_id) {
                        self.entries.push((label.clone(), tab_id));
                    }
                    out.push('@');
                    out.push_str(&label);
                }
            }
        }
        out
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Breaks apart anything in `text` that reads as the wire form, so only the composer's own tokens mention tabs.
pub fn neutralize(text: &str) -> String {
    text.replace(SCHEME_OPEN, "]\u{200b}(zendia-tab:")
}

/// Splits a prompt into plain text and mentions.
pub fn segments(prompt: &str) -> Vec<Segment<'_>> {
    let mut out = Vec::new();
    let mut done = 0;
    let mut from = 0;
    while let Some(at) = prompt[from..].find("@[").map(|i| from + i) {
        from = at + 2;
        let rest = &prompt[at + 2..];
        let Some(label_len) = rest.find(SCHEME_OPEN) else {
            break;
        };
        let label = &rest[..label_len];
        if label.is_empty() || label.len() > 4 * LABEL_MAX_CHARS || label.contains(['[', ']', '\n']) {
            continue;
        }
        let digits = &rest[label_len + SCHEME_OPEN.len()..];
        let Some((id, _)) = digits.split_once(')') else {
            continue;
        };
        let Ok(tab_id) = id.parse::<u64>() else {
            continue;
        };
        if at > done {
            out.push(Segment::Text(&prompt[done..at]));
        }
        out.push(Segment::Mention {
            label,
            tab_id: TabId(tab_id),
        });
        done = at + 2 + label_len + SCHEME_OPEN.len() + id.len() + 1;
        from = done;
    }
    if done < prompt.len() {
        out.push(Segment::Text(&prompt[done..]));
    }
    out
}

/// A prompt as a person reads it: mentions as `@name`.
pub fn display_text(prompt: &str) -> String {
    segments(prompt)
        .into_iter()
        .map(|segment| match segment {
            Segment::Text(text) => text.to_string(),
            Segment::Mention { label, .. } => format!("@{label}"),
        })
        .collect()
}

/// The tabs a prompt mentions, each once, in the order first mentioned.
pub fn mentioned_tabs(prompt: &str) -> Vec<TabId> {
    let mut out = Vec::new();
    for segment in segments(prompt) {
        if let Segment::Mention { tab_id, .. } = segment
            && !out.contains(&tab_id)
        {
            out.push(tab_id);
        }
    }
    out
}

/// What is being typed after an `@` that ends at the caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionQuery {
    /// Byte offset of the `@`.
    pub start: usize,
    pub query: String,
}

/// The mention being typed at byte offset `caret`, or `None` when the caret is not after a fresh `@`.
pub fn query_at(text: &str, caret: usize, book: &MentionBook) -> Option<MentionQuery> {
    let head = text.get(..caret)?;
    let start = head.rfind('@')?;
    let before = head[..start].chars().next_back();
    if before.is_some_and(|c| !c.is_whitespace() && !"([{\"',".contains(c)) {
        return None;
    }
    let query = &head[start + 1..];
    if query.starts_with(' ') || query.contains('\n') || query.chars().count() > QUERY_MAX_CHARS {
        return None;
    }
    // A finished token is not being typed any more, so Backspace after it takes it as a whole.
    if book
        .spans(text)
        .iter()
        .any(|span| span.range.start == start && span.range.end <= caret)
    {
        return None;
    }
    Some(MentionQuery {
        start,
        query: query.to_string(),
    })
}

/// Puts `@label` tokens for `labels` in place of `replace`, spaced from the text around them. Returns the new text and
/// where the caret goes, after the last token's space.
pub fn insert_mentions(text: &str, replace: Range<usize>, labels: &[String]) -> (String, usize) {
    let start = replace.start.min(text.len());
    let end = replace.end.clamp(start, text.len());
    let (head, tail) = (&text[..start], &text[end..]);
    let mut out = head.to_string();
    if !head.is_empty() && !head.ends_with(|c: char| c.is_whitespace() || "([{\"'".contains(c)) {
        out.push(' ');
    }
    for label in labels {
        out.push('@');
        out.push_str(label);
        out.push(' ');
    }
    let caret = out.len();
    out.push_str(tail.strip_prefix(' ').unwrap_or(tail));
    (out, caret)
}

/// Removes every token of `tab_id` from `text`, with the space after each.
pub fn remove_mention(text: &str, book: &MentionBook, tab_id: TabId) -> String {
    let mut out = text.to_string();
    for span in book.spans(text).into_iter().rev() {
        if span.tab_id != tab_id {
            continue;
        }
        let mut end = span.range.end;
        if out[end..].starts_with(' ') {
            end += 1;
        }
        out.replace_range(span.range.start..end, "");
    }
    out
}

/// The token a Backspace at `caret` would delete as a whole: one that ends right there.
pub fn token_ending_at(text: &str, caret: usize, book: &MentionBook) -> Option<Range<usize>> {
    book.spans(text)
        .into_iter()
        .map(|span| span.range)
        .find(|range| range.end == caret)
}

/// Which part of the picker's list a row is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MentionSection {
    Recent,
    Space,
    Essentials,
    OtherSpaces,
    Groups,
}

impl MentionSection {
    pub fn title(self) -> &'static str {
        match self {
            Self::Recent => "Open now",
            Self::Space => "This space",
            Self::Essentials => "Essentials",
            Self::OtherSpaces => "Other spaces",
            Self::Groups => "Groups",
        }
    }
}

/// One row of the `@` picker: a tab, or a group of tabs mentioned together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionCandidate {
    pub section: MentionSection,
    pub title: String,
    /// The host, or what a group holds.
    pub detail: String,
    /// One tab, or a group's tabs.
    pub tab_ids: Vec<TabId>,
    pub group: bool,
    /// The tab the panel is on.
    pub this_tab: bool,
}

fn is_empty_tab(tab: &Tab) -> bool {
    !tab.is_loading && (tab.url.is_empty() || tab.url == "about:blank" || tab.url == "about:newtab")
}

/// How well a row matches `query` (lower is better), or `None`.
fn match_rank(query: &str, title: &str, detail: &str, url: &str) -> Option<u8> {
    if query.is_empty() {
        return Some(0);
    }
    let title = title.to_lowercase();
    let detail = detail.to_lowercase();
    if title.starts_with(query) {
        Some(0)
    } else if title
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w.starts_with(query))
        || detail.starts_with(query)
    {
        Some(1)
    } else if title.contains(query) {
        Some(2)
    } else if detail.contains(query) || url.to_lowercase().contains(query) {
        Some(3)
    } else {
        None
    }
}

/// What the picker offers for `query` on tab `current`, where `previous` is the tab shown before it. Without a query
/// the rows come by section; with one, best match first.
pub fn mention_candidates(
    model: &BrowserModel,
    query: &str,
    current: Option<TabId>,
    previous: Option<TabId>,
) -> Vec<MentionCandidate> {
    let query = query.trim_end().to_lowercase();
    let private = current.is_some_and(|id| model.private_tabs.contains(&id));
    let offered = |tab: &Tab| {
        !tab.closing
            && model.private_tabs.contains(&tab.id) == private
            && (Some(tab.id) == current || !is_empty_tab(tab))
    };
    let space = current
        .and_then(|id| model.tab(id))
        .and_then(|t| t.space_id)
        .or(model.active_space);

    let mut ordered: Vec<(TabId, MentionSection)> = Vec::new();
    fn push(ordered: &mut Vec<(TabId, MentionSection)>, id: TabId, section: MentionSection) {
        if !ordered.iter().any(|(held, _)| *held == id) {
            ordered.push((id, section));
        }
    }
    for id in [current, previous].into_iter().flatten() {
        push(&mut ordered, id, MentionSection::Recent);
    }
    let space_tabs = |space: SpaceId| {
        let mut ids: Vec<TabId> = model.pinned_tabs_in_space(space).iter().map(|t| t.id).collect();
        for folder in model.folders.iter().filter(|f| f.space_id == space) {
            ids.extend(folder.tab_ids.iter().copied());
        }
        ids.extend(model.normal_tabs_in_space(space).iter().map(|t| t.id));
        ids
    };
    if let Some(space) = space {
        for id in space_tabs(space) {
            push(&mut ordered, id, MentionSection::Space);
        }
    }
    for tab in model.essential_tabs() {
        push(&mut ordered, tab.id, MentionSection::Essentials);
    }
    for tab in &model.tabs {
        let section = if tab.kind != TabKind::Essential && tab.space_id != space {
            MentionSection::OtherSpaces
        } else {
            MentionSection::Space
        };
        push(&mut ordered, tab.id, section);
    }

    let mut rows: Vec<(u8, MentionCandidate)> = Vec::new();
    for (id, section) in ordered {
        let Some(tab) = model.tab(id).filter(|t| offered(t)) else {
            continue;
        };
        let title = tab.display_title();
        let detail = host_of(&tab.url).to_string();
        let Some(rank) = match_rank(&query, &title, &detail, &tab.url) else {
            continue;
        };
        rows.push((
            rank,
            MentionCandidate {
                section,
                title,
                detail,
                tab_ids: vec![id],
                group: false,
                this_tab: Some(id) == current,
            },
        ));
    }

    let mut groups: Vec<(String, Vec<TabId>)> = Vec::new();
    if let Some(group) = current.and_then(|id| model.split_group_for_tab(id)) {
        groups.push(("Split view".to_string(), group.tab_ids.clone()));
    }
    for folder in model.folders.iter().filter(|f| Some(f.space_id) == space) {
        groups.push((folder.name.clone(), folder.tab_ids.clone()));
    }
    if let Some(space) = space {
        groups.push(("All tabs in this space".to_string(), space_tabs(space)));
    }
    for (title, ids) in groups {
        let ids: Vec<TabId> = ids
            .into_iter()
            .filter(|id| model.tab(*id).is_some_and(|t| offered(t) && !is_empty_tab(t)))
            .collect();
        if ids.len() < 2 || ids.len() > GROUP_MAX_TABS {
            continue;
        }
        let detail = format!("{} tabs", ids.len());
        let Some(rank) = match_rank(&query, &title, "", "") else {
            continue;
        };
        rows.push((
            rank,
            MentionCandidate {
                section: MentionSection::Groups,
                title,
                detail,
                tab_ids: ids,
                group: true,
                this_tab: false,
            },
        ));
    }
    if !query.is_empty() {
        rows.sort_by_key(|(rank, _)| *rank);
    }
    rows.into_iter().map(|(_, row)| row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book() -> MentionBook {
        let mut book = MentionBook::default();
        book.bind(TabId(1), "GitHub - planckify/zendia", "https://github.com/x");
        book.bind(TabId(2), "GitHub - another repository", "https://github.com/y");
        book
    }

    #[test]
    fn labels_are_short_and_unique() {
        let mut book = book();
        assert_eq!(
            book.bind(TabId(1), "GitHub - renamed page", "https://github.com/x"),
            "GitHub"
        );
        assert_eq!(
            book.bind(TabId(2), "GitHub - another", "https://github.com/y"),
            "GitHub (2)"
        );
        assert_eq!(
            book.bind(TabId(3), "(3) WhatsApp", "https://web.whatsapp.com/"),
            "WhatsApp"
        );
        assert_eq!(book.bind(TabId(4), "", "https://www.example.org/a"), "example.org");
        assert_eq!(book.bind(TabId(5), "[a](b) @c", "https://e.org"), "a b c");
        // The tab navigated: it gets the new page's name, and the old token still means it.
        assert_eq!(book.bind(TabId(1), "Amazon", "https://amazon.com"), "Amazon");
        assert_eq!(book.spans("@GitHub")[0].tab_id, TabId(1));
    }

    #[test]
    fn tokens_are_found_whole_and_longest_first() {
        let book = book();
        let spans = book.spans("copy @GitHub (2) into @GitHub, not a@GitHub or @GitHubber");
        assert_eq!(
            spans.iter().map(|s| (s.tab_id, s.label.as_str())).collect::<Vec<_>>(),
            vec![(TabId(2), "GitHub (2)"), (TabId(1), "GitHub")]
        );
    }

    #[test]
    fn a_prompt_round_trips_and_typed_wire_form_mentions_nothing() {
        let book = book();
        let prompt = book.encode("compare @GitHub with @GitHub (2) \u{2014} @[x](zendia-tab:9)");
        assert_eq!(mentioned_tabs(&prompt), vec![TabId(1), TabId(2)]);
        assert_eq!(
            display_text(&prompt),
            "compare @GitHub with @GitHub (2) \u{2014} @[x]\u{200b}(zendia-tab:9)"
        );
        let mut fresh = MentionBook::default();
        let back = fresh.adopt(&prompt);
        assert_eq!(fresh.spans(&back).len(), 2);
        assert_eq!(fresh.encode(&back), prompt);
    }

    #[test]
    fn the_query_is_what_follows_a_fresh_at() {
        let book = book();
        let at = |text: &str| query_at(text, text.len(), &book).map(|q| q.query);
        assert_eq!(at("@"), Some(String::new()));
        assert_eq!(at("open @git pull"), Some("git pull".to_string()));
        assert_eq!(at("mail me@example"), None);
        assert_eq!(at("@ "), None);
        assert_eq!(at("@GitHub"), None);
        assert_eq!(at("@GitHub "), None);
        assert_eq!(at("@GitHu"), Some("GitHu".to_string()));
        assert_eq!(at("@GitHub and then"), None);
        assert_eq!(query_at("@ab cd", 3, &book).map(|q| q.query), Some("ab".to_string()));
    }

    #[test]
    fn tokens_are_inserted_spaced_and_removed_whole() {
        let labels = vec!["GitHub".to_string()];
        assert_eq!(insert_mentions("", 0..0, &labels), ("@GitHub ".to_string(), 8));
        assert_eq!(
            insert_mentions("open", 4..4, &labels),
            ("open @GitHub ".to_string(), 13)
        );
        assert_eq!(
            insert_mentions("see @gi now", 4..7, &labels),
            ("see @GitHub now".to_string(), 12)
        );
        let book = book();
        assert_eq!(
            remove_mention("a @GitHub b @GitHub (2) c", &book, TabId(1)),
            "a b @GitHub (2) c"
        );
        assert_eq!(token_ending_at("a @GitHub", 9, &book), Some(2..9));
    }

    #[test]
    fn candidates_lead_with_this_tab_and_filter_by_the_query() {
        let model = crate::stub::sample_model(true);
        let current = model.active_tab;
        let all = mention_candidates(&model, "", current, None);
        assert!(all.first().is_some_and(|row| row.this_tab));
        let ids: Vec<_> = all.iter().filter(|r| !r.group).map(|r| r.tab_ids[0]).collect();
        let mut unique = ids.clone();
        unique.sort_by_key(|id| id.0);
        unique.dedup();
        assert_eq!(unique.len(), ids.len());
        let title = all.last().map(|r| r.title.clone()).unwrap();
        let found = mention_candidates(&model, &title, current, None);
        assert!(found.iter().any(|r| r.title == title));
        assert!(mention_candidates(&model, "no tab says this at all", current, None).is_empty());
    }
}
