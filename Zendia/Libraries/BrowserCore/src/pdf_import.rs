/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Reads the PDF that the engine writes of a page, so that its pages go into the printed document as they are: text
//! with its fonts, shapes and pictures. Only what Skia writes is read, and what pdf.js does (see [`crate::pdf_tab`]):
//! one table of the objects, which may be a stream and have objects in streams, and objects that say their length.
//! Anything else is an error, and the sheets print as pictures.

use crate::radicals::ideograph_of_radical;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::{Read, Write};
use std::ops::Range;

/// How deep dictionaries and arrays may nest.
pub(crate) const MOST_NESTING: usize = 64;

#[derive(Debug)]
pub struct PdfDocument {
    objects: PdfObjects,
    pages: Vec<PdfPage>,
}

/// The objects of a document. The ones that were in streams are in `bytes` as well, after the document's own.
#[derive(Debug)]
pub(crate) struct PdfObjects {
    pub(crate) bytes: Vec<u8>,
    objects: HashMap<u32, Object>,
    /// The dictionary that names the document's catalog.
    pub(crate) trailer: Range<usize>,
}

/// An object's value, and the bytes of its stream when it has one.
#[derive(Clone, Debug)]
pub(crate) struct Object {
    pub(crate) value: Range<usize>,
    pub(crate) stream: Option<Range<usize>>,
}

/// A page: its size in points, its resources (a dictionary or a reference) and the object its contents are in.
#[derive(Clone, Debug)]
struct PdfPage {
    width: f64,
    height: f64,
    resources: Range<usize>,
    contents: u32,
}

/// The objects that pages of the document become in another one: forms, then everything they use.
pub struct ImportedPages {
    /// The bodies of the objects, numbered on from the first number that was asked for.
    pub objects: Vec<Vec<u8>>,
    /// The size of each page.
    pub sizes: Vec<(f64, f64)>,
    /// What the pages need the document's catalog to say.
    pub catalog: Vec<u8>,
}

impl PdfObjects {
    pub(crate) fn read(bytes: Vec<u8>) -> Option<Self> {
        let start = rfind(&bytes, b"startxref")?;
        let table = Reader::at(&bytes, start + b"startxref".len()).unsigned()?;
        let mut objects = Self {
            bytes,
            objects: HashMap::new(),
            trailer: 0..0,
        };
        if Reader::at(&objects.bytes, table).keyword(b"xref").is_some() {
            objects.read_table(table)?;
        } else {
            objects.read_table_stream(table)?;
        }
        Some(objects)
    }

    fn read_table(&mut self, table: usize) -> Option<()> {
        let bytes = &self.bytes;
        let mut reader = Reader::at(bytes, table);
        reader.keyword(b"xref")?;
        let first = u32::try_from(reader.unsigned()?).ok()?;
        let count = u32::try_from(reader.unsigned()?).ok()?;
        let mut offsets = Vec::new();
        for number in first..first.checked_add(count)? {
            let offset = reader.unsigned()?;
            reader.unsigned()?;
            reader.skip_space();
            let kind = *bytes.get(reader.at)?;
            reader.at += 1;
            if kind == b'n' {
                offsets.push((number, offset));
            }
        }
        let trailer = rfind(bytes, b"trailer")?;
        self.trailer = Reader::at(bytes, trailer + b"trailer".len()).value(0)?;
        for (number, offset) in offsets {
            let (found, object) = self.object_at(offset)?;
            if found != number {
                return None;
            }
            self.objects.insert(number, object);
        }
        Some(())
    }

    /// Reads the table of a document that has it in a stream, and the objects that are in streams.
    fn read_table_stream(&mut self, table: usize) -> Option<()> {
        let (_, table) = self.object_at(table)?;
        self.trailer = table.value.clone();
        let number = |objects: &Self, range: &Range<usize>| Reader::at(&objects.bytes, range.start).unsigned();
        let numbers = |objects: &Self, key: &[u8]| -> Option<Vec<usize>> {
            items(&objects.bytes, &entry(&objects.bytes, &table.value, key)?)?
                .iter()
                .map(|item| number(objects, item))
                .collect()
        };
        let widths = numbers(self, b"W")?;
        let &[kind_width, second_width, third_width] = &widths[..] else {
            return None;
        };
        if widths.iter().any(|width| *width > 8) {
            return None;
        }
        let sections = match numbers(self, b"Index") {
            Some(sections) => sections,
            None => vec![0, number(self, &entry(&self.bytes, &table.value, b"Size")?)?],
        };
        let rows = self.unpacked(&table)?;
        let mut fields = rows.iter();
        let mut field = |width: usize| -> Option<usize> {
            (0..width).try_fold(0, |value, _| Some(value << 8 | usize::from(*fields.next()?)))
        };
        let mut in_streams: HashMap<u32, u32> = HashMap::new();
        for section in sections.as_chunks::<2>().0 {
            for number in section[0]..section[0].checked_add(section[1])? {
                let kind = if kind_width == 0 { 1 } else { field(kind_width)? };
                let (second, _) = (field(second_width)?, field(third_width)?);
                let number = u32::try_from(number).ok()?;
                match kind {
                    1 => {
                        let (found, object) = self.object_at(second)?;
                        if found != number {
                            return None;
                        }
                        self.objects.insert(number, object);
                    }
                    2 => {
                        in_streams.insert(number, u32::try_from(second).ok()?);
                    }
                    _ => {}
                }
            }
        }
        for stream in in_streams.values().copied().collect::<BTreeSet<u32>>() {
            let object = self.objects.get(&stream)?.clone();
            let count = number(self, &entry(&self.bytes, &object.value, b"N")?)?;
            let first = number(self, &entry(&self.bytes, &object.value, b"First")?)?;
            let inside = self.unpacked(&object)?;
            // NB: What ends an object must not run on into the next stream's.
            self.bytes.push(b'\n');
            let start = self.bytes.len();
            self.bytes.extend_from_slice(&inside);
            self.bytes.push(b'\n');
            let mut head = Reader::at(&self.bytes, start);
            for _ in 0..count {
                let number = u32::try_from(head.unsigned()?).ok()?;
                let offset = head.unsigned()?;
                if in_streams.get(&number) == Some(&stream) {
                    let value = Reader::at(&self.bytes, start.checked_add(first)?.checked_add(offset)?).value(0)?;
                    self.objects.insert(number, Object { value, stream: None });
                }
            }
        }
        Some(())
    }

    /// The object that is written at `offset`, and its number.
    fn object_at(&self, offset: usize) -> Option<(u32, Object)> {
        let bytes = &self.bytes;
        let mut reader = Reader::at(bytes, offset);
        let number = u32::try_from(reader.unsigned()?).ok()?;
        reader.unsigned()?;
        reader.keyword(b"obj")?;
        let value = reader.value(0)?;
        let stream = if reader.keyword(b"stream").is_some() {
            if bytes.get(reader.at) == Some(&b'\r') {
                reader.at += 1;
            }
            if bytes.get(reader.at) == Some(&b'\n') {
                reader.at += 1;
            }
            let length = Reader::at(bytes, entry(bytes, &value, b"Length")?.start).unsigned()?;
            let end = reader.at.checked_add(length).filter(|end| *end <= bytes.len())?;
            Some(reader.at..end)
        } else {
            None
        };
        Some((number, Object { value, stream }))
    }

    pub(crate) fn get(&self, number: u32) -> Option<&Object> {
        self.objects.get(&number)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (u32, &Object)> {
        self.objects.iter().map(|(number, object)| (*number, object))
    }

    /// The value at `range`, or the one of the object it refers to.
    pub(crate) fn value_of(&self, range: &Range<usize>) -> Option<Range<usize>> {
        match reference(&self.bytes, range) {
            Some(number) => Some(self.objects.get(&number)?.value.clone()),
            None => Some(range.clone()),
        }
    }

    /// The value of `key` in the dictionary at `dictionary`, followed when it is a reference.
    pub(crate) fn entry_of(&self, dictionary: &Range<usize>, key: &[u8]) -> Option<Range<usize>> {
        self.value_of(&entry(&self.bytes, dictionary, key)?)
    }

    /// The dictionary the document's pages hang from.
    pub(crate) fn root_of_pages(&self) -> Option<Range<usize>> {
        let catalog = self.entry_of(&self.trailer, b"Root")?;
        entry(&self.bytes, &catalog, b"Pages")
    }

    /// What a stream holds, unless it is packed in a way that only pictures are.
    pub(crate) fn unpacked(&self, object: &Object) -> Option<Vec<u8>> {
        let filters = match self.entry_of(&object.value, b"Filter") {
            None => Vec::new(),
            Some(filter) if self.bytes[filter.start] == b'[' => items(&self.bytes, &filter)?,
            Some(filter) => vec![filter],
        };
        // NB: Only pictures and tables are predicted before they are packed, and here neither is.
        if let Some(parameters) = self.entry_of(&object.value, b"DecodeParms")
            && self.bytes[parameters]
                .windows(b"/Predictor".len())
                .any(|part| part == b"/Predictor")
        {
            return None;
        }
        let mut unpacked = self.bytes[object.stream.clone()?].to_vec();
        for filter in filters {
            unpacked = match &self.bytes[self.value_of(&filter)?] {
                b"/FlateDecode" | b"/Fl" => inflated(&unpacked)?,
                b"/LZWDecode" | b"/LZW" => weezl::decode::Decoder::with_tiff_size_switch(weezl::BitOrder::Msb, 8)
                    .decode(&unpacked)
                    .ok()?,
                b"/ASCIIHexDecode" | b"/AHx" => from_hex(&unpacked)?,
                b"/ASCII85Decode" | b"/A85" => from_ascii85(&unpacked)?,
                b"/RunLengthDecode" | b"/RL" => from_run_lengths(&unpacked)?,
                b"null" => unpacked,
                _ => return None,
            };
        }
        Some(unpacked)
    }
}

/// What was packed, as far as it goes: one that ends early shows what it has, as in every viewer.
fn inflated(packed: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let result = flate2::read::ZlibDecoder::new(packed).read_to_end(&mut out);
    (result.is_ok() || !out.is_empty()).then_some(out)
}

fn from_hex(text: &[u8]) -> Option<Vec<u8>> {
    let mut digits = Vec::new();
    for byte in text.iter().take_while(|byte| **byte != b'>') {
        if !byte.is_ascii_whitespace() && *byte != 0 {
            digits.push(char::from(*byte).to_digit(16)? as u8);
        }
    }
    Some(
        digits
            .chunks(2)
            .map(|pair| pair[0] << 4 | pair.get(1).copied().unwrap_or(0))
            .collect(),
    )
}

fn from_ascii85(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut group = Vec::with_capacity(5);
    let write = |out: &mut Vec<u8>, group: &[u8]| -> Option<()> {
        // The digits that a last, short group leaves out are the highest there are.
        let value = (0..5).try_fold(0u32, |value, index| {
            value
                .checked_mul(85)?
                .checked_add(u32::from(group.get(index).copied().unwrap_or(84)))
        })?;
        out.extend_from_slice(&value.to_be_bytes()[..group.len() - 1]);
        Some(())
    };
    for byte in text.iter().take_while(|byte| **byte != b'~') {
        match byte {
            b'z' if group.is_empty() => out.extend_from_slice(&[0; 4]),
            b'!'..=b'u' => {
                group.push(byte - b'!');
                if group.len() == 5 {
                    write(&mut out, &group)?;
                    group.clear();
                }
            }
            byte if byte.is_ascii_whitespace() || *byte == 0 => {}
            _ => return None,
        }
    }
    if group.len() > 1 {
        write(&mut out, &group)?;
    }
    Some(out)
}

fn from_run_lengths(packed: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = packed;
    while let Some((length, after)) = rest.split_first() {
        match length {
            0..=127 => {
                let (run, after) = after.split_at_checked(usize::from(*length) + 1)?;
                out.extend_from_slice(run);
                rest = after;
            }
            128 => break,
            129..=255 => {
                let (byte, after) = after.split_first()?;
                out.extend(std::iter::repeat_n(*byte, 257 - usize::from(*length)));
                rest = after;
            }
        }
    }
    Some(out)
}

/// Copies objects of a document into another one, where they have other numbers.
pub(crate) struct Copier<'a> {
    source: &'a PdfObjects,
    /// The numbers the objects have in the other document.
    pub(crate) numbers: HashMap<u32, usize>,
    /// The objects to copy, in the order of their new numbers.
    queue: Vec<u32>,
    next: usize,
}

impl<'a> Copier<'a> {
    /// `first_number` is the number of the first object that is copied.
    pub(crate) fn new(source: &'a PdfObjects, first_number: usize) -> Self {
        Self {
            source,
            numbers: HashMap::new(),
            queue: Vec::new(),
            next: first_number,
        }
    }

    /// The number that an object gets, which it is copied for. One that is not there has none.
    pub(crate) fn number_of(&mut self, number: u32) -> Option<usize> {
        self.source.objects.get(&number)?;
        Some(*self.numbers.entry(number).or_insert_with(|| {
            self.queue.push(number);
            self.next += 1;
            self.next - 1
        }))
    }

    /// The value at `range` with its references as they are in the other document.
    pub(crate) fn renumbered(&mut self, range: Range<usize>) -> Option<Vec<u8>> {
        let bytes = &self.source.bytes;
        let mut out = Vec::with_capacity(range.len());
        let mut copied = range.start;
        for (at, number) in references(bytes, range.clone())? {
            out.extend_from_slice(&bytes[copied..at.start]);
            match self.number_of(number) {
                Some(number) => out.extend_from_slice(format!("{number} 0 R").as_bytes()),
                // A reference to an object that is not there stands for null.
                None => out.extend_from_slice(b"null"),
            }
            copied = at.end;
        }
        out.extend_from_slice(&bytes[copied..range.end]);
        Some(out)
    }

    /// The bodies of the objects to copy, and of the ones they use. `replaced` may have another body for one.
    pub(crate) fn copied(
        mut self,
        mut replaced: impl FnMut(u32, &Object) -> Option<Vec<u8>>,
    ) -> Option<(Vec<Vec<u8>>, HashMap<u32, usize>)> {
        let mut bodies = Vec::new();
        while let Some(number) = self.queue.get(bodies.len()).copied() {
            let object = self.source.objects.get(&number)?;
            if let Some(body) = replaced(number, object) {
                bodies.push(body);
                continue;
            }
            let mut body = self.renumbered(object.value.clone())?;
            if let Some(stream) = &object.stream {
                body.extend_from_slice(b"\nstream\n");
                body.extend_from_slice(&self.source.bytes[stream.clone()]);
                body.extend_from_slice(b"\nendstream");
            }
            bodies.push(body);
        }
        Some((bodies, self.numbers))
    }
}

impl PdfDocument {
    pub fn read(bytes: Vec<u8>) -> Result<Self, String> {
        let mut document = Self {
            objects: PdfObjects::read(bytes).ok_or("The document has no usable object table")?,
            pages: Vec::new(),
        };
        document.read_pages().ok_or("The document has no usable pages")?;
        Ok(document)
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    fn read_pages(&mut self) -> Option<()> {
        let root = self.objects.root_of_pages()?;
        let mut pages = Vec::new();
        self.collect_pages(&root, None, None, 0, &mut pages)?;
        self.pages = pages;
        (!self.pages.is_empty()).then_some(())
    }

    fn collect_pages(
        &self,
        node: &Range<usize>,
        resources: Option<Range<usize>>,
        media_box: Option<Range<usize>>,
        depth: usize,
        pages: &mut Vec<PdfPage>,
    ) -> Option<()> {
        if depth > MOST_NESTING {
            return None;
        }
        let bytes = &self.objects.bytes;
        let node = self.objects.value_of(node)?;
        // A page has the resources and the size of the branch it is on, unless it says its own.
        let resources = entry(bytes, &node, b"Resources").or(resources);
        let media_box = entry(bytes, &node, b"MediaBox").or(media_box);
        if let Some(kids) = entry(bytes, &node, b"Kids") {
            for kid in items(bytes, &self.objects.value_of(&kids)?)? {
                self.collect_pages(&kid, resources.clone(), media_box.clone(), depth + 1, pages)?;
            }
            return Some(());
        }
        let sides: Vec<f64> = items(bytes, &self.objects.value_of(&media_box?)?)?
            .into_iter()
            .map(|side| std::str::from_utf8(&bytes[side]).ok()?.parse().ok())
            .collect::<Option<_>>()?;
        let &[left, bottom, right, top] = &sides[..] else {
            return None;
        };
        if left != 0.0 || bottom != 0.0 || right <= 0.0 || top <= 0.0 {
            return None;
        }
        let contents = reference(bytes, &entry(bytes, &node, b"Contents")?)?;
        self.objects.get(contents)?.stream.as_ref()?;
        pages.push(PdfPage {
            width: right,
            height: top,
            resources: resources?,
            contents,
        });
        Some(())
    }

    /// The pages `wanted` (0-based) as form XObjects, and the objects they use, for a document whose next object is
    /// `first_number`. The forms come first, in the order of `wanted`.
    pub fn import(&self, wanted: &[usize], first_number: usize) -> Option<ImportedPages> {
        let bytes = &self.objects.bytes;
        let mut copier = Copier::new(&self.objects, first_number + wanted.len());
        let mut objects = Vec::new();
        let mut sizes = Vec::new();
        for index in wanted {
            let page = self.pages.get(*index)?;
            let contents = self.objects.get(page.contents)?;
            let stream = contents.stream.clone()?;
            let mut form = format!(
                "<< /Type /XObject /Subtype /Form /BBox [0 0 {} {}] /Resources ",
                page.width, page.height
            )
            .into_bytes();
            form.extend_from_slice(&copier.renumbered(page.resources.clone())?);
            form.push(b' ');
            // What the stream says of itself: its length and how it is packed.
            form.extend_from_slice(&copier.renumbered(inside_dictionary(bytes, &contents.value)?)?);
            form.extend_from_slice(b" >>\nstream\n");
            form.extend_from_slice(&bytes[stream]);
            form.extend_from_slice(b"\nendstream");
            objects.push(form);
            sizes.push((page.width, page.height));
        }
        let mut character_maps = HashSet::new();
        let (copied, _) = copier.copied(|number, object| {
            if let Some(map) = entry(bytes, &object.value, b"ToUnicode") {
                character_maps.extend(reference(bytes, &map));
            }
            character_maps
                .contains(&number)
                .then(|| self.map_without_radicals(object))
                .flatten()
        })?;
        objects.extend(copied);
        Some(ImportedPages {
            objects,
            sizes,
            catalog: Vec::new(),
        })
    }

    /// The object of a font's character map with ideographs in place of radicals, or `None` when it stays as it is.
    fn map_without_radicals(&self, object: &Object) -> Option<Vec<u8>> {
        let map = String::from_utf8(self.objects.unpacked(object)?).ok()?;
        let map = without_radicals(&map)?;
        packed_stream("", map.as_bytes())
    }
}

/// A stream object that holds `content`, packed, with `entries` in its dictionary.
pub(crate) fn packed_stream(entries: &str, content: &[u8]) -> Option<Vec<u8>> {
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
    encoder.write_all(content).ok()?;
    let packed = encoder.finish().ok()?;
    let mut body = format!(
        "<< {entries} /Filter /FlateDecode /Length {} >>\nstream\n",
        packed.len()
    )
    .into_bytes();
    body.extend_from_slice(&packed);
    body.extend_from_slice(b"\nendstream");
    Some(body)
}

/// A character map with ideographs in place of radicals, or `None` when it has no radicals. Its sections list glyphs,
/// or ranges of glyphs, a line each, after a line that counts them.
fn without_radicals(map: &str) -> Option<String> {
    const MOST_IN_A_SECTION: usize = 100;
    let hex = |word: &str| u32::from_str_radix(word.strip_prefix('<')?.strip_suffix('>')?, 16).ok();
    let mut out = String::with_capacity(map.len());
    let mut section: Vec<String> = Vec::new();
    let mut section_kind = None;
    // The glyphs of the ranges that hold a radical, on their own.
    let mut taken_out: Vec<String> = Vec::new();
    let mut has_radicals = false;
    let write_section = |out: &mut String, kind: &str, lines: &[String]| {
        for lines in lines.chunks(MOST_IN_A_SECTION) {
            out.push_str(&format!(
                "{} begin{kind}\n{}\nend{kind}\n",
                lines.len(),
                lines.join("\n")
            ));
        }
    };
    for line in map.lines() {
        if let Some(kind) = ["bfchar", "bfrange"]
            .into_iter()
            .find(|kind| line.ends_with(&format!(" begin{kind}")))
        {
            section_kind = Some(kind);
            continue;
        }
        let Some(kind) = section_kind else {
            if line.trim() == "endcmap" {
                write_section(&mut out, "bfchar", &std::mem::take(&mut taken_out));
            }
            out.push_str(line);
            out.push('\n');
            continue;
        };
        if line == format!("end{kind}") {
            write_section(&mut out, kind, &std::mem::take(&mut section));
            section_kind = None;
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        match (kind, &words[..]) {
            ("bfchar", [glyph, character]) => match hex(character).and_then(ideograph_of_radical) {
                Some(ideograph) => {
                    has_radicals = true;
                    section.push(format!("{glyph} <{ideograph:04X}>"));
                }
                None => section.push(line.to_string()),
            },
            ("bfrange", [first, last, character]) => {
                let (first_glyph, last_glyph, first_character) = (hex(first)?, hex(last)?, hex(character)?);
                let characters = first_character..=first_character.checked_add(last_glyph.checked_sub(first_glyph)?)?;
                // NB: A range is within one row of 256, as only the last byte of what it maps to goes up.
                if last_glyph - first_glyph > 0xFF || !characters.clone().any(|c| ideograph_of_radical(c).is_some()) {
                    section.push(line.to_string());
                    continue;
                }
                has_radicals = true;
                let digits = first.len() - 2;
                taken_out.extend(characters.zip(first_glyph..).map(|(character, glyph)| {
                    let character = ideograph_of_radical(character).map_or(character, u32::from);
                    format!("<{glyph:0digits$X}> <{character:04X}>")
                }));
            }
            _ => section.push(line.to_string()),
        }
    }
    has_radicals.then_some(out)
}

fn rfind(bytes: &[u8], wanted: &[u8]) -> Option<usize> {
    bytes.windows(wanted.len()).rposition(|window| window == wanted)
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn at(bytes: &'a [u8], at: usize) -> Self {
        Self { bytes, at }
    }

    fn skip_space(&mut self) {
        while let Some(byte) = self.bytes.get(self.at) {
            match byte {
                b'%' => {
                    while self.bytes.get(self.at).is_some_and(|b| !matches!(b, b'\r' | b'\n')) {
                        self.at += 1;
                    }
                }
                b' ' | b'\t' | b'\r' | b'\n' | 0x0c | 0 => self.at += 1,
                _ => break,
            }
        }
    }

    fn keyword(&mut self, keyword: &[u8]) -> Option<()> {
        self.skip_space();
        self.bytes
            .get(self.at..)?
            .starts_with(keyword)
            .then(|| self.at += keyword.len())
    }

    fn unsigned(&mut self) -> Option<usize> {
        self.skip_space();
        let start = self.at;
        while self.bytes.get(self.at).is_some_and(u8::is_ascii_digit) {
            self.at += 1;
        }
        std::str::from_utf8(self.bytes.get(start..self.at)?).ok()?.parse().ok()
    }

    /// Goes past the reference that starts here, and answers the object it refers to.
    fn reference(&mut self) -> Option<u32> {
        let start = self.at;
        let mut read = || {
            let number = u32::try_from(self.unsigned()?).ok()?;
            self.unsigned()?;
            self.keyword(b"R")?;
            let ends = self.bytes.get(self.at).is_none_or(|b| !b.is_ascii_alphanumeric());
            ends.then_some(number)
        };
        let number = read();
        if number.is_none() {
            self.at = start;
        }
        number
    }

    /// Goes past the value that starts here, and answers where it is.
    fn value(&mut self, depth: usize) -> Option<Range<usize>> {
        if depth > MOST_NESTING {
            return None;
        }
        self.skip_space();
        let start = self.at;
        match *self.bytes.get(self.at)? {
            b'(' => self.string()?,
            b'<' if self.bytes.get(self.at + 1) == Some(&b'<') => {
                self.at += 2;
                while self.keyword(b">>").is_none() {
                    self.value(depth + 1)?;
                }
            }
            b'<' => {
                self.at += self.bytes[self.at..].iter().position(|b| *b == b'>')? + 1;
            }
            b'[' => {
                self.at += 1;
                while self.keyword(b"]").is_none() {
                    self.value(depth + 1)?;
                }
            }
            byte => {
                if byte.is_ascii_digit() && self.reference().is_some() {
                    return Some(start..self.at);
                }
                self.at += 1;
                while self.bytes.get(self.at).is_some_and(|b| {
                    !matches!(
                        b,
                        b' ' | b'\t' | b'\r' | b'\n' | 0x0c | 0 | b'/' | b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'%'
                    )
                }) {
                    self.at += 1;
                }
            }
        }
        Some(start..self.at)
    }

    fn string(&mut self) -> Option<()> {
        let mut depth = 0usize;
        loop {
            match *self.bytes.get(self.at)? {
                b'\\' => self.at += 1,
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            self.at += 1;
            if depth == 0 {
                return Some(());
            }
        }
    }
}

pub(crate) fn reference(bytes: &[u8], range: &Range<usize>) -> Option<u32> {
    let mut reader = Reader::at(bytes, range.start);
    let number = reader.reference()?;
    (reader.at == range.end).then_some(number)
}

/// What is between the brackets of a dictionary.
fn inside_dictionary(bytes: &[u8], dictionary: &Range<usize>) -> Option<Range<usize>> {
    let slice = bytes.get(dictionary.clone())?;
    (slice.len() >= 4 && slice.starts_with(b"<<") && slice.ends_with(b">>"))
        .then(|| dictionary.start + 2..dictionary.end - 2)
}

/// The value of `key` in a dictionary.
pub(crate) fn entry(bytes: &[u8], dictionary: &Range<usize>, key: &[u8]) -> Option<Range<usize>> {
    let inside = inside_dictionary(bytes, dictionary)?;
    let mut reader = Reader::at(bytes, inside.start);
    loop {
        reader.skip_space();
        if reader.at >= inside.end {
            return None;
        }
        let name = reader.value(0)?;
        let value = reader.value(0)?;
        if bytes[name].strip_prefix(b"/") == Some(key) {
            return Some(value);
        }
    }
}

/// The keys and values of a dictionary.
pub(crate) fn entries(bytes: &[u8], dictionary: &Range<usize>) -> Option<Vec<[Range<usize>; 2]>> {
    let inside = inside_dictionary(bytes, dictionary)?;
    let mut reader = Reader::at(bytes, inside.start);
    let mut entries = Vec::new();
    loop {
        reader.skip_space();
        if reader.at >= inside.end {
            return Some(entries);
        }
        entries.push([reader.value(0)?, reader.value(0)?]);
    }
}

pub(crate) fn items(bytes: &[u8], array: &Range<usize>) -> Option<Vec<Range<usize>>> {
    let mut reader = Reader::at(bytes, array.start);
    reader.keyword(b"[")?;
    let mut items = Vec::new();
    while reader.keyword(b"]").is_none() {
        items.push(reader.value(0)?);
    }
    Some(items)
}

/// The references inside a value, which may be the inside of a dictionary, each with the object it refers to.
fn references(bytes: &[u8], range: Range<usize>) -> Option<Vec<(Range<usize>, u32)>> {
    let mut found = Vec::new();
    let mut reader = Reader::at(bytes, range.start);
    loop {
        reader.skip_space();
        if reader.at >= range.end {
            return Some(found);
        }
        let start = reader.at;
        match bytes[start] {
            b'(' => reader.string()?,
            b'<' if bytes.get(start + 1) == Some(&b'<') => reader.at += 2,
            b'<' => {
                reader.value(0)?;
            }
            b'>' | b'[' | b']' => reader.at += 1,
            byte if byte.is_ascii_digit() => match reader.reference() {
                Some(number) => found.push((start..reader.at, number)),
                None => {
                    reader.value(0)?;
                }
            },
            _ => {
                reader.value(0)?;
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A document as Skia lays one out: `pages` pages of 200 by 300 that share a font.
    pub(crate) fn sample(pages: usize) -> Vec<u8> {
        let mut bodies: Vec<String> = vec![
            "<</Type /Catalog\n/Pages 2 0 R>>".into(),
            format!(
                "<</Type /Pages\n/Count {pages}\n/Kids [{}]>>",
                (0..pages).map(|i| format!("{} 0 R ", 5 + i * 2)).collect::<String>()
            ),
            "<</Type /Font\n/BaseFont /AAAAAA+Test#20Sans\n/ToUnicode 4 0 R\n/Note (7 0 R \\) not one)>>".into(),
            "<</Length 9>> stream\nendobj 1 \nendstream".into(),
        ];
        for page in 0..pages {
            bodies.push(format!(
                "<</Type /Page\n/Resources <</ProcSet [/PDF /Text]\n/Font <</F3 3 0 R>>>>\n/MediaBox [0 0 200 300]\n/Contents {} 0 R\n/Parent 2 0 R>>",
                6 + page * 2
            ));
            let content = format!("BT /F3 12 Tf (page {page}) Tj ET");
            bodies.push(format!("<</Length {}>> stream\n{content}\nendstream", content.len()));
        }
        let mut out = b"%PDF-1.4\n%\xd3\xeb\xe9\xe1\n".to_vec();
        let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1);
        for (index, body) in bodies.iter().enumerate() {
            table.push_str(&format!("{:010} 00000 n \n", out.len()));
            out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", index + 1).as_bytes());
        }
        let start = out.len();
        out.extend_from_slice(table.as_bytes());
        out.extend_from_slice(
            format!(
                "trailer\n<</Size {}\n/Root 1 0 R>>\nstartxref\n{start}\n%%EOF",
                bodies.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    #[test]
    fn pages_become_forms_that_share_what_they_use() {
        let document = PdfDocument::read(sample(3)).unwrap();
        assert_eq!(document.page_count(), 3);
        let imported = document.import(&[2, 0], 10).unwrap();
        // Two forms, the font and what it says its characters are.
        assert_eq!(imported.objects.len(), 4);
        assert_eq!(imported.sizes, vec![(200.0, 300.0); 2]);
        let text = |index: usize| String::from_utf8(imported.objects[index].clone()).unwrap();
        assert!(text(0).contains("(page 2) Tj"), "{}", text(0));
        assert!(text(0).contains("/BBox [0 0 200 300]"), "{}", text(0));
        assert!(text(0).contains("/F3 12 0 R"), "{}", text(0));
        assert!(
            text(1).contains("(page 0) Tj") && text(1).contains("/F3 12 0 R"),
            "{}",
            text(1)
        );
        // What only looks like a reference, or like the end of an object, is left alone.
        assert!(text(2).contains("/ToUnicode 13 0 R"), "{}", text(2));
        assert!(text(2).contains("(7 0 R \\) not one)"), "{}", text(2));
        assert!(text(3).contains("stream\nendobj 1 \nendstream"), "{}", text(3));
    }

    #[test]
    fn a_character_map_says_ideographs_in_place_of_radicals() {
        let map = "/CMapName /Adobe-Identity-UCS def\nbegincmap\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n\
                   2 beginbfchar\n<0010> <2F47>\n<0011> <0041>\nendbfchar\n\
                   2 beginbfrange\n<0020> <0022> <0061>\n<0030> <0031> <2F46>\nendbfrange\nendcmap\nend\n";
        assert_eq!(
            without_radicals(map).unwrap(),
            "/CMapName /Adobe-Identity-UCS def\nbegincmap\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n\
             2 beginbfchar\n<0010> <65E5>\n<0011> <0041>\nendbfchar\n\
             1 beginbfrange\n<0020> <0022> <0061>\nendbfrange\n\
             2 beginbfchar\n<0030> <65E0>\n<0031> <65E5>\nendbfchar\nendcmap\nend\n"
        );
        assert_eq!(
            without_radicals("begincmap\n1 beginbfchar\n<0011> <0041>\nendbfchar\nendcmap\n"),
            None
        );
        // What a ligature stands for is more than one character.
        assert_eq!(without_radicals("1 beginbfchar\n<0011> <00660069>\nendbfchar\n"), None);
    }

    #[test]
    fn a_broken_document_is_an_error() {
        let whole = sample(2);
        for bytes in [
            Vec::new(),
            b"%PDF-1.4".to_vec(),
            b"startxref 0 trailer".to_vec(),
            whole[..whole.len() / 2].to_vec(),
            whole[40..].to_vec(),
        ] {
            assert!(PdfDocument::read(bytes).is_err());
        }
        assert!(PdfDocument::read(whole).unwrap().import(&[2], 1).is_none());
    }
}
