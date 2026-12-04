// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Names of split archives: which files belong to one set, which one is the first, and which numbers are missing.
//! Pure string work, shared by the link grabber (to group a package) and the extractor (to find the first volume).
//!
//! Recognised sets:
//! - `name.part1.rar`, `name.part02.rar`, … (RAR 3 and later)
//! - `name.rar`, `name.r00`, `name.r01`, … (old RAR; the `.rar` file comes first)
//! - `name.7z.001`, `name.zip.001`, `name.tar.001`, … and plain `name.001` (cut into pieces)
//! - `name.zip`, `name.z01`, `name.z02`, … (spanned ZIP; the `.zip` file comes last)

/// The way a set is numbered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VolumeScheme {
    /// `name.partN.rar`
    RarParts,
    /// `name.rar` then `name.r00`, `name.r01`, …
    RarOld,
    /// `name.ext.001`, `name.ext.002`, …
    Numbered,
    /// `name.z01`, `name.z02`, … then `name.zip`
    ZipSpanned,
}

/// One file's place in a set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    /// What every member of the set shares, lowercased, for grouping (`movie` for `Movie.part01.rar`).
    pub key: String,
    /// The set's name as written in this file (`Movie`), for showing.
    pub stem: String,
    pub scheme: VolumeScheme,
    /// The order in the set, starting at 0 for the volume that opens it.
    pub index: u32,
    /// The width of the number in the name (`part01` is 2), to build the other names.
    pub width: usize,
    /// The extension before the number for numbered sets (`7z` for `x.7z.001`), empty otherwise.
    pub inner_ext: String,
}

impl Volume {
    /// The file name of the volume at `index` in this set.
    pub fn name_at(&self, index: u32) -> String {
        match self.scheme {
            VolumeScheme::RarParts => format!("{}.part{:0w$}.rar", self.stem, index + 1, w = self.width),
            VolumeScheme::RarOld => {
                if index == 0 {
                    format!("{}.rar", self.stem)
                } else {
                    format!("{}.r{:0w$}", self.stem, index - 1, w = self.width)
                }
            }
            VolumeScheme::Numbered => {
                if self.inner_ext.is_empty() {
                    format!("{}.{:0w$}", self.stem, index + 1, w = self.width)
                } else {
                    format!("{}.{}.{:0w$}", self.stem, self.inner_ext, index + 1, w = self.width)
                }
            }
            // Spanned ZIP opens with the `.zip` file, which holds the central directory; the `.zNN` pieces follow.
            VolumeScheme::ZipSpanned => {
                if index == 0 {
                    format!("{}.zip", self.stem)
                } else {
                    format!("{}.z{:0w$}", self.stem, index, w = self.width)
                }
            }
        }
    }

    /// The name of the volume an extractor opens.
    pub fn first_name(&self) -> String {
        self.name_at(0)
    }
}

fn digits(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 5 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// Where `name` (a file name, not a path) sits in a split set, or `None` for a file on its own.
///
/// A lone `name.rar` or `name.zip` is reported as volume 0 of a possible old-style set only when `siblings` holds a
/// following volume; pass the other names in the same folder or package.
pub fn volume_of(name: &str, siblings: &[&str]) -> Option<Volume> {
    let lower = name.to_ascii_lowercase();
    let make = |stem: &str, scheme, index, width, inner_ext: &str| Volume {
        key: format!("{}#{:?}", stem.to_ascii_lowercase(), scheme),
        stem: stem.to_string(),
        scheme,
        index,
        width,
        inner_ext: inner_ext.to_string(),
    };

    // name.partN.rar
    if let Some(base) = lower.strip_suffix(".rar")
        && let Some(pos) = base.rfind(".part")
        && let Some(n) = digits(&base[pos + 5..])
        && n >= 1
    {
        let width = base.len() - pos - 5;
        return Some(make(&name[..pos], VolumeScheme::RarParts, n - 1, width, ""));
    }

    let (base, ext) = lower.rsplit_once('.')?;
    let stem_of = |len: usize| &name[..len];

    // name.r00 (old RAR, after name.rar)
    if ext.len() == 3
        && ext.starts_with('r')
        && let Some(n) = digits(&ext[1..])
    {
        return Some(make(stem_of(base.len()), VolumeScheme::RarOld, n + 1, 2, ""));
    }
    // name.z01 (spanned ZIP, before name.zip)
    if ext.len() == 3
        && ext.starts_with('z')
        && let Some(n) = digits(&ext[1..])
        && n >= 1
    {
        return Some(make(stem_of(base.len()), VolumeScheme::ZipSpanned, n, 2, ""));
    }
    // name.ext.001 or name.001
    if ext.len() >= 3
        && let Some(n) = digits(ext)
        && n >= 1
    {
        let width = ext.len();
        return Some(match base.rsplit_once('.') {
            Some((inner_base, inner)) if !inner.is_empty() && inner.len() <= 4 && digits(inner).is_none() => make(
                stem_of(inner_base.len()),
                VolumeScheme::Numbered,
                n - 1,
                width,
                &name[inner_base.len() + 1..base.len()],
            ),
            _ => make(stem_of(base.len()), VolumeScheme::Numbered, n - 1, width, ""),
        });
    }
    // name.rar or name.zip opening an old-style set
    let has_sibling = |prefix: char| {
        siblings.iter().any(|s| {
            let s = s.to_ascii_lowercase();
            s.len() == base.len() + 4
                && s.starts_with(base)
                && s.as_bytes()[base.len()] == b'.'
                && s[base.len() + 1..].starts_with(prefix)
                && digits(&s[base.len() + 2..]).is_some()
        })
    };
    if ext == "rar" && has_sibling('r') {
        return Some(make(stem_of(base.len()), VolumeScheme::RarOld, 0, 2, ""));
    }
    if ext == "zip" && has_sibling('z') {
        return Some(make(stem_of(base.len()), VolumeScheme::ZipSpanned, 0, 2, ""));
    }
    None
}

/// The indexes missing from a set, given the indexes present, up to the highest present.
pub fn missing_volumes(present: &[u32]) -> Vec<u32> {
    let Some(&max) = present.iter().max() else {
        return Vec::new();
    };
    (0..=max).filter(|i| !present.contains(i)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rar_parts_keep_their_width_and_find_the_first() {
        let v = volume_of("Movie.Name.part03.rar", &[]).unwrap();
        assert_eq!((v.scheme, v.index, v.width), (VolumeScheme::RarParts, 2, 2));
        assert_eq!(v.first_name(), "Movie.Name.part01.rar");
        assert_eq!(v.key, volume_of("movie.name.PART1.rar", &[]).unwrap().key);
    }

    #[test]
    fn old_rar_and_spanned_zip_need_a_sibling_for_the_opening_file() {
        assert_eq!(volume_of("a.rar", &[]), None);
        let first = volume_of("a.rar", &["a.r00"]).unwrap();
        assert_eq!((first.scheme, first.index), (VolumeScheme::RarOld, 0));
        let r01 = volume_of("a.r01", &[]).unwrap();
        assert_eq!((r01.index, r01.first_name()), (2, "a.rar".to_string()));
        assert_eq!(r01.name_at(1), "a.r00");
        let z = volume_of("b.z02", &[]).unwrap();
        assert_eq!(
            (z.scheme, z.index, z.first_name()),
            (VolumeScheme::ZipSpanned, 2, "b.zip".to_string())
        );
        assert_eq!(volume_of("b.zip", &["B.Z01"]).unwrap().index, 0);
    }

    #[test]
    fn numbered_pieces_keep_the_inner_extension() {
        let v = volume_of("Backup.7z.004", &[]).unwrap();
        assert_eq!(
            (v.scheme, v.index, v.inner_ext.as_str()),
            (VolumeScheme::Numbered, 3, "7z")
        );
        assert_eq!(v.first_name(), "Backup.7z.001");
        let plain = volume_of("disk.001", &[]).unwrap();
        assert_eq!(plain.first_name(), "disk.001");
        // A version number is not a volume number.
        assert_eq!(volume_of("tool-1.2.10", &[]), None);
        assert_eq!(volume_of("photo.jpg", &[]), None);
    }

    #[test]
    fn missing_volumes_are_the_gaps() {
        assert_eq!(missing_volumes(&[0, 1, 3, 5]), vec![2, 4]);
        assert!(missing_volumes(&[]).is_empty());
    }
}
