// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Reading yt-dlp's output line by line: progress as JSON through `--progress-template`, and the final path through
//! `--print after_move:`.

use serde::Deserialize;

/// The marker before progress lines.
pub const PROGRESS_MARK: &str = "[zdl-progress]";
/// The marker before the final path.
pub const FILE_MARK: &str = "[zdl-file]";

/// The arguments that make yt-dlp report this way.
pub fn reporting_args() -> Vec<String> {
    vec![
        "--newline".into(),
        "--progress".into(),
        "--progress-template".into(),
        format!("download:{PROGRESS_MARK}%(progress)j"),
        "--print".into(),
        format!("after_move:{FILE_MARK}%(filepath)s"),
    ]
}

/// A progress report.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ProgressLine {
    pub status: Option<String>,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub total_bytes_estimate: Option<f64>,
    pub speed: Option<f64>,
    pub eta: Option<f64>,
    pub fragment_index: Option<u64>,
    pub fragment_count: Option<u64>,
    pub filename: Option<String>,
}

impl ProgressLine {
    pub fn total(&self) -> Option<u64> {
        self.total_bytes.or(self.total_bytes_estimate.map(|t| t as u64))
    }
}

/// What a line of yt-dlp's output is.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Progress(ProgressLine),
    File(String),
    Warning(String),
    Error(String),
    Other(String),
}

/// Reads one line.
pub fn read_line(line: &str) -> Line {
    let line = line.trim_end_matches(['\r', '\n']);
    if let Some(json) = line.strip_prefix(PROGRESS_MARK) {
        return match serde_json::from_str(json) {
            Ok(p) => Line::Progress(p),
            Err(_) => Line::Other(line.to_string()),
        };
    }
    if let Some(path) = line.strip_prefix(FILE_MARK) {
        return Line::File(path.to_string());
    }
    if let Some(w) = line.strip_prefix("WARNING: ") {
        return Line::Warning(w.to_string());
    }
    if let Some(e) = line.strip_prefix("ERROR: ") {
        return Line::Error(e.to_string());
    }
    Line::Other(line.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_told_apart() {
        let p = read_line(
            r#"[zdl-progress]{"status":"downloading","downloaded_bytes":1024,"total_bytes":null,"total_bytes_estimate":4096.5,"speed":512.0,"eta":6,"fragment_index":3,"fragment_count":10}"#,
        );
        let Line::Progress(p) = p else { panic!() };
        assert_eq!(
            (p.downloaded_bytes, p.total(), p.fragment_index),
            (Some(1024), Some(4096), Some(3))
        );
        assert_eq!(
            read_line("[zdl-file]/dl/A talk [abc].mp4"),
            Line::File("/dl/A talk [abc].mp4".into())
        );
        assert!(matches!(
            read_line("ERROR: [youtube] abc: Video unavailable"),
            Line::Error(_)
        ));
        assert!(matches!(read_line("WARNING: nothing"), Line::Warning(_)));
        assert!(reporting_args().iter().any(|a| a.contains("%(progress)j")));
    }
}
