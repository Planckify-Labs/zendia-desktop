// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The browser's cookies for one run of yt-dlp: written to a private Netscape cookie file in the run's own folder
//! and removed when the run ends.

use std::io::Write;
use std::path::{Path, PathBuf};

/// One cookie.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cookie {
    pub domain: String,
    pub path: String,
    pub secure: bool,
    /// Seconds since 1970; 0 for a session cookie.
    pub expires: u64,
    pub name: String,
    pub value: String,
    /// Set for cookies that also go to subdomains (a domain starting with `.`).
    pub include_subdomains: bool,
}

/// The Netscape cookie file text for `cookies` (tabs and line breaks in values are dropped).
pub fn netscape_text(cookies: &[Cookie]) -> String {
    let clean = |s: &str| {
        s.chars()
            .filter(|c| *c != '\t' && *c != '\n' && *c != '\r')
            .collect::<String>()
    };
    let mut out =
        String::from("# Netscape HTTP Cookie File\n# Written by Zendia for one download; removed after it.\n\n");
    for c in cookies {
        let domain = if c.include_subdomains && !c.domain.starts_with('.') {
            format!(".{}", c.domain)
        } else {
            c.domain.clone()
        };
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            clean(&domain),
            if c.include_subdomains { "TRUE" } else { "FALSE" },
            clean(if c.path.is_empty() { "/" } else { &c.path }),
            if c.secure { "TRUE" } else { "FALSE" },
            c.expires,
            clean(&c.name),
            clean(&c.value)
        ));
    }
    out
}

/// A cookie file that is removed when dropped.
pub struct CookieFile {
    path: PathBuf,
}

impl CookieFile {
    /// Writes `cookies` to `cookies.txt` in `dir`, readable only by this user.
    pub fn write(dir: &Path, cookies: &[Cookie]) -> std::io::Result<Self> {
        let path = dir.join("cookies.txt");
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&path)?;
        f.write_all(netscape_text(cookies).as_bytes())?;
        f.sync_all()?;
        Ok(Self { path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for CookieFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_private_and_goes_away() {
        let dir = std::env::temp_dir().join(format!("zendia-cookie-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cookies = vec![Cookie {
            domain: "example.com".into(),
            path: "/".into(),
            secure: true,
            expires: 1_900_000_000,
            name: "SID".into(),
            value: "a\tb".into(),
            include_subdomains: true,
        }];
        let path = {
            let f = CookieFile::write(&dir, &cookies).unwrap();
            let text = std::fs::read_to_string(f.path()).unwrap();
            assert!(
                text.contains(".example.com\tTRUE\t/\tTRUE\t1900000000\tSID\tab\n"),
                "{text}"
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(std::fs::metadata(f.path()).unwrap().permissions().mode() & 0o777, 0o600);
            }
            f.path().to_path_buf()
        };
        assert!(!path.exists(), "removed when the run ends");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
