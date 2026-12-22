// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The link grabber: links come in (page, selection, clipboard, list, Click'n'Load), folders and site sets are
//! listed by the server, every link is looked up a few at a time, and the ticked ones are downloaded, each package
//! into its folder.

use super::StubBackend;
use crate::commands::{Command, CommandError, CommandResult};
use crate::download_source::build_download_spec;
use crate::downloads::add::StartWhen;
use crate::downloads::archives::{self, ArchivePhase, ArchiveStatus};
use crate::downloads::batch::extract_links;
use crate::downloads::current_unix_seconds;
use crate::downloads::grabber::{
    ClickNLoadOffer, GrabItem, GrabPackage, GrabberState, Lookup, ZipPick, group_links, is_zip, name_of,
    needs_expanding, package_folder,
};
use crate::downloads::grabber_requests::GrabRequest;
use crate::events::{Event, ViewRequest};
use crate::model::{
    ChecksumAlgorithm, Download, DownloadChecksum, DownloadErrorKind, DownloadId, DownloadKind, DownloadOwner,
    DownloadStatus,
};
use std::path::Path;
use zendia_download_protocol::DownloadSpec;
use zendia_download_protocol::grabber::{ClickNLoadPackage, ExpandLimits, GrabbedFile, ZipListing};

/// How many links are looked up at once.
pub const LOOKUPS_AT_ONCE: usize = 4;

/// Whether a link's name is a file of a known type (not a page).
fn looks_like_file(categories: &[crate::downloads::categories::Category], name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let page = [".html", ".htm", ".php", ".asp", ".aspx", ".jsp"]
        .iter()
        .any(|e| lower.ends_with(e))
        || !lower.contains('.');
    !page && crate::downloads::categories::category_for(categories, name).is_some_and(|c| c.id != "other")
}

impl StubBackend {
    fn publish_grabber(&self) {
        let grabber = self.lock_state().model.grabber.clone();
        self.bus.publish(Event::GrabberChanged { grabber });
    }

    fn change_grabber<T>(&self, change: impl FnOnce(&mut GrabberState) -> T) -> T {
        let out = {
            let mut state = self.lock_state();
            change(&mut state.model.grabber)
        };
        self.publish_grabber();
        out
    }

    fn next_grab_request(&self, purpose: GrabRequest) -> u64 {
        let mut state = self.lock_state();
        let id = state.model.grabber.fresh_id();
        state.grabber_requests.insert(id, purpose);
        id
    }

    fn take_grab_request(&self, request_id: u64) -> Option<GrabRequest> {
        self.lock_state().grabber_requests.remove(&request_id)
    }

    /// A spec for asking the server about `url`, with Settings' site rules and logins.
    fn grab_spec(&self, url: &str, cookie: Option<&str>) -> DownloadSpec {
        let dir = self.default_dir();
        let row = Download {
            url: url.to_string(),
            filename: name_of(url),
            cookie_header: cookie.map(str::to_string),
            ..Download::default()
        };
        let mut spec = build_download_spec(&row, &dir, false);
        self.prepare_download_spec(&mut spec);
        spec
    }

    /// Adds the links in `text`; folders and site sets are listed by the server, the rest grouped into packages.
    pub(super) fn grabber_add(
        &self,
        text: &str,
        source: &str,
        passwords: Vec<String>,
        name: Option<String>,
        expand_sets: bool,
    ) -> usize {
        let links = extract_links(text);
        if links.is_empty() {
            return 0;
        }
        let categories = self.lock_state().model.download_prefs.general.folder_categories();
        let (expand, plain): (Vec<String>, Vec<String>) =
            links.iter().cloned().partition(|l| expand_sets && needs_expanding(l));
        let mut requests = Vec::new();
        self.change_grabber(|g| {
            // The newest packages come first.
            let before = g.packages.len();
            for url in &expand {
                let id = g.fresh_id();
                g.packages.push(GrabPackage {
                    id,
                    name: name_of(url),
                    expanded: true,
                    source: url.clone(),
                    items: Vec::new(),
                    passwords: passwords.clone(),
                    expanding: Some(0),
                    note: None,
                });
                requests.push((id, url.clone()));
            }
            let groups = match &name {
                Some(n) if !plain.is_empty() => vec![(n.clone(), plain.clone())],
                _ => group_links(&plain, &format!("Links from {source}")),
            };
            for (package_name, urls) in groups {
                let id = g.fresh_id();
                let items = urls
                    .iter()
                    .map(|u| {
                        let name = name_of(u);
                        // Files of a known type start ticked; pages and other links wait for a tick.
                        let checked = expand_sets || looks_like_file(&categories, &name);
                        GrabItem {
                            id: g.fresh_id(),
                            url: u.clone(),
                            path: name.clone(),
                            name,
                            size: None,
                            sha256: None,
                            cookie: None,
                            checked,
                            lookup: Lookup::Waiting,
                        }
                    })
                    .collect();
                g.packages.push(GrabPackage {
                    id,
                    name: package_name,
                    expanded: true,
                    source: source.to_string(),
                    items,
                    passwords: passwords.clone(),
                    expanding: None,
                    note: None,
                });
            }
            let added: Vec<GrabPackage> = g.packages.drain(before..).collect();
            g.packages.splice(0..0, added);
        });
        if let Some(src) = self.current_download_source() {
            for (package, url) in requests {
                let req = self.next_grab_request(GrabRequest::Expand { package });
                self.change_grabber(|g| {
                    if let Some(p) = g.packages.iter_mut().find(|p| p.id == package) {
                        p.expanding = Some(req);
                    }
                });
                let spec = self.grab_spec(&url, None);
                if let Err(e) = src.expand(req, spec, ExpandLimits::default()) {
                    self.feed_expand_failed(req, DownloadErrorKind::Other, e.to_string());
                }
            }
        }
        self.pump_lookups();
        links.len()
    }

    /// Starts look-ups until [`LOOKUPS_AT_ONCE`] run.
    fn pump_lookups(&self) {
        let Some(src) = self.current_download_source() else {
            return;
        };
        loop {
            let next = {
                let mut state = self.lock_state();
                let g = &mut state.model.grabber;
                let running = g
                    .packages
                    .iter()
                    .flat_map(|p| p.items.iter())
                    .filter(|i| i.lookup == Lookup::Checking)
                    .count();
                if running >= LOOKUPS_AT_ONCE {
                    None
                } else {
                    g.packages
                        .iter_mut()
                        .flat_map(|p| p.items.iter_mut())
                        .find(|i| i.checked && i.lookup == Lookup::Waiting)
                        .map(|i| {
                            i.lookup = Lookup::Checking;
                            (i.id, i.url.clone(), i.cookie.clone())
                        })
                }
            };
            let Some((item, url, cookie)) = next else {
                break;
            };
            let req = self.next_grab_request(GrabRequest::LookUp { item });
            let spec = self.grab_spec(&url, cookie.as_deref());
            if let Err(e) = src.look_up(req, spec) {
                self.take_grab_request(req);
                self.set_lookup(item, Lookup::Offline { reason: e.to_string() });
            }
        }
        self.publish_grabber();
    }

    fn set_lookup(&self, item: u64, lookup: Lookup) {
        let mut state = self.lock_state();
        if let Some(i) = state.model.grabber.item_mut(item) {
            i.lookup = lookup;
        }
    }

    pub fn feed_looked_up(&self, request_id: u64, filename: String, total_bytes: Option<u64>) {
        let Some(GrabRequest::LookUp { item }) = self.take_grab_request(request_id) else {
            return;
        };
        {
            let mut state = self.lock_state();
            if let Some(i) = state.model.grabber.item_mut(item) {
                i.lookup = Lookup::Online;
                i.size = total_bytes.or(i.size);
                if !filename.is_empty() && i.path == i.name {
                    i.name = filename.clone();
                    i.path = filename;
                }
            }
        }
        self.pump_lookups();
    }

    pub fn feed_look_up_failed(&self, request_id: u64, message: String) {
        let Some(GrabRequest::LookUp { item }) = self.take_grab_request(request_id) else {
            return;
        };
        self.set_lookup(item, Lookup::Offline { reason: message });
        self.pump_lookups();
    }

    pub fn feed_expanded(&self, request_id: u64, title: String, files: Vec<GrabbedFile>, truncated: Option<String>) {
        let Some(GrabRequest::Expand { package }) = self.take_grab_request(request_id) else {
            return;
        };
        self.change_grabber(|g| {
            let mut ids = Vec::new();
            for _ in 0..files.len() {
                ids.push(g.fresh_id());
            }
            let Some(p) = g.packages.iter_mut().find(|p| p.id == package) else {
                return;
            };
            p.name = title;
            p.expanding = None;
            p.note = truncated;
            p.items = files
                .into_iter()
                .zip(ids)
                .map(|(f, id)| {
                    let name = f.path.rsplit('/').next().unwrap_or(&f.path).to_string();
                    GrabItem {
                        id,
                        url: f.url,
                        name,
                        path: f.path,
                        // A size from the site's own list counts as found.
                        lookup: if f.size.is_some() {
                            Lookup::Online
                        } else {
                            Lookup::Waiting
                        },
                        size: f.size,
                        sha256: f.sha256,
                        cookie: f.cookie,
                        checked: true,
                    }
                })
                .collect();
            if p.items.is_empty() {
                p.note.get_or_insert_with(|| "Nothing to download here".into());
            }
        });
        self.pump_lookups();
    }

    pub fn feed_expand_failed(&self, request_id: u64, _kind: DownloadErrorKind, message: String) {
        match self.take_grab_request(request_id) {
            Some(GrabRequest::Expand { package }) => self.change_grabber(|g| {
                if let Some(p) = g.packages.iter_mut().find(|p| p.id == package) {
                    p.expanding = None;
                    p.note = Some(message);
                }
            }),
            Some(GrabRequest::Zip) => self.change_grabber(|g| {
                if let Some(z) = g.zip.as_mut() {
                    z.loading = false;
                    z.error = Some(message);
                }
            }),
            _ => {}
        }
    }

    pub fn feed_remote_zip_listed(&self, request_id: u64, entries: Vec<ZipListing>, total_bytes: u64) {
        if self.take_grab_request(request_id) != Some(GrabRequest::Zip) {
            return;
        }
        self.change_grabber(|g| {
            if let Some(z) = g.zip.as_mut().filter(|z| z.request_id == request_id) {
                z.loading = false;
                z.total_bytes = total_bytes;
                z.entries = entries;
                z.chosen.clear();
            }
        });
    }

    pub fn feed_click_n_load_offer(&self, package: ClickNLoadPackage) {
        let source = package.source.clone();
        self.change_grabber(|g| {
            let id = g.fresh_id();
            g.offers.push(ClickNLoadOffer { id, package });
        });
        self.notify_or_hold(
            "Click'n'Load",
            &format!("{source} sent links; Zendia asks before adding them"),
            None,
        );
    }

    pub fn feed_click_n_load_status(&self, listening: bool, error: Option<String>) {
        self.change_grabber(|g| {
            g.click_n_load = Some(listening);
            g.click_n_load_error = error;
        });
    }

    /// Turns the listener on after the server starts, when Settings say so.
    pub fn apply_click_n_load(&self) {
        let enabled = self.lock_state().model.download_prefs.general.click_n_load;
        if enabled && let Some(src) = self.current_download_source() {
            let _ = src.set_click_n_load(true);
        }
    }

    /// Downloads the ticked links; started packages leave the grabber.
    fn grabber_start(&self, later: bool) -> CommandResult {
        let packages: Vec<GrabPackage> = self.lock_state().model.grabber.packages.clone();
        let start = if later { StartWhen::Later } else { StartWhen::Now };
        let base = self.default_dir();
        let mut started = 0;
        let mut done_packages = Vec::new();
        for p in packages.iter().filter(|p| p.checked() > 0 && p.expanding.is_none()) {
            if !p.passwords.is_empty() {
                let mut list = self.archive_passwords();
                for pw in p.passwords.iter().rev() {
                    list = archives::with_first(&list, pw);
                }
                let _ = self.save_archive_passwords(&list);
            }
            let in_folder = p.items.len() > 1 || p.items.iter().any(|i| i.path.contains('/'));
            for item in p.items.iter().filter(|i| i.checked) {
                let folder = in_folder.then(|| {
                    let mut f = base.join(package_folder(&p.name));
                    if let Some((dirs, _)) = item.path.rsplit_once('/') {
                        for d in dirs.split('/') {
                            f.push(package_folder(d));
                        }
                    }
                    f.to_string_lossy().into_owned()
                });
                let (sha, cookie) = (item.sha256.clone(), item.cookie.clone());
                // An HLS or DASH playlist the page's player fetched: yt-dlp reads it, the engine fetches its pieces,
                // with the page as the referrer, named after the page (the playlist has no title of its own).
                let video_job = is_stream_playlist(&item.url)
                    .then(|| {
                        let mut options = self.lock_state().model.download_prefs.video.defaults.clone();
                        if p.source.starts_with("http") {
                            options.workarounds.headers.push(("Referer".into(), p.source.clone()));
                        }
                        let title: String = item
                            .name
                            .chars()
                            .map(|c| if matches!(c, '/' | '\\' | '\0') { '_' } else { c })
                            .collect::<String>()
                            .replace('%', "%%");
                        if !title.trim().is_empty() {
                            options.filesystem.output = Some(format!("{}.%(ext)s", title.trim()));
                        }
                        let (use_engine, connections) = {
                            let st = self.lock_state();
                            (
                                st.model.download_prefs.video.use_engine,
                                st.model.settings.downloads_default_connections,
                            )
                        };
                        serde_json::to_string(&zendia_download_protocol::video::job::VideoJob {
                            url: item.url.clone(),
                            selector: "bv*+ba/b".into(),
                            options,
                            folder: folder
                                .clone()
                                .unwrap_or_else(|| self.default_dir().to_string_lossy().into_owned()),
                            use_engine,
                            connections,
                            ..Default::default()
                        })
                        .ok()
                    })
                    .flatten();
                let r = self.add_managed_with(
                    &item.url,
                    Some(item.name.clone()),
                    folder,
                    None,
                    None,
                    &start,
                    false,
                    move |row| {
                        if let Some(hex) = sha {
                            row.checksum = Some(DownloadChecksum {
                                algorithm: ChecksumAlgorithm::Sha256,
                                expected_hex: Some(hex),
                                computed_hex: None,
                                verified: None,
                            });
                        }
                        row.cookie_header = cookie;
                        if let Some(job) = video_job {
                            row.kind = crate::model::DownloadKind::Video;
                            row.video_job = Some(job);
                        }
                    },
                );
                if r.is_ok() {
                    started += 1;
                }
            }
            done_packages.push(p.id);
        }
        // Started links leave the grabber; what was not ticked stays, and empty packages go.
        self.change_grabber(|g| {
            for p in g.packages.iter_mut().filter(|p| done_packages.contains(&p.id)) {
                p.items.retain(|i| !i.checked);
            }
            g.packages
                .retain(|p| !(done_packages.contains(&p.id) && p.items.is_empty()));
        });
        if started == 0 {
            return Err(CommandError::Failed("Nothing is ticked".into()));
        }
        Ok(())
    }

    fn zip_fetch(&self) -> CommandResult {
        let pick = self
            .lock_state()
            .model
            .grabber
            .zip
            .clone()
            .filter(|z| !z.chosen.is_empty())
            .ok_or_else(|| CommandError::Failed("Choose some files first".into()))?;
        let src = self
            .current_download_source()
            .ok_or_else(|| CommandError::Failed("The download server is not running".into()))?;
        let id = self.allocate_download_id();
        let dest = Path::new(&self.default_dir()).join(archives::archive_stem(&pick.name));
        let total: u64 = pick
            .entries
            .iter()
            .filter(|e| pick.chosen.contains(&e.index))
            .map(|e| e.size)
            .sum();
        let row = Download {
            id,
            filename: format!("{} ({} of its files)", pick.name, pick.chosen.len()),
            url: pick.url.clone(),
            status: DownloadStatus::InProgress,
            owner: DownloadOwner::Engine,
            kind: DownloadKind::Http,
            total_bytes: Some(total),
            target_folder: Some(dest.to_string_lossy().into_owned()),
            added_at_unix: current_unix_seconds(),
            updated_at_unix: current_unix_seconds(),
            remote_zip_entries: Some(pick.chosen.clone()),
            archive: Some(ArchiveStatus::new(
                ArchivePhase::Extracting {
                    done: 0,
                    total: Some(total),
                    current: String::new(),
                },
                false,
            )),
            ..Download::default()
        };
        self.lock_state().model.downloads.push(row.clone());
        self.bus.publish(Event::DownloadUpdated { download: row.clone() });
        let spec = self.grab_spec(&pick.url, None);
        let passwords = self.archive_passwords();
        src.fetch_remote_zip(
            &row,
            spec,
            pick.chosen.clone(),
            dest.to_string_lossy().into_owned(),
            passwords,
        )?;
        self.change_grabber(|g| g.zip = None);
        Ok(())
    }

    /// Settles a row that fetched entries of a ZIP on a server when its extraction ends.
    pub(super) fn finish_remote_zip_row(
        &self,
        id: DownloadId,
        ok: bool,
        placed: Option<String>,
        message: Option<String>,
    ) {
        let updated = {
            let mut state = self.lock_state();
            let Some(row) = state
                .model
                .downloads
                .iter_mut()
                .find(|d| d.id == id && d.remote_zip_entries.is_some())
            else {
                return;
            };
            row.status = if ok {
                DownloadStatus::Completed
            } else {
                DownloadStatus::Failed {
                    reason: message.unwrap_or_else(|| "The files could not be fetched".into()),
                }
            };
            if ok {
                row.bytes_received = row.total_bytes.unwrap_or(0);
                row.target_path = placed;
                row.file_exists = row.target_path.is_some();
                row.finished_at_unix = Some(current_unix_seconds());
            }
            row.clone()
        };
        self.bus.publish(Event::DownloadUpdated { download: updated });
    }

    pub(super) fn handle_grabber_command(&self, command: Command) -> CommandResult {
        match command {
            Command::DownloadGrabberAdd { text, source, expand } => {
                let n = self.grabber_add(
                    &text,
                    source.as_deref().unwrap_or("pasted text"),
                    Vec::new(),
                    None,
                    expand,
                );
                if n == 0 {
                    return Err(CommandError::Failed("No links found".into()));
                }
                self.request_view(ViewRequest::OpenGrabber);
                Ok(())
            }
            Command::DownloadGrabberCollect { scope } => {
                self.request_view(ViewRequest::GrabberCollect {
                    scope: scope.unwrap_or_else(|| "page".into()),
                });
                Ok(())
            }
            Command::DownloadGrabberToggle { id, checked } => {
                self.change_grabber(|g| {
                    if let Some(p) = g.packages.iter_mut().find(|p| p.id == id) {
                        p.items.iter_mut().for_each(|i| i.checked = checked);
                    } else if let Some(i) = g.item_mut(id) {
                        i.checked = checked;
                    }
                });
                // A newly ticked link is looked up.
                self.pump_lookups();
                Ok(())
            }
            Command::DownloadGrabberExpandPackage { id, expanded } => {
                self.change_grabber(|g| {
                    if let Some(p) = g.packages.iter_mut().find(|p| p.id == id) {
                        p.expanded = expanded;
                    }
                });
                Ok(())
            }
            Command::DownloadGrabberRename { id, name } => {
                let name = name.trim().to_string();
                if name.is_empty() {
                    return Err(CommandError::Failed("A package needs a name".into()));
                }
                self.change_grabber(|g| {
                    if let Some(p) = g.packages.iter_mut().find(|p| p.id == id) {
                        p.name = name;
                    }
                });
                Ok(())
            }
            Command::DownloadGrabberRemove { id } => {
                self.change_grabber(|g| {
                    g.packages.retain(|p| p.id != id);
                    for p in &mut g.packages {
                        p.items.retain(|i| i.id != id);
                    }
                    g.packages
                        .retain(|p| !p.items.is_empty() || p.expanding.is_some() || p.note.is_some());
                });
                Ok(())
            }
            Command::DownloadGrabberClear => {
                self.change_grabber(|g| g.packages.clear());
                Ok(())
            }
            Command::DownloadGrabberSetFilters { filters } => {
                self.change_grabber(|g| g.filters = *filters);
                Ok(())
            }
            Command::DownloadGrabberLookUp => {
                self.change_grabber(|g| {
                    for i in g.packages.iter_mut().flat_map(|p| p.items.iter_mut()) {
                        if matches!(i.lookup, Lookup::Offline { .. }) {
                            i.lookup = Lookup::Waiting;
                        }
                    }
                });
                self.pump_lookups();
                Ok(())
            }
            Command::DownloadGrabberStart { later } => self.grabber_start(later),
            Command::DownloadGrabberZipOpen { url } => {
                if !is_zip(&url) {
                    return Err(CommandError::Failed(
                        "Only ZIPs on web servers can be looked into".into(),
                    ));
                }
                let req = self.next_grab_request(GrabRequest::Zip);
                self.change_grabber(|g| {
                    g.zip = Some(ZipPick {
                        request_id: req,
                        name: name_of(&url),
                        url: url.clone(),
                        entries: Vec::new(),
                        chosen: Vec::new(),
                        loading: true,
                        error: None,
                        total_bytes: 0,
                    })
                });
                if let Some(src) = self.current_download_source() {
                    let spec = self.grab_spec(&url, None);
                    if let Err(e) = src.list_remote_zip(req, spec) {
                        self.feed_expand_failed(req, DownloadErrorKind::Other, e.to_string());
                    }
                }
                Ok(())
            }
            Command::DownloadGrabberZipToggle { index } => {
                let index = index as usize;
                self.change_grabber(|g| {
                    if let Some(z) = g.zip.as_mut()
                        && z.entries.iter().any(|e| e.index == index && !e.is_dir)
                    {
                        if let Some(at) = z.chosen.iter().position(|c| *c == index) {
                            z.chosen.remove(at);
                        } else {
                            z.chosen.push(index);
                        }
                    }
                });
                Ok(())
            }
            Command::DownloadGrabberZipFetch => self.zip_fetch(),
            Command::DownloadGrabberZipClose => {
                self.change_grabber(|g| g.zip = None);
                Ok(())
            }
            Command::DownloadClickNLoadAnswer { id, accept } => {
                let offer = self.change_grabber(|g| {
                    let at = g.offers.iter().position(|o| o.id == id)?;
                    Some(g.offers.remove(at))
                });
                if accept && let Some(o) = offer {
                    let p = o.package;
                    let name = (!p.name.is_empty()).then(|| p.name.clone());
                    let host = url::Url::parse(&p.source)
                        .ok()
                        .and_then(|u| u.host_str().map(str::to_string))
                        .unwrap_or_else(|| p.source.clone());
                    self.grabber_add(
                        &p.links.join("\n"),
                        &format!("Click'n'Load from {host}"),
                        p.passwords,
                        name,
                        false,
                    );
                    self.request_view(ViewRequest::OpenGrabber);
                }
                Ok(())
            }
            Command::DownloadPrefsSetClickNLoad { enabled } => {
                let (all, path) = {
                    let mut state = self.lock_state();
                    state.model.download_prefs.general.click_n_load = enabled;
                    (state.model.download_prefs.clone(), state.download_prefs_path.clone())
                };
                if let Some(path) = path {
                    crate::download_prefs::save_download_prefs(&path, &all)
                        .map_err(|e| CommandError::Failed(format!("Could not save the download settings: {e}")))?;
                }
                self.bus.publish(Event::DownloadPrefsChanged { prefs: all });
                if let Some(src) = self.current_download_source() {
                    src.set_click_n_load(enabled)?;
                }
                Ok(())
            }
            other => self.handle_video_command(other),
        }
    }
}

/// An HLS or DASH playlist (what a page's player streams from).
fn is_stream_playlist(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    path.ends_with(".m3u8") || path.ends_with(".mpd")
}

#[cfg(test)]
mod tests {
    use super::super::with_slashes;
    use super::*;
    use crate::BrowserCore;
    use crate::download_source::DownloadSource;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Fake {
        expands: Mutex<Vec<(u64, String)>>,
        lookups: Mutex<Vec<(u64, String)>>,
        started: Mutex<Vec<Download>>,
        zips: Mutex<Vec<(u64, String)>>,
        fetched: Mutex<Vec<(DownloadId, Vec<usize>, String)>>,
    }

    impl DownloadSource for Fake {
        fn default_download_dir(&self) -> PathBuf {
            PathBuf::from("/dl")
        }
        fn start(&self, d: &Download, _: DownloadSpec) -> CommandResult {
            self.started.lock().unwrap().push(d.clone());
            Ok(())
        }
        fn pause(&self, _: &Download) -> CommandResult {
            Ok(())
        }
        fn resume(&self, _: &Download, _: DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn retry(&self, _: &Download, _: DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn cancel(&self, _: &Download) -> CommandResult {
            Ok(())
        }
        fn remove(&self, _: &Download, _: bool) -> CommandResult {
            Ok(())
        }
        fn expand(&self, request_id: u64, spec: DownloadSpec, _: ExpandLimits) -> CommandResult {
            self.expands.lock().unwrap().push((request_id, spec.url));
            Ok(())
        }
        fn look_up(&self, request_id: u64, spec: DownloadSpec) -> CommandResult {
            self.lookups.lock().unwrap().push((request_id, spec.url));
            Ok(())
        }
        fn list_remote_zip(&self, request_id: u64, spec: DownloadSpec) -> CommandResult {
            self.zips.lock().unwrap().push((request_id, spec.url));
            Ok(())
        }
        fn fetch_remote_zip(
            &self,
            d: &Download,
            _: DownloadSpec,
            indexes: Vec<usize>,
            dest: String,
            _: Vec<String>,
        ) -> CommandResult {
            self.fetched.lock().unwrap().push((d.id, indexes, dest));
            Ok(())
        }
    }

    fn core() -> (StubBackend, Arc<Fake>) {
        let core = StubBackend::new();
        let fake = Arc::new(Fake::default());
        core.attach_download_source(fake.clone() as Arc<dyn DownloadSource>);
        (core, fake)
    }

    fn grabber(core: &StubBackend) -> GrabberState {
        core.model().grabber
    }

    #[test]
    fn links_are_grouped_looked_up_four_at_a_time_and_folders_listed() {
        let (core, fake) = core();
        let text = (1..=6)
            .map(|n| format!("https://h.example/Movie.part{n}.rar"))
            .chain(["https://mirror.example/pub/iso/".to_string()])
            .collect::<Vec<_>>()
            .join("\n");
        core.invoke(Command::DownloadGrabberAdd {
            text,
            source: Some("h.example".into()),
            expand: true,
        })
        .unwrap();
        let g = grabber(&core);
        assert_eq!(g.packages.len(), 2);
        assert_eq!(g.packages[1].name, "Movie");
        assert_eq!(g.packages[1].items.len(), 6);
        assert_eq!(fake.lookups.lock().unwrap().len(), LOOKUPS_AT_ONCE);
        let (expand_req, expand_url) = fake.expands.lock().unwrap()[0].clone();
        assert_eq!(expand_url, "https://mirror.example/pub/iso/");

        let (first, _) = fake.lookups.lock().unwrap()[0].clone();
        core.feed_looked_up(first, "Movie.part1.rar".into(), Some(1000));
        assert_eq!(
            fake.lookups.lock().unwrap().len(),
            LOOKUPS_AT_ONCE + 1,
            "the next one starts"
        );
        let (second, _) = fake.lookups.lock().unwrap()[1].clone();
        core.feed_look_up_failed(second, "File not found on server (HTTP 404)".into());
        let items = &grabber(&core).packages[1].items;
        assert_eq!((items[0].lookup.clone(), items[0].size), (Lookup::Online, Some(1000)));
        assert!(matches!(items[1].lookup, Lookup::Offline { .. }));

        core.feed_expanded(
            expand_req,
            "iso".into(),
            vec![
                GrabbedFile {
                    url: "https://mirror.example/pub/iso/a.iso".into(),
                    path: "a.iso".into(),
                    size: Some(5),
                    ..GrabbedFile::default()
                },
                GrabbedFile {
                    url: "https://mirror.example/pub/iso/old/b.iso".into(),
                    path: "old/b.iso".into(),
                    sha256: Some("a".repeat(64)),
                    ..GrabbedFile::default()
                },
            ],
            Some("folders deeper than 4 were left out".into()),
        );
        let p = &grabber(&core).packages[0];
        assert_eq!((p.name.as_str(), p.items.len(), p.expanding), ("iso", 2, None));
        assert_eq!(
            p.items[0].lookup,
            Lookup::Online,
            "a size from the listing counts as found"
        );
        assert_eq!(p.note.as_deref(), Some("folders deeper than 4 were left out"));
    }

    #[test]
    fn links_from_a_page_are_not_expanded_and_only_files_are_ticked_and_looked_up() {
        let (core, fake) = core();
        let text = [
            "https://github.com/some/repo",
            "https://en.wikipedia.org/wiki/Free_software",
            "https://docs.example.dev/",
            "https://files.example/tool-1.2.zip",
            "https://files.example/manual.pdf",
        ]
        .join("\n");
        core.invoke(Command::DownloadGrabberAdd {
            text,
            source: Some("a page".into()),
            expand: false,
        })
        .unwrap();
        assert!(
            fake.expands.lock().unwrap().is_empty(),
            "nothing gathered from a page is listed"
        );
        let items: Vec<GrabItem> = grabber(&core).packages.into_iter().flat_map(|p| p.items).collect();
        let ticked: Vec<&str> = items.iter().filter(|i| i.checked).map(|i| i.name.as_str()).collect();
        assert_eq!(ticked, ["tool-1.2.zip", "manual.pdf"]);
        assert_eq!(fake.lookups.lock().unwrap().len(), 2, "only ticked links are looked up");
        let page = items.iter().find(|i| i.name == "Free_software").unwrap().id;
        core.invoke(Command::DownloadGrabberToggle {
            id: page,
            checked: true,
        })
        .unwrap();
        assert_eq!(fake.lookups.lock().unwrap().len(), 3, "ticking one looks it up");
    }

    #[test]
    fn ticked_links_start_in_their_package_folder_with_digests() {
        let (core, fake) = core();
        core.invoke(Command::DownloadGrabberAdd {
            text: "https://mirror.example/pub/".into(),
            source: None,
            expand: true,
        })
        .unwrap();
        let (req, _) = fake.expands.lock().unwrap()[0].clone();
        core.feed_expanded(
            req,
            "pub".into(),
            vec![
                GrabbedFile {
                    url: "https://mirror.example/pub/a.bin".into(),
                    path: "a.bin".into(),
                    size: Some(5),
                    sha256: Some("b".repeat(64)),
                    ..GrabbedFile::default()
                },
                GrabbedFile {
                    url: "https://mirror.example/pub/sub/c.bin".into(),
                    path: "sub/c.bin".into(),
                    size: Some(5),
                    ..GrabbedFile::default()
                },
                GrabbedFile {
                    url: "https://mirror.example/pub/skip.bin".into(),
                    path: "skip.bin".into(),
                    size: Some(5),
                    ..GrabbedFile::default()
                },
            ],
            None,
        );
        let skip = grabber(&core).packages[0].items[2].id;
        core.invoke(Command::DownloadGrabberToggle {
            id: skip,
            checked: false,
        })
        .unwrap();
        core.invoke(Command::DownloadGrabberStart { later: false }).unwrap();
        let rows = core.model().downloads;
        let a = rows.iter().find(|d| d.filename == "a.bin").unwrap();
        assert_eq!(a.target_folder.as_deref().map(with_slashes).as_deref(), Some("/dl/pub"));
        assert_eq!(
            a.checksum.as_ref().and_then(|c| c.expected_hex.clone()),
            Some("b".repeat(64))
        );
        let c = rows.iter().find(|d| d.filename == "c.bin").unwrap();
        assert_eq!(
            c.target_folder.as_deref().map(with_slashes).as_deref(),
            Some("/dl/pub/sub")
        );
        assert!(!rows.iter().any(|d| d.filename == "skip.bin"));
        let left = grabber(&core);
        assert_eq!(left.packages.len(), 1, "the unticked link stays");
        assert_eq!(left.packages[0].items.len(), 1);
        assert_eq!(left.packages[0].items[0].name, "skip.bin");
        assert!(!fake.started.lock().unwrap().is_empty());
    }

    #[test]
    fn click_n_load_asks_first_and_a_zip_can_be_picked_from() {
        let (core, fake) = core();
        core.feed_click_n_load_offer(ClickNLoadPackage {
            name: "Season 1".into(),
            links: vec!["https://h.example/e1.mkv".into(), "https://h.example/x.txt".into()],
            source: "https://links.example".into(),
            passwords: vec!["pw".into()],
        });
        let offer = grabber(&core).offers[0].id;
        assert!(grabber(&core).packages.is_empty(), "nothing is added before the answer");
        core.invoke(Command::DownloadClickNLoadAnswer {
            id: offer,
            accept: true,
        })
        .unwrap();
        let g = grabber(&core);
        assert!(g.offers.is_empty());
        assert_eq!(
            (g.packages[0].name.as_str(), g.packages[0].items.len()),
            ("Season 1", 2)
        );
        assert_eq!(g.packages[0].passwords, ["pw"]);

        core.invoke(Command::DownloadGrabberZipOpen {
            url: "https://h.example/big.zip".into(),
        })
        .unwrap();
        let (req, _) = fake.zips.lock().unwrap()[0].clone();
        let entry = |index, name: &str| ZipListing {
            index,
            name: name.into(),
            size: 10,
            compressed: 5,
            is_dir: false,
            encrypted: false,
            supported: true,
        };
        core.feed_remote_zip_listed(req, vec![entry(0, "a.txt"), entry(1, "b.txt")], 100);
        core.invoke(Command::DownloadGrabberZipToggle { index: 1 }).unwrap();
        core.invoke(Command::DownloadGrabberZipFetch).unwrap();
        let (row, indexes, dest) = fake.fetched.lock().unwrap()[0].clone();
        assert_eq!((indexes, with_slashes(&dest).as_str()), (vec![1], "/dl/big"));
        core.feed_extracted(
            row,
            zendia_download_protocol::archive::ExtractResult {
                files: 1,
                placed: vec!["/dl/big/b.txt".into()],
                ..Default::default()
            },
        );
        let done = core.model().downloads.into_iter().find(|d| d.id == row).unwrap();
        assert_eq!(done.status, DownloadStatus::Completed);
        assert_eq!(done.target_path.as_deref(), Some("/dl/big/b.txt"));
    }
}
