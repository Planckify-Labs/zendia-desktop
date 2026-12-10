/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Search shortcuts, as Firefox's Search settings have them: every engine can have a keyword (the built-in ones come
//! with `@name` aliases), typing `<keyword> <terms>` in the address bar searches that engine, engines can be added
//! (name, URL with `%s`, keyword) and removed, and "Restore Default Search Engines" brings removed built-in ones back.
//! A keyword another engine uses is refused with Firefox's "Duplicate Keyword" message.

use crate::address_bar::SearchEngine;
use crate::settings::BrowserSettings;

/// An engine the user added in Settings → Search.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CustomSearchEngine {
    pub name: String,
    pub search_url: String,
    #[serde(default)]
    pub keyword: String,
}

/// One row of Settings → Search → Search Shortcuts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchEngineEntry {
    pub engine: SearchEngine,
    /// Empty when the engine has none.
    pub keyword: String,
    pub builtin: bool,
}

/// Firefox's alias for a built-in engine: `@` and its name in lower case without spaces (`@google`, `@duckduckgo`).
pub fn default_alias(name: &str) -> String {
    format!("@{}", name.to_lowercase().replace(' ', ""))
}

/// The engines in order: the built-in ones the user kept, then the added ones.
pub fn search_engines(settings: &BrowserSettings) -> Vec<SearchEngineEntry> {
    let mut entries: Vec<SearchEngineEntry> = SearchEngine::builtin_engines()
        .into_iter()
        .filter(|engine| !settings.hidden_search_engines.contains(&engine.name))
        .map(|engine| SearchEngineEntry {
            keyword: settings
                .search_keywords
                .get(&engine.name)
                .cloned()
                .unwrap_or_else(|| default_alias(&engine.name)),
            engine,
            builtin: true,
        })
        .collect();
    entries.extend(settings.custom_search_engines.iter().map(|custom| SearchEngineEntry {
        engine: SearchEngine::new(custom.name.clone(), custom.search_url.clone()),
        keyword: custom.keyword.clone(),
        builtin: false,
    }));
    entries
}

/// The engine named `name`, built-in or added.
pub fn find_search_engine(settings: &BrowserSettings, name: &str) -> Option<SearchEngine> {
    search_engines(settings)
        .into_iter()
        .find(|entry| entry.engine.name.eq_ignore_ascii_case(name.trim()))
        .map(|entry| entry.engine)
}

/// The engine (other than `except`) that already uses `keyword`.
pub fn keyword_owner(settings: &BrowserSettings, keyword: &str, except: &str) -> Option<String> {
    let keyword = keyword.trim();
    if keyword.is_empty() {
        return None;
    }
    search_engines(settings)
        .into_iter()
        .find(|entry| entry.engine.name != except && entry.keyword.eq_ignore_ascii_case(keyword))
        .map(|entry| entry.engine.name)
}

/// Firefox's message for a keyword that is taken.
pub fn duplicate_keyword_message(owner: &str) -> String {
    format!("You have chosen a keyword that is currently in use by “{owner}”. Please select another.")
}

/// `<keyword> <terms>` typed in the address bar: the search URL of that engine, if the first word is a keyword and
/// terms follow.
pub fn keyword_search_url(settings: &BrowserSettings, input: &str) -> Option<String> {
    let trimmed = input.trim();
    let (word, terms) = trimmed.split_once(char::is_whitespace)?;
    let terms = terms.trim();
    if terms.is_empty() {
        return None;
    }
    search_engines(settings)
        .into_iter()
        .find(|entry| !entry.keyword.is_empty() && entry.keyword.eq_ignore_ascii_case(word))
        .map(|entry| entry.engine.search_url_for(terms))
}

/// Checks a new engine as Firefox's "Add Search Engine" dialog does: a name no other engine has, an http(s) URL with
/// `%s` where the terms go, and a free keyword.
pub fn validate_new_engine(
    settings: &BrowserSettings,
    name: &str,
    search_url: &str,
    keyword: &str,
) -> Result<(), String> {
    let name = name.trim();
    let url = search_url.trim();
    if name.is_empty() {
        return Err("Enter a name for the search engine.".to_string());
    }
    if find_search_engine(settings, name).is_some() {
        return Err(format!("A search engine named “{name}” already exists."));
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) || !url.contains("%s") {
        return Err("Enter a web address with %s where the search terms go.".to_string());
    }
    if let Some(owner) = keyword_owner(settings, keyword, "") {
        return Err(duplicate_keyword_message(&owner));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_engines_have_firefox_aliases_and_keywords_search() {
        let settings = BrowserSettings::default();
        let entries = search_engines(&settings);
        let google = entries.iter().find(|e| e.engine.name == "Google").unwrap();
        assert_eq!(google.keyword, "@google");
        assert!(google.builtin);
        let url = keyword_search_url(&settings, "@duckduckgo rust lang").unwrap();
        assert!(url.starts_with("https://duckduckgo.com/?q=rust"));
        assert_eq!(keyword_search_url(&settings, "@google"), None);
        assert_eq!(keyword_search_url(&settings, "rust lang"), None);
    }

    #[test]
    fn added_engines_keywords_and_duplicates() {
        let mut settings = BrowserSettings::default();
        settings.custom_search_engines.push(CustomSearchEngine {
            name: "Docs".to_string(),
            search_url: "https://docs.test/?q=%s".to_string(),
            keyword: "d".to_string(),
        });
        assert_eq!(
            keyword_search_url(&settings, "d tokio").as_deref(),
            Some("https://docs.test/?q=tokio")
        );
        assert_eq!(keyword_owner(&settings, "D", "Google").as_deref(), Some("Docs"));
        assert!(
            validate_new_engine(&settings, "Other", "https://o.test/?q=%s", "d")
                .unwrap_err()
                .contains("“Docs”")
        );
        assert!(validate_new_engine(&settings, "docs", "https://o.test/?q=%s", "").is_err());
        assert!(validate_new_engine(&settings, "Other", "https://o.test/", "").is_err());
        assert!(validate_new_engine(&settings, "Other", "https://o.test/?q=%s", "o").is_ok());

        settings.hidden_search_engines.push("Google".to_string());
        assert!(find_search_engine(&settings, "Google").is_none());
        settings.search_keywords.insert("Bing".to_string(), String::new());
        assert_eq!(keyword_search_url(&settings, "@bing x"), None);
    }
}
