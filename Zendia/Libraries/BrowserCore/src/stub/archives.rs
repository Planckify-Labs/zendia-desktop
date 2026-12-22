// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Finished archives: test, repair the damaged parts of a ZIP, extract, and the passwords to try. The work runs in
//! `zendia-download-server`; this keeps the row's state and decides what comes next.

use super::StubBackend;
use crate::commands::{Command, CommandError, CommandResult};
use crate::download_prefs;
use crate::download_source::build_download_spec;
use crate::downloads::archives::{
    self, ArchivePhase, ArchiveStatus, PASSWORDS_SECRET, SetState, extract_dest, is_archive, set_members, set_state,
};
use crate::events::Event;
use crate::model::{DownloadId, DownloadKind, DownloadLogLevel, DownloadStatus};
use std::path::Path;
use zendia_download_protocol::archive::{ArchiveJob, DamagedRange, ExtractResult};

impl StubBackend {
    /// The saved archive passwords, most useful first.
    pub(super) fn archive_passwords(&self) -> Vec<String> {
        let stored = self.secrets().and_then(|s| s.get(PASSWORDS_SECRET));
        archives::parse_passwords(stored.as_deref())
    }

    pub(super) fn save_archive_passwords(&self, list: &[String]) -> CommandResult {
        let store = self
            .secrets()
            .ok_or_else(|| CommandError::Failed("No place to keep passwords".into()))?;
        if list.is_empty() {
            store.delete(PASSWORDS_SECRET).map_err(CommandError::Failed)?;
        } else {
            store
                .set(PASSWORDS_SECRET, "Zendia archive passwords", &list.join("\n"))
                .map_err(CommandError::Failed)?;
        }
        let count = list.len() as u32;
        self.update_network_status(|s| s.archive_passwords = count);
        Ok(())
    }

    /// Reports how many archive passwords are saved (at startup and after a change of store).
    pub fn refresh_archive_password_count(&self) {
        let count = self.archive_passwords().len() as u32;
        self.update_network_status(|s| s.archive_passwords = count);
    }

    fn set_archive(&self, id: DownloadId, change: impl FnOnce(&mut Option<ArchiveStatus>)) {
        let updated = {
            let mut state = self.lock_state();
            let Some(row) = state.model.downloads.iter_mut().find(|d| d.id == id) else {
                return;
            };
            change(&mut row.archive);
            row.clone()
        };
        self.bus.publish(Event::DownloadUpdated { download: updated });
    }

    fn set_phase(&self, id: DownloadId, phase: ArchivePhase) {
        self.set_archive(id, |a| match a {
            Some(s) => s.phase = phase,
            None => *a = Some(ArchiveStatus::new(phase, false)),
        });
    }

    /// The job for a row: its file, the passwords (`extra` first), and for an extraction where the files go.
    fn archive_job(&self, id: DownloadId, extract: bool, extra: Option<&str>) -> Option<ArchiveJob> {
        let (path, prefs) = {
            let state = self.lock_state();
            let row = state.model.downloads.iter().find(|d| d.id == id)?;
            (row.target_path.clone()?, state.model.download_prefs.archives.clone())
        };
        let mut passwords = self.archive_passwords();
        if let Some(p) = extra.filter(|p| !p.is_empty()) {
            passwords = archives::with_first(&passwords, p);
        }
        Some(ArchiveJob {
            dest: if extract {
                extract_dest(Path::new(&path), prefs.extract_into)
                    .to_string_lossy()
                    .into_owned()
            } else {
                String::new()
            },
            path,
            passwords,
            // The core moves the archive to the Trash itself, so that it can be restored.
            delete_after: false,
            max_bytes: (prefs.max_gb > 0).then(|| u64::from(prefs.max_gb) * 1_000_000_000),
            seven_zip: Some(prefs.seven_zip.trim().to_string()).filter(|s| !s.is_empty()),
        })
    }

    fn send_archive_job(&self, id: DownloadId, extract: bool, extra: Option<&str>) {
        let Some(job) = self.archive_job(id, extract, extra) else {
            self.set_phase(
                id,
                ArchivePhase::Failed {
                    message: "The file is not on disk".into(),
                },
            );
            return;
        };
        let Some(source) = self.current_download_source() else {
            return;
        };
        self.set_phase(
            id,
            if extract {
                ArchivePhase::Extracting {
                    done: 0,
                    total: None,
                    current: String::new(),
                }
            } else {
                ArchivePhase::Testing
            },
        );
        if let Err(e) = source.archive(id, job, extract) {
            self.set_phase(id, ArchivePhase::Failed { message: e.to_string() });
        }
    }

    /// Starts on a finished archive: test (then extract when `extract`), or extract straight away when testing is
    /// off. A split set waits for its last volume; the other rows of the set then point at the one doing the work.
    pub(super) fn start_archive_work(&self, id: DownloadId, extract: bool, test: bool) {
        let (row, rows) = {
            let state = self.lock_state();
            let Some(row) = state.model.downloads.iter().find(|d| d.id == id).cloned() else {
                return;
            };
            (row, state.model.downloads.clone())
        };
        if !is_archive(&row.filename) || row.status != DownloadStatus::Completed {
            return;
        }
        // A row of the same set that waited may have wanted extraction.
        let members = set_members(&row, &rows);
        let extract = extract
            || rows
                .iter()
                .filter(|r| members.contains(&r.id))
                .any(|r| r.archive.as_ref().is_some_and(|a| a.then_extract));
        if !extract && !test {
            return;
        }
        if let SetState::Waiting { missing } = set_state(&row, &rows) {
            self.set_archive(id, |a| {
                *a = Some(ArchiveStatus::new(ArchivePhase::WaitingForParts { missing }, extract))
            });
            return;
        }
        for member in members {
            self.set_archive(member, |a| {
                *a = Some(ArchiveStatus::new(ArchivePhase::PartOfSet { first: id }, false));
            });
        }
        self.set_archive(id, |a| *a = Some(ArchiveStatus::new(ArchivePhase::Testing, extract)));
        self.send_archive_job(id, !test, None);
    }

    /// Called when a download finished: tests or extracts it per Settings and its finish actions.
    pub(super) fn archive_after_finish(&self, id: DownloadId, extract: bool) {
        let test = self.lock_state().model.download_prefs.archives.test_after;
        self.start_archive_work(id, extract, test);
    }

    pub fn feed_archive_tested(&self, id: DownloadId, damaged: Vec<DamagedRange>) {
        let Some(status) = self.row_archive(id) else {
            return;
        };
        if damaged.is_empty() {
            if status.then_extract {
                self.send_archive_job(id, true, None);
            } else {
                self.set_phase(id, ArchivePhase::Good);
            }
            return;
        }
        let repair = self.lock_state().model.download_prefs.archives.repair;
        if repair && !status.repair_tried && self.can_repair(id) {
            self.start_repair(id, damaged);
        } else {
            self.log_archive(id, format!("The archive test found {} damaged entries", damaged.len()));
            self.set_phase(id, ArchivePhase::Damaged { entries: damaged });
        }
    }

    fn row_archive(&self, id: DownloadId) -> Option<ArchiveStatus> {
        self.lock_state()
            .model
            .downloads
            .iter()
            .find(|d| d.id == id)
            .and_then(|d| d.archive.clone())
    }

    fn can_repair(&self, id: DownloadId) -> bool {
        self.lock_state().model.downloads.iter().any(|d| {
            d.id == id
                && matches!(d.kind, DownloadKind::Http)
                && (d.url.starts_with("http://") || d.url.starts_with("https://"))
        })
    }

    /// Fetches the damaged entries' bytes again from the server, once per file.
    fn start_repair(&self, id: DownloadId, entries: Vec<DamagedRange>) {
        let Some(source) = self.current_download_source() else {
            return;
        };
        let Some(row) = self.lock_state().model.downloads.iter().find(|d| d.id == id).cloned() else {
            return;
        };
        let mut ranges: Vec<(u64, u64)> = entries.iter().map(|e| (e.start, e.end)).collect();
        ranges.sort();
        ranges.dedup();
        let mut spec = build_download_spec(&row, &source.default_download_dir(), true);
        self.prepare_download_spec(&mut spec);
        let validator = row.etag.clone().or_else(|| row.last_modified.clone());
        self.set_archive(id, |a| {
            if let Some(s) = a {
                s.phase = ArchivePhase::Repairing {
                    entries: entries.clone(),
                };
                s.repair_tried = true;
            }
        });
        let bytes: u64 = ranges.iter().map(|(s, e)| e - s).sum();
        self.log_archive(
            id,
            format!("Fetching {} damaged entries again ({bytes} bytes)", entries.len()),
        );
        if let Err(e) = source.repair_ranges(&row, spec, ranges, validator) {
            self.set_phase(id, ArchivePhase::Damaged { entries });
            self.log_archive(id, format!("The repair could not start: {e}"));
        }
    }

    pub fn feed_repaired(&self, id: DownloadId, bytes: u64) {
        self.log_archive(id, format!("Fetched {bytes} bytes again; testing the archive"));
        self.send_archive_job(id, false, None);
    }

    pub fn feed_repair_failed(&self, id: DownloadId, message: String) {
        let entries = match self.row_archive(id).map(|a| a.phase) {
            Some(ArchivePhase::Repairing { entries }) => entries,
            _ => Vec::new(),
        };
        self.log_archive(id, format!("The repair failed: {message}"));
        self.set_phase(id, ArchivePhase::Damaged { entries });
    }

    pub fn feed_extract_progress(&self, id: DownloadId, done: u64, total: Option<u64>, current: String) {
        self.set_phase(id, ArchivePhase::Extracting { done, total, current });
    }

    pub fn feed_extracted(&self, id: DownloadId, result: ExtractResult) {
        if let Some(p) = &result.password {
            let list = self.archive_passwords();
            if list.first() != Some(p) {
                let _ = self.save_archive_passwords(&archives::with_first(&list, p));
            }
        }
        let (name, delete, members) = {
            let state = self.lock_state();
            let row = state.model.downloads.iter().find(|d| d.id == id);
            (
                row.map(|r| r.filename.clone()).unwrap_or_default(),
                state.model.download_prefs.archives.delete_after,
                row.map(|r| set_members(r, &state.model.downloads)).unwrap_or_default(),
            )
        };
        if delete {
            for member in members.into_iter().chain([id]) {
                let path = self
                    .lock_state()
                    .model
                    .downloads
                    .iter()
                    .find(|d| d.id == member)
                    .and_then(|d| d.target_path.clone());
                if let Some(path) = path
                    && super::managing::move_to_trash(Path::new(&path)).is_ok()
                {
                    self.set_archive_file_gone(member);
                }
            }
        }
        let placed_first = result.placed.first().cloned();
        let skipped = result.skipped_links.len() as u32;
        if skipped > 0 {
            self.log_archive(
                id,
                format!("Left out {skipped} links: {}", result.skipped_links.join(", ")),
            );
        }
        self.set_phase(
            id,
            ArchivePhase::Extracted {
                placed: result.placed,
                files: result.files,
                skipped_links: skipped,
            },
        );
        self.download_toast(format!("Extracted {name}"), None, false);
        self.finish_remote_zip_row(id, true, placed_first, None);
    }

    fn set_archive_file_gone(&self, id: DownloadId) {
        let updated = {
            let mut state = self.lock_state();
            let Some(row) = state.model.downloads.iter_mut().find(|d| d.id == id) else {
                return;
            };
            row.file_exists = false;
            row.clone()
        };
        self.bus.publish(Event::DownloadUpdated { download: updated });
    }

    pub fn feed_archive_failed(&self, id: DownloadId, kind: String, message: String) {
        self.finish_remote_zip_row(id, false, None, Some(message.clone()));
        let was_extracting = self
            .row_archive(id)
            .is_some_and(|a| matches!(a.phase, ArchivePhase::Extracting { .. }) || a.then_extract);
        match kind.as_str() {
            "need_password" | "wrong_password" => self.set_archive(id, |a| {
                *a = Some(ArchiveStatus::new(
                    ArchivePhase::NeedPassword {
                        wrong: kind == "wrong_password",
                    },
                    was_extracting,
                ));
            }),
            "missing_volume" => self.set_phase(id, ArchivePhase::WaitingForParts { missing: message }),
            "cancelled" => self.set_archive(id, |a| *a = None),
            _ => {
                self.log_archive(id, message.clone());
                self.set_phase(id, ArchivePhase::Failed { message });
            }
        }
    }

    fn log_archive(&self, id: DownloadId, message: String) {
        self.log_row(id, DownloadLogLevel::Info, message);
    }

    pub(super) fn handle_archive_command(&self, command: Command) -> CommandResult {
        match command {
            Command::DownloadArchiveTest { download_id } => {
                self.start_archive_work(download_id, false, true);
                Ok(())
            }
            Command::DownloadArchiveExtract { download_id } => {
                self.start_archive_work(download_id, true, false);
                Ok(())
            }
            Command::DownloadArchiveCancel { download_id } => {
                if let Some(source) = self.current_download_source() {
                    source.cancel_archive(download_id)?;
                }
                self.set_archive(download_id, |a| *a = None);
                Ok(())
            }
            Command::DownloadArchiveRepair { download_id } => {
                let entries = match self.row_archive(download_id).map(|a| a.phase) {
                    Some(ArchivePhase::Damaged { entries }) if !entries.is_empty() => entries,
                    _ => return Err(CommandError::Failed("Nothing to repair: test the archive first".into())),
                };
                if !self.can_repair(download_id) {
                    return Err(CommandError::Failed(
                        "Only files from a web address can be repaired".into(),
                    ));
                }
                self.start_repair(download_id, entries);
                Ok(())
            }
            Command::DownloadArchiveAskPassword { download_id } => {
                self.request_view(crate::events::ViewRequest::OpenArchivePassword { download_id });
                Ok(())
            }
            Command::DownloadArchiveDismiss { download_id } => {
                self.set_archive(download_id, |a| *a = None);
                Ok(())
            }
            Command::DownloadArchivePassword {
                download_id,
                password,
                remember,
            } => {
                // Without a place to keep it, the password still opens this archive.
                if remember
                    && let Err(error) =
                        self.save_archive_passwords(&archives::with_first(&self.archive_passwords(), &password))
                {
                    self.show_toast_with_description(
                        "The password can't be remembered".into(),
                        Some(match error {
                            CommandError::Failed(reason) => reason,
                            other => other.to_string(),
                        }),
                        None,
                        None,
                    );
                }
                let extract = self.row_archive(download_id).is_some_and(|a| a.then_extract);
                self.set_archive(download_id, |a| {
                    let s = a.get_or_insert_with(|| ArchiveStatus::new(ArchivePhase::Testing, extract));
                    s.then_extract = extract;
                });
                self.send_archive_job(download_id, extract, Some(&password));
                Ok(())
            }
            Command::DownloadArchiveAddPassword { password } => {
                if password.is_empty() || password.contains('\n') {
                    return Err(CommandError::InvalidArgument {
                        command: "download.archive.add_password".into(),
                        message: "a password is one line of text".into(),
                    });
                }
                self.save_archive_passwords(&archives::with_first(&self.archive_passwords(), &password))
            }
            Command::DownloadArchiveForgetPasswords => self.save_archive_passwords(&[]),
            Command::DownloadPrefsSetArchives { prefs } => {
                let (all, path) = {
                    let mut state = self.lock_state();
                    state.model.download_prefs.archives = *prefs;
                    (state.model.download_prefs.clone(), state.download_prefs_path.clone())
                };
                if let Some(path) = path {
                    download_prefs::save_download_prefs(&path, &all)
                        .map_err(|e| CommandError::Failed(format!("Could not save the download settings: {e}")))?;
                }
                self.bus.publish(Event::DownloadPrefsChanged { prefs: all });
                Ok(())
            }
            other => self.handle_grabber_command(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::with_slashes;
    use super::*;
    use crate::BrowserCore;
    use crate::download_prefs::SecretStore;
    use crate::download_source::DownloadSource;
    use crate::model::Download;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use zendia_download_protocol::DownloadSpec;

    type Repair = (DownloadId, Vec<(u64, u64)>, Option<String>);

    #[derive(Default)]
    struct Fake {
        jobs: Mutex<Vec<(DownloadId, ArchiveJob, bool)>>,
        repairs: Mutex<Vec<Repair>>,
    }

    impl DownloadSource for Fake {
        fn default_download_dir(&self) -> PathBuf {
            PathBuf::from("/dl")
        }
        fn start(&self, _: &crate::model::Download, _: DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn pause(&self, _: &crate::model::Download) -> CommandResult {
            Ok(())
        }
        fn resume(&self, _: &crate::model::Download, _: DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn retry(&self, _: &crate::model::Download, _: DownloadSpec) -> CommandResult {
            Ok(())
        }
        fn cancel(&self, _: &crate::model::Download) -> CommandResult {
            Ok(())
        }
        fn remove(&self, _: &crate::model::Download, _: bool) -> CommandResult {
            Ok(())
        }
        fn archive(&self, id: DownloadId, job: ArchiveJob, extract: bool) -> CommandResult {
            self.jobs.lock().unwrap().push((id, job, extract));
            Ok(())
        }
        fn repair_ranges(
            &self,
            d: &crate::model::Download,
            _: DownloadSpec,
            ranges: Vec<(u64, u64)>,
            validator: Option<String>,
        ) -> CommandResult {
            self.repairs.lock().unwrap().push((d.id, ranges, validator));
            Ok(())
        }
    }

    fn setup(rows: &[(u64, &str, DownloadStatus)]) -> (StubBackend, Arc<Fake>, PathBuf) {
        let core = StubBackend::new();
        let fake = Arc::new(Fake::default());
        core.attach_download_source(fake.clone() as Arc<dyn DownloadSource>);
        let secrets = std::env::temp_dir().join(format!(
            "zendia-archive-secrets-{}-{}",
            std::process::id(),
            rows.first().map(|r| r.0).unwrap_or(0)
        ));
        let _ = std::fs::remove_file(&secrets);
        core.set_secret_store(Arc::new(crate::secrets::FileSecretStore::new(secrets.clone())));
        {
            let mut state = core.lock_state();
            state.model.downloads.clear();
            for &(id, name, ref status) in rows {
                state.model.downloads.push(Download {
                    id: DownloadId(id),
                    filename: name.into(),
                    url: format!("https://files.example/{name}"),
                    status: status.clone(),
                    target_folder: Some("/dl".into()),
                    target_path: Some(format!("/dl/{name}")),
                    etag: Some("\"v1\"".into()),
                    ..Download::default()
                });
            }
        }
        (core, fake, secrets)
    }

    fn finish(core: &StubBackend, id: u64, name: &str) {
        core.feed_engine_finished(DownloadId(id), format!("/dl/{name}"), name.into(), 1000, None);
    }

    fn phase(core: &StubBackend, id: u64) -> Option<ArchivePhase> {
        core.model()
            .downloads
            .into_iter()
            .find(|d| d.id == DownloadId(id))
            .and_then(|d| d.archive)
            .map(|a| a.phase)
    }

    #[test]
    fn a_finished_archive_is_tested_then_extracted_on_request() {
        let (core, fake, secrets) = setup(&[(1, "pack.zip", DownloadStatus::InProgress)]);
        finish(&core, 1, "pack.zip");
        assert_eq!(phase(&core, 1), Some(ArchivePhase::Testing));
        {
            let jobs = fake.jobs.lock().unwrap();
            assert_eq!(
                (jobs[0].0, jobs[0].1.path.as_str(), jobs[0].2),
                (DownloadId(1), "/dl/pack.zip", false)
            );
        }
        core.feed_archive_tested(DownloadId(1), Vec::new());
        assert_eq!(phase(&core, 1), Some(ArchivePhase::Good));

        core.invoke(Command::DownloadArchiveExtract {
            download_id: DownloadId(1),
        })
        .unwrap();
        let (_, job, extract) = fake.jobs.lock().unwrap().last().cloned().unwrap();
        assert!(extract);
        assert_eq!(with_slashes(&job.dest), "/dl/pack");
        core.feed_extracted(
            DownloadId(1),
            ExtractResult {
                files: 3,
                placed: vec!["/dl/pack".into()],
                ..ExtractResult::default()
            },
        );
        assert!(matches!(
            phase(&core, 1),
            Some(ArchivePhase::Extracted { files: 3, .. })
        ));
        let _ = std::fs::remove_file(secrets);
    }

    #[test]
    fn a_damaged_zip_is_repaired_once_then_reported() {
        let (core, fake, secrets) = setup(&[(2, "big.zip", DownloadStatus::InProgress)]);
        finish(&core, 2, "big.zip");
        let damaged = vec![DamagedRange {
            name: "b.bin".into(),
            reason: "CRC mismatch".into(),
            start: 100,
            end: 900,
        }];
        core.feed_archive_tested(DownloadId(2), damaged.clone());
        assert!(matches!(phase(&core, 2), Some(ArchivePhase::Repairing { .. })));
        assert_eq!(
            fake.repairs.lock().unwrap()[0],
            (DownloadId(2), vec![(100, 900)], Some("\"v1\"".into()))
        );
        core.feed_repaired(DownloadId(2), 800);
        assert_eq!(phase(&core, 2), Some(ArchivePhase::Testing));
        core.feed_archive_tested(DownloadId(2), damaged.clone());
        assert_eq!(phase(&core, 2), Some(ArchivePhase::Damaged { entries: damaged }));
        assert_eq!(fake.repairs.lock().unwrap().len(), 1, "one repair per file");
        let _ = std::fs::remove_file(secrets);
    }

    #[test]
    fn a_password_that_cannot_be_kept_still_opens_the_archive() {
        let core = StubBackend::new();
        let fake = Arc::new(Fake::default());
        core.attach_download_source(fake.clone() as Arc<dyn DownloadSource>);
        core.lock_state().model.downloads.push(Download {
            id: DownloadId(4),
            filename: "locked.7z".into(),
            target_path: Some("/dl/locked.7z".into()),
            status: DownloadStatus::Completed,
            file_exists: true,
            ..Download::default()
        });
        assert!(core.secrets().is_none());
        core.invoke(Command::DownloadArchivePassword {
            download_id: DownloadId(4),
            password: "s3cret".into(),
            remember: true,
        })
        .unwrap();
        assert_eq!(fake.jobs.lock().unwrap()[0].1.passwords, ["s3cret"]);
    }

    #[test]
    fn a_password_from_the_sheet_is_tried_first_and_remembered() {
        let (core, fake, secrets) = setup(&[(3, "locked.7z", DownloadStatus::Completed)]);
        core.invoke(Command::DownloadArchiveAddPassword { password: "old".into() })
            .unwrap();
        core.invoke(Command::DownloadArchiveExtract {
            download_id: DownloadId(3),
        })
        .unwrap();
        assert_eq!(fake.jobs.lock().unwrap()[0].1.passwords, ["old"]);
        core.feed_archive_failed(DownloadId(3), "wrong_password".into(), "no".into());
        assert_eq!(phase(&core, 3), Some(ArchivePhase::NeedPassword { wrong: true }));
        core.invoke(Command::DownloadArchivePassword {
            download_id: DownloadId(3),
            password: "s3cret".into(),
            remember: true,
        })
        .unwrap();
        let (_, job, extract) = fake.jobs.lock().unwrap().last().cloned().unwrap();
        assert!(extract, "it was extracting, so it extracts again");
        assert_eq!(job.passwords, ["s3cret", "old"]);
        assert_eq!(core.model().download_network.archive_passwords, 2);
        let store = crate::secrets::FileSecretStore::new(secrets.clone());
        assert_eq!(store.get(PASSWORDS_SECRET).as_deref(), Some("s3cret\nold"));
        core.feed_extracted(
            DownloadId(3),
            ExtractResult {
                password: Some("old".into()),
                ..ExtractResult::default()
            },
        );
        assert_eq!(
            store.get(PASSWORDS_SECRET).as_deref(),
            Some("old\ns3cret"),
            "what worked goes first"
        );
        let _ = std::fs::remove_file(secrets);
    }

    #[test]
    fn a_split_set_waits_for_its_last_part() {
        let (core, fake, secrets) = setup(&[
            (4, "m.part1.rar", DownloadStatus::InProgress),
            (5, "m.part2.rar", DownloadStatus::InProgress),
        ]);
        finish(&core, 4, "m.part1.rar");
        assert_eq!(
            phase(&core, 4),
            Some(ArchivePhase::WaitingForParts {
                missing: "m.part2.rar".into()
            })
        );
        assert!(fake.jobs.lock().unwrap().is_empty());
        finish(&core, 5, "m.part2.rar");
        assert_eq!(phase(&core, 5), Some(ArchivePhase::Testing));
        assert_eq!(phase(&core, 4), Some(ArchivePhase::PartOfSet { first: DownloadId(5) }));
        assert_eq!(fake.jobs.lock().unwrap()[0].1.path, "/dl/m.part2.rar");
        let _ = std::fs::remove_file(secrets);
    }
}
