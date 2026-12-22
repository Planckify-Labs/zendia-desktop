/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! A PDF tab's document, for printing it as it is: its pages go onto the sheets with their text, fonts and shapes, and
//! with the annotations that print. pdf.js writes the document first (`pdfjs-zendia-print.mjs`), which leaves out what
//! it was encrypted with, mends what was broken, and puts in what the user filled in.

use crate::pdf_import::{
    Copier, ImportedPages, MOST_NESTING, PdfObjects, entries, entry, items, packed_stream, reference,
};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::ops::Range;
use zendia_automation::PdfLayer;

/// `a b c d e f` of a PDF transformation.
type Matrix = [f64; 6];

const IS_INVISIBLE: u32 = 1 << 0;
const IS_HIDDEN: u32 = 1 << 1;
const IS_PRINTED: u32 = 1 << 2;

#[derive(Debug)]
pub struct PdfTabDocument {
    objects: PdfObjects,
    pages: Vec<TabPage>,
    /// Whether each layer that the pages use shows.
    layers: BTreeMap<u32, bool>,
}

#[derive(Debug)]
struct TabPage {
    /// The left, bottom, right and top of what shows of the page.
    view: [f64; 4],
    /// Clockwise, in degrees: 0, 90, 180 or 270.
    rotation: u32,
    resources: Option<Range<usize>>,
    group: Option<Range<usize>>,
    contents: Contents,
    appearances: Vec<Appearance>,
    links: Vec<([f64; 4], Destination)>,
}

#[derive(Debug)]
enum Contents {
    Stream(u32),
    /// Several streams that read as one.
    Joined(Vec<u8>),
}

/// How an annotation looks: a form, and where it goes on the page.
#[derive(Debug)]
struct Appearance {
    form: u32,
    placed: Matrix,
}

/// A link on a sheet, in points from the top left of the printable area.
#[derive(Clone, Debug, PartialEq)]
pub struct TabLink {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub target: TabTarget,
}

/// Where a link on a sheet leads.
#[derive(Clone, Debug, PartialEq)]
pub enum TabTarget {
    Address(String),
    /// Page `page` (0-based), `y` points down the printable area of its sheet.
    Page {
        page: usize,
        y: f64,
    },
}

/// Where a link leads, as the document has it.
#[derive(Debug)]
enum Destination {
    Address(String),
    Page {
        page: usize,
        /// The left and the top of what it shows of the page, where it says so.
        left: Option<f64>,
        top: Option<f64>,
    },
}

impl PdfTabDocument {
    /// `bytes` has `page_count` pages and an empty one after them. The pages are turned by `rotation` more degrees than
    /// they say.
    pub fn read(bytes: Vec<u8>, page_count: usize, rotation: u32, layers: &[PdfLayer]) -> Result<Self, String> {
        let objects = PdfObjects::read(bytes).ok_or("The document has no usable object table")?;
        let root = objects.root_of_pages().ok_or("The document has no pages")?;
        let mut found = Vec::new();
        collect_pages(&objects, &root, 0, &mut found).ok_or("The document has no usable pages")?;
        if found.len() != page_count + 1 {
            return Err(format!(
                "The document has {} pages in place of {page_count}",
                found.len().saturating_sub(1)
            ));
        }
        found.pop();
        let places = Places::of(&objects, &found);
        let pages = found
            .iter()
            .enumerate()
            .map(|(index, page)| {
                TabPage::read(&objects, page, &places, rotation).map_err(|error| format!("Page {}: {error}", index + 1))
            })
            .collect::<Result<_, _>>()?;
        let layers = layers_of(&objects, layers)?;
        Ok(Self { objects, pages, layers })
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// The pages `wanted` (0-based) as form XObjects the size of the printable area, `area` points, for a document whose
    /// next object is `first_number`. Each page is as large as fits, at the top and in the middle. The forms come
    /// first, in the order of `wanted`.
    pub fn import(
        &self,
        wanted: &[usize],
        first_number: usize,
        area: (f64, f64),
        grayscale: bool,
    ) -> Option<ImportedPages> {
        let (width, height) = area;
        let first_page_form = first_number + wanted.len();
        let mut copier = Copier::new(&self.objects, first_page_form + wanted.len());
        let mut sheets = Vec::new();
        let mut page_forms = Vec::new();
        for (slot, index) in wanted.iter().enumerate() {
            let page = self.pages.get(*index)?;
            page_forms.push(self.page_form(page, &mut copier)?);

            let mut used = format!("/P {} 0 R ", first_page_form + slot);
            let [left, bottom, right, top] = page.view;
            let mut content = String::new();
            if grayscale {
                // NB: A page draws in black until it says otherwise, so the white must not last.
                let _ = writeln!(content, "q 1 1 1 rg 0 0 {width} {height} re f Q");
            }
            let _ = writeln!(
                content,
                "q {} cm {left} {bottom} {} {} re W n /P Do",
                written(&page.on_sheet(area)),
                right - left,
                top - bottom
            );
            for (index, appearance) in page.appearances.iter().enumerate() {
                let Some(form) = copier.number_of(appearance.form) else {
                    continue;
                };
                let _ = write!(used, "/A{index} {form} 0 R ");
                let _ = writeln!(content, "q {} cm /A{index} Do Q", written(&appearance.placed));
            }
            content.push_str("Q\n");
            let mut entries = format!("/Type /XObject /Subtype /Form /BBox [0 0 {width} {height}] ");
            if grayscale {
                // White that takes over only the hue and saturation leaves how bright everything is.
                let _ = writeln!(content, "/Gray gs 1 1 1 rg 0 0 {width} {height} re f");
                let _ = write!(
                    entries,
                    "/Group << /S /Transparency /CS /DeviceRGB /I true >> \
                     /Resources << /XObject << {used}>> /ExtGState << /Gray << /BM /Color /ca 1 >> >> >>"
                );
            } else {
                let _ = write!(entries, "/Resources << /XObject << {used}>> >>");
            }
            sheets.push(packed_stream(&entries, content.as_bytes())?);
        }
        let (copied, numbers) = copier.copied(|_, _| None)?;
        let mut objects = sheets;
        objects.extend(page_forms);
        objects.extend(copied);
        Some(ImportedPages {
            objects,
            sizes: vec![area; wanted.len()],
            catalog: self.catalog_of_layers(&numbers),
        })
    }

    /// The links of a page, where they are on its sheet.
    pub fn links(&self, index: usize, area: (f64, f64)) -> Vec<TabLink> {
        let Some(page) = self.pages.get(index) else {
            return Vec::new();
        };
        let matrix = page.on_sheet(area);
        page.links
            .iter()
            .map(|(on_page, destination)| {
                let [left, bottom, right, top] = bounds_of(&matrix, on_page);
                let target = match destination {
                    Destination::Address(address) => TabTarget::Address(address.clone()),
                    Destination::Page { page, left, top } => {
                        let shown = &self.pages[*page];
                        let y = top.map_or(0.0, |top| {
                            let at = [left.unwrap_or(shown.view[0]), top];
                            let [_, _, _, highest] = bounds_of(&shown.on_sheet(area), &[at[0], at[1], at[0], at[1]]);
                            (area.1 - highest).clamp(0.0, area.1)
                        });
                        TabTarget::Page { page: *page, y }
                    }
                };
                TabLink {
                    x: left,
                    y: area.1 - top,
                    width: right - left,
                    height: top - bottom,
                    target,
                }
            })
            .collect()
    }

    fn page_form(&self, page: &TabPage, copier: &mut Copier<'_>) -> Option<Vec<u8>> {
        let bytes = &self.objects.bytes;
        let [left, bottom, right, top] = page.view;
        let mut entries =
            format!("/Type /XObject /Subtype /Form /BBox [{left} {bottom} {right} {top}] /Resources ").into_bytes();
        match &page.resources {
            Some(resources) => entries.extend(copier.renumbered(resources.clone())?),
            None => entries.extend_from_slice(b"<< >>"),
        }
        if let Some(group) = &page.group {
            entries.extend_from_slice(b" /Group ");
            entries.extend(copier.renumbered(group.clone())?);
        }
        let (stream, packing) = match &page.contents {
            Contents::Stream(number) => {
                let contents = self.objects.get(*number)?;
                let mut packing = Vec::new();
                for key in ["Length", "Filter", "DecodeParms"] {
                    if let Some(value) = entry(bytes, &contents.value, key.as_bytes()) {
                        packing.extend_from_slice(format!(" /{key} ").as_bytes());
                        packing.extend(copier.renumbered(value)?);
                    }
                }
                (&bytes[contents.stream.clone()?], packing)
            }
            Contents::Joined(joined) => (&joined[..], format!(" /Length {}", joined.len()).into_bytes()),
        };
        let mut form = b"<< ".to_vec();
        form.extend(entries);
        form.extend(packing);
        form.extend_from_slice(b" >>\nstream\n");
        form.extend_from_slice(stream);
        form.extend_from_slice(b"\nendstream");
        Some(form)
    }

    /// What the catalog says of the layers that were copied: which of them show.
    fn catalog_of_layers(&self, numbers: &HashMap<u32, usize>) -> Vec<u8> {
        let list = |wanted: &dyn Fn(bool) -> bool| -> String {
            self.layers
                .iter()
                .filter(|(_, shows)| wanted(**shows))
                .filter_map(|(layer, _)| Some(format!("{} 0 R ", numbers.get(layer)?)))
                .collect()
        };
        let all = list(&|_| true);
        if all.is_empty() {
            return Vec::new();
        }
        format!(
            " /OCProperties << /OCGs [{}] /D << /BaseState /ON /OFF [{}] >> >>",
            all.trim_end(),
            list(&|shows| !shows).trim_end()
        )
        .into_bytes()
    }
}

impl TabPage {
    fn read(objects: &PdfObjects, page: &Range<usize>, places: &Places, turned: u32) -> Result<Self, String> {
        let bytes = &objects.bytes;
        let media = objects
            .entry_of(page, b"MediaBox")
            .and_then(|value| rectangle(objects, &value))
            .ok_or("it does not say how large it is")?;
        let shown = objects
            .entry_of(page, b"CropBox")
            .and_then(|value| rectangle(objects, &value))
            .map(|crop| {
                [
                    crop[0].max(media[0]),
                    crop[1].max(media[1]),
                    crop[2].min(media[2]),
                    crop[3].min(media[3]),
                ]
            });
        let has_room = |view: &[f64; 4]| view[2] > view[0] && view[3] > view[1];
        let view = shown.filter(&has_room).unwrap_or(media);
        if !has_room(&view) {
            return Err("it has no size".to_string());
        }
        let own = objects
            .entry_of(page, b"Rotate")
            .and_then(|value| number(bytes, &value))
            .unwrap_or(0.0);
        let rotation = (own as i64 + i64::from(turned)).rem_euclid(360) as u32 / 90 * 90;
        let (appearances, links) = annotations_of(objects, page, places)?;
        Ok(Self {
            view,
            rotation,
            resources: entry(bytes, page, b"Resources"),
            group: entry(bytes, page, b"Group"),
            contents: contents_of(objects, page).ok_or("its contents cannot be read")?,
            appearances,
            links,
        })
    }

    /// Where the page goes in a printable area: as large as fits, at the top and in the middle.
    fn on_sheet(&self, area: (f64, f64)) -> Matrix {
        let [left, bottom, right, top] = self.view;
        let (wide, high) = (right - left, top - bottom);
        let (turned, width, height): (Matrix, f64, f64) = match self.rotation {
            90 => ([0.0, -1.0, 1.0, 0.0, -bottom, right], high, wide),
            180 => ([-1.0, 0.0, 0.0, -1.0, right, top], wide, high),
            270 => ([0.0, 1.0, -1.0, 0.0, top, -left], high, wide),
            _ => ([1.0, 0.0, 0.0, 1.0, -left, -bottom], wide, high),
        };
        let scale = (area.0 / width).min(area.1 / height);
        let [a, b, c, d, e, f] = turned.map(|value| value * scale);
        [
            a,
            b,
            c,
            d,
            e + (area.0 - width * scale) / 2.0,
            f + area.1 - height * scale,
        ]
    }
}

fn collect_pages(objects: &PdfObjects, node: &Range<usize>, depth: usize, pages: &mut Vec<Range<usize>>) -> Option<()> {
    if depth > MOST_NESTING {
        return None;
    }
    let node = objects.value_of(node)?;
    let Some(kids) = objects.entry_of(&node, b"Kids") else {
        pages.push(node);
        return Some(());
    };
    for kid in items(&objects.bytes, &kids)? {
        collect_pages(objects, &kid, depth + 1, pages)?;
    }
    Some(())
}

fn contents_of(objects: &PdfObjects, page: &Range<usize>) -> Option<Contents> {
    let bytes = &objects.bytes;
    let Some(contents) = entry(bytes, page, b"Contents") else {
        return Some(Contents::Joined(Vec::new()));
    };
    let is_stream = |number: &u32| objects.get(*number).is_some_and(|object| object.stream.is_some());
    if let Some(number) = reference(bytes, &contents).filter(is_stream) {
        return Some(Contents::Stream(number));
    }
    // A reference to nothing is as good as no contents.
    let Some(list) = objects
        .value_of(&contents)
        .filter(|list| &bytes[list.clone()] != b"null")
    else {
        return Some(Contents::Joined(Vec::new()));
    };
    let streams: Vec<u32> = items(bytes, &list)?
        .iter()
        .filter_map(|item| reference(bytes, item))
        .filter(is_stream)
        .collect();
    if let &[number] = &streams[..] {
        return Some(Contents::Stream(number));
    }
    let mut joined = Vec::new();
    for number in streams {
        joined.extend(objects.unpacked(objects.get(number)?)?);
        // What a stream ends with is a word of its own.
        joined.push(b'\n');
    }
    Some(Contents::Joined(joined))
}

/// The annotations of a page: how the ones that print look, and the links.
#[allow(clippy::type_complexity)]
fn annotations_of(
    objects: &PdfObjects,
    page: &Range<usize>,
    places: &Places,
) -> Result<(Vec<Appearance>, Vec<([f64; 4], Destination)>), String> {
    let bytes = &objects.bytes;
    let mut appearances = Vec::new();
    let mut links = Vec::new();
    let list = objects
        .entry_of(page, b"Annots")
        .and_then(|list| items(bytes, &list))
        .unwrap_or_default();
    for annotation in list.iter().filter_map(|item| objects.value_of(item)) {
        let kind = objects.entry_of(&annotation, b"Subtype").map(|kind| &bytes[kind]);
        let flags = objects
            .entry_of(&annotation, b"F")
            .and_then(|flags| number(bytes, &flags))
            .map_or(0, |flags| flags as u32);
        let Some(place) = objects
            .entry_of(&annotation, b"Rect")
            .and_then(|place| rectangle(objects, &place))
        else {
            continue;
        };
        if kind == Some(b"/Link")
            && flags & IS_HIDDEN == 0
            && let Some(destination) = address_of(objects, &annotation)
                .map(Destination::Address)
                .or_else(|| page_of_link(objects, &annotation, places))
        {
            links.push((place, destination));
        }
        if kind == Some(b"/Popup") || flags & (IS_INVISIBLE | IS_HIDDEN | IS_PRINTED) != IS_PRINTED {
            continue;
        }
        if let Some(form) = appearance_of(objects, &annotation) {
            appearances.push(Appearance {
                placed: placed(objects, form, place),
                form,
            });
        } else if objects.entry_of(&annotation, b"AP").is_none()
            && matches!(
                kind,
                Some(
                    b"/Highlight"
                        | b"/Underline"
                        | b"/Squiggly"
                        | b"/StrikeOut"
                        | b"/Line"
                        | b"/Square"
                        | b"/Circle"
                        | b"/PolyLine"
                        | b"/Polygon"
                        | b"/Ink"
                        | b"/FreeText"
                )
            )
        {
            // pdf.js draws these by itself, so only its pictures have them.
            return Err("an annotation does not say how it looks".to_string());
        }
    }
    Ok((appearances, links))
}

/// The address that an annotation's action opens.
fn address_of(objects: &PdfObjects, annotation: &Range<usize>) -> Option<String> {
    let action = objects.entry_of(annotation, b"A")?;
    let bytes = &objects.bytes;
    if &bytes[objects.entry_of(&action, b"S")?] != b"/URI" {
        return None;
    }
    let address = String::from_utf8_lossy(&string(&bytes[objects.entry_of(&action, b"URI")?])?).into_owned();
    let is_web = ["http:", "https:", "mailto:", "tel:", "ftp:"].iter().any(|scheme| {
        address
            .get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    });
    is_web.then_some(address)
}

/// The page of the same document that a link goes to.
fn page_of_link(objects: &PdfObjects, annotation: &Range<usize>, places: &Places) -> Option<Destination> {
    let bytes = &objects.bytes;
    let mut destination = objects.entry_of(annotation, b"Dest").or_else(|| {
        let action = objects.entry_of(annotation, b"A")?;
        (&bytes[objects.entry_of(&action, b"S")?] == b"/GoTo")
            .then(|| objects.entry_of(&action, b"D"))
            .flatten()
    })?;
    if let Some(name) = name_of_place(&bytes[destination.clone()]) {
        destination = places.names.get(&name)?.clone();
    }
    if let Some(inside) = objects.entry_of(&destination, b"D") {
        destination = inside;
    }
    let list = items(bytes, &destination)?;
    let page = objects.value_of(list.first()?)?;
    let page = *places.pages.get(&page.start)?;
    let value = |at: usize| number(bytes, &objects.value_of(list.get(at)?)?);
    let how = list.get(1).and_then(|how| objects.value_of(how)).map(|how| &bytes[how]);
    let (left, top) = match how {
        Some(b"/XYZ") => (value(2), value(3)),
        Some(b"/FitH" | b"/FitBH") => (None, value(2)),
        Some(b"/FitR") => (value(2), value(5)),
        _ => (None, None),
    };
    Some(Destination::Page { page, left, top })
}

/// Where the links of a document can go.
struct Places {
    /// The index of each page, by where its dictionary starts.
    pages: HashMap<usize, usize>,
    names: HashMap<String, Range<usize>>,
}

impl Places {
    fn of(objects: &PdfObjects, pages: &[Range<usize>]) -> Self {
        let mut places = Self {
            pages: pages
                .iter()
                .enumerate()
                .map(|(index, page)| (page.start, index))
                .collect(),
            names: HashMap::new(),
        };
        // Names are in a tree or, in old documents, in a dictionary. A link may have the form of the one and its place be
        // in the other: pdf.js writes them all into a tree.
        if let Some(catalog) = objects.entry_of(&objects.trailer, b"Root") {
            if let Some(tree) = objects
                .entry_of(&catalog, b"Names")
                .and_then(|names| objects.entry_of(&names, b"Dests"))
            {
                places.add_tree(objects, &tree, 0);
            }
            if let Some(dictionary) = objects.entry_of(&catalog, b"Dests") {
                places.add_names(objects, &entries(&objects.bytes, &dictionary).unwrap_or_default());
            }
        }
        places
    }

    fn add_tree(&mut self, objects: &PdfObjects, node: &Range<usize>, depth: usize) {
        if depth > MOST_NESTING {
            return;
        }
        let list = |key: &[u8]| {
            objects
                .entry_of(node, key)
                .and_then(|list| items(&objects.bytes, &list))
                .unwrap_or_default()
        };
        self.add_names(objects, list(b"Names").as_chunks::<2>().0);
        for kid in list(b"Kids").iter().filter_map(|kid| objects.value_of(kid)) {
            self.add_tree(objects, &kid, depth + 1);
        }
    }

    fn add_names(&mut self, objects: &PdfObjects, names: &[[Range<usize>; 2]]) {
        for [name, place] in names {
            let name = objects
                .value_of(name)
                .and_then(|name| name_of_place(&objects.bytes[name]));
            if let (Some(name), Some(place)) = (name, objects.value_of(place)) {
                self.names.entry(name).or_insert(place);
            }
        }
    }
}

/// What a name (`/name`) or a string reads, or `None` for anything else.
fn name_of_place(written: &[u8]) -> Option<String> {
    let Some(name) = written.strip_prefix(b"/") else {
        return (written.starts_with(b"(") || written.starts_with(b"<") && !written.starts_with(b"<<"))
            .then(|| string(written))
            .flatten()
            .map(|name| text(&name));
    };
    let mut out = Vec::new();
    let mut rest = name;
    while let [byte, after @ ..] = rest {
        rest = after;
        out.push(match (byte, after) {
            (b'#', [high, low, after @ ..]) if high.is_ascii_hexdigit() && low.is_ascii_hexdigit() => {
                rest = after;
                let digit = |digit: &u8| char::from(*digit).to_digit(16).unwrap_or_default() as u8;
                digit(high) << 4 | digit(low)
            }
            _ => *byte,
        });
    }
    Some(text(&out))
}

/// The form of an annotation's normal appearance, in the state it is in.
fn appearance_of(objects: &PdfObjects, annotation: &Range<usize>) -> Option<u32> {
    let bytes = &objects.bytes;
    let mut normal = entry(bytes, &objects.entry_of(annotation, b"AP")?, b"N")?;
    let is_form = |value: &Range<usize>| {
        reference(bytes, value).filter(|number| objects.get(*number).is_some_and(|object| object.stream.is_some()))
    };
    if is_form(&normal).is_none() {
        let state = &bytes[objects.entry_of(annotation, b"AS")?];
        normal = entry(bytes, &objects.value_of(&normal)?, state.strip_prefix(b"/")?)?;
    }
    is_form(&normal)
}

/// What brings a form, drawn as its own matrix says, into `place`.
fn placed(objects: &PdfObjects, form: u32, place: [f64; 4]) -> Matrix {
    let own = objects.get(form).map(|object| {
        let matrix = objects
            .entry_of(&object.value, b"Matrix")
            .and_then(|matrix| numbers(objects, &matrix))
            .and_then(|matrix| Matrix::try_from(matrix).ok())
            .unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        let bounds = objects
            .entry_of(&object.value, b"BBox")
            .and_then(|bounds| rectangle(objects, &bounds))
            .unwrap_or_default();
        bounds_of(&matrix, &bounds)
    });
    let [left, bottom, right, top] = own.unwrap_or_default();
    if right <= left || top <= bottom {
        return [1.0, 0.0, 0.0, 1.0, place[0], place[1]];
    }
    let across = (place[2] - place[0]) / (right - left);
    let up = (place[3] - place[1]) / (top - bottom);
    [across, 0.0, 0.0, up, place[0] - left * across, place[1] - bottom * up]
}

/// Whether each layer in the document shows. `known` says so by name, as the numbers are new.
fn layers_of(objects: &PdfObjects, known: &[PdfLayer]) -> Result<BTreeMap<u32, bool>, String> {
    let mut layers = BTreeMap::new();
    if known.is_empty() {
        return Ok(layers);
    }
    let mut shows: HashMap<&str, Option<bool>> = HashMap::new();
    for layer in known {
        shows
            .entry(&layer.name)
            .and_modify(|shows| *shows = shows.filter(|shows| *shows == layer.visible))
            .or_insert(Some(layer.visible));
    }
    for (number, object) in objects.iter() {
        let bytes = &objects.bytes;
        let is_layer = entry(bytes, &object.value, b"Type").is_some_and(|kind| &bytes[kind] == b"/OCG");
        if !is_layer {
            continue;
        }
        let name = objects
            .entry_of(&object.value, b"Name")
            .and_then(|name| string(&bytes[name]))
            .map(|name| text(&name))
            .unwrap_or_default();
        let shows = shows
            .get(&name[..])
            .copied()
            .flatten()
            .ok_or("It is not known which of the document's layers show")?;
        layers.insert(number, shows);
    }
    Ok(layers)
}

fn number(bytes: &[u8], range: &Range<usize>) -> Option<f64> {
    std::str::from_utf8(&bytes[range.clone()])
        .ok()?
        .parse()
        .ok()
        .filter(|value: &f64| value.is_finite())
}

fn numbers(objects: &PdfObjects, list: &Range<usize>) -> Option<Vec<f64>> {
    items(&objects.bytes, list)?
        .iter()
        .map(|item| number(&objects.bytes, &objects.value_of(item)?))
        .collect()
}

/// A rectangle's left, bottom, right and top, which may be written from any corner.
fn rectangle(objects: &PdfObjects, list: &Range<usize>) -> Option<[f64; 4]> {
    let [x1, y1, x2, y2] = <[f64; 4]>::try_from(numbers(objects, list)?).ok()?;
    Some([x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2)])
}

/// The box around a rectangle that `matrix` has moved.
fn bounds_of(matrix: &Matrix, [left, bottom, right, top]: &[f64; 4]) -> [f64; 4] {
    let [a, b, c, d, e, f] = matrix;
    let corners = [(left, bottom), (right, bottom), (left, top), (right, top)]
        .map(|(x, y)| (a * x + c * y + e, b * x + d * y + f));
    corners.iter().fold(
        [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY],
        |bounds, (x, y)| {
            [
                bounds[0].min(*x),
                bounds[1].min(*y),
                bounds[2].max(*x),
                bounds[3].max(*y),
            ]
        },
    )
}

fn written(matrix: &Matrix) -> String {
    matrix.map(|value| format!("{value:.6}")).join(" ")
}

/// The bytes of a PDF string, from how it is written.
fn string(written: &[u8]) -> Option<Vec<u8>> {
    if let Some(digits) = written.strip_prefix(b"<") {
        let digits: Vec<u8> = digits
            .iter()
            .filter_map(|digit| Some(char::from(*digit).to_digit(16)? as u8))
            .collect();
        return Some(
            digits
                .chunks(2)
                .map(|pair| pair[0] << 4 | pair.get(1).copied().unwrap_or(0))
                .collect(),
        );
    }
    let mut rest = written
        .strip_prefix(b"(")?
        .strip_suffix(b")")?
        .iter()
        .copied()
        .peekable();
    let mut out = Vec::new();
    while let Some(byte) = rest.next() {
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        match rest.next()? {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'\r' => {
                rest.next_if_eq(&b'\n');
            }
            b'\n' => {}
            digit @ b'0'..=b'7' => {
                let mut value = u32::from(digit - b'0');
                for _ in 0..2 {
                    if let Some(digit) = rest.next_if(|digit| matches!(digit, b'0'..=b'7')) {
                        value = value * 8 + u32::from(digit - b'0');
                    }
                }
                out.push(value as u8);
            }
            other => out.push(other),
        }
    }
    Some(out)
}

/// What a PDF text string says.
fn text(bytes: &[u8]) -> String {
    /// PDFDocEncoding where it is not Latin-1, from 0x80 on.
    const OWN: &str = "•†‡…—–ƒ⁄‹›−‰„“”‘’‚™ﬁﬂŁŒŠŸŽıłœšž";
    let units = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|pair| unit(*pair)).collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(b"\xfe\xff") {
        return units(rest, u16::from_be_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xff\xfe") {
        return units(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(b"\xef\xbb\xbf") {
        return String::from_utf8_lossy(rest).into_owned();
    }
    bytes
        .iter()
        .map(|byte| match byte {
            0x80..=0x9e => OWN.chars().nth(usize::from(byte - 0x80)).unwrap_or('\u{FFFD}'),
            0xa0 => '€',
            byte => char::from(*byte),
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn deflated(content: &[u8]) -> Vec<u8> {
        let object = packed_stream("", content).unwrap();
        let start = object.windows(7).position(|part| part == b"stream\n").unwrap() + 7;
        object[start..object.len() - b"\nendstream".len()].to_vec()
    }

    /// A document as pdf.js writes one: its table is a stream, and every object in `inside` is in another.
    pub(crate) fn written_document(inside: &[(u32, &str)], streams: &[(u32, &str, &[u8])]) -> Vec<u8> {
        const HOLDER: u32 = 90;
        const TABLE: u32 = 91;
        let mut out = b"%PDF-1.7\n%\xfa\xde\xfa\xce\n".to_vec();
        let mut rows = vec![[0u32; 3]; TABLE as usize + 1];
        let mut head = Vec::new();
        let mut bodies = String::new();
        for (index, (number, body)) in inside.iter().enumerate() {
            head.push(format!("{number} {}", bodies.len()));
            bodies.push_str(body);
            bodies.push('\n');
            rows[*number as usize] = [2, HOLDER, index as u32];
        }
        let head = head.join("\n") + "\n";
        let holder = deflated(format!("{head}{bodies}").as_bytes());
        let holder_entries = format!(
            "/Type /ObjStm /N {} /First {} /Filter /FlateDecode",
            inside.len(),
            head.len()
        );
        for (number, entries, content) in streams
            .iter()
            .copied()
            .chain([(HOLDER, &holder_entries[..], &holder[..])])
        {
            rows[number as usize] = [1, out.len() as u32, 0];
            out.extend_from_slice(
                format!("{number} 0 obj\n<<{entries} /Length {}>> stream\n", content.len()).as_bytes(),
            );
            out.extend_from_slice(content);
            out.extend_from_slice(b"\nendstream\nendobj\n");
        }
        let start = out.len();
        rows[TABLE as usize] = [1, start as u32, 0];
        let table: Vec<u8> = rows
            .iter()
            .flat_map(|[kind, second, third]| {
                let second = second.to_be_bytes();
                [*kind as u8, second[1], second[2], second[3], *third as u8]
            })
            .collect();
        out.extend_from_slice(
            format!(
                "{TABLE} 0 obj\n<< /Size {} /Type /XRef /Root 1 0 R /Index [0 {}] /W [1 3 1] /Length {}>> stream\n",
                rows.len(),
                rows.len(),
                table.len()
            )
            .as_bytes(),
        );
        out.extend_from_slice(&table);
        out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{start}\n%%EOF\n").as_bytes());
        out
    }

    const PAGES: [(u32, &str); 9] = [
        (1, "<< /Type /Catalog /Pages 2 0 R>>"),
        (2, "<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3>>"),
        (
            3,
            "<< /Type /Page /MediaBox [0 0 200 400] /CropBox [10 20 110 220] /Resources 6 0 R /Contents [20 0 R 21 0 R] \
             /Annots [7 0 R 8 0 R 9 0 R]>>",
        ),
        (
            4,
            "<< /Type /Page /MediaBox [0 0 200 100] /Rotate 90 /Resources 6 0 R /Contents 20 0 R>>",
        ),
        (5, "<< /Type /Page /MediaBox [0 0 9 9] /Resources << >>>>"),
        (
            6,
            "<< /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica>>>> /Properties << /L 10 0 R>>>>",
        ),
        (
            7,
            "<< /Subtype /Link /Rect [10 20 60 120] /A << /S /URI /URI (https://example.com/\\(a\\))>>>>",
        ),
        (
            8,
            "<< /Subtype /Widget /F 4 /Rect [20 40 40 60] /AS /On /AP << /N << /On 22 0 R /Off 23 0 R>>>>>>",
        ),
        (9, "<< /Subtype /Widget /F 6 /Rect [20 40 40 60] /AP << /N 23 0 R>>>>"),
    ];

    fn streams() -> Vec<(u32, &'static str, &'static [u8])> {
        vec![
            (20, "", b"BT /F1 9 Tf (one) Tj"),
            (21, "/Filter [/ASCIIHexDecode]", b"28 74776F 29 20 546A 204554>"),
            (22, "/Subtype /Form /BBox [0 0 10 5]", b"on"),
            (23, "/Subtype /Form /BBox [0 0 10 5]", b"off"),
        ]
    }

    fn document() -> Vec<u8> {
        let mut inside = PAGES.to_vec();
        inside.push((10, "<< /Type /OCG /Name (Draft\\227s)>>"));
        written_document(&inside, &streams())
    }

    fn layer(name: &str, visible: bool) -> PdfLayer {
        PdfLayer {
            name: name.to_string(),
            visible,
        }
    }

    fn unpacked(object: &[u8]) -> String {
        let at = object.windows(7).position(|part| part == b"stream\n").unwrap() + 7;
        let mut out = String::new();
        std::io::Read::read_to_string(&mut flate2::read::ZlibDecoder::new(&object[at..]), &mut out).unwrap();
        out
    }

    #[test]
    fn pages_of_a_tab_become_sheets() {
        let document = PdfTabDocument::read(document(), 2, 0, &[layer("DraftŠs", false)]).unwrap();
        assert_eq!(document.page_count(), 2, "the empty page is not one of them");
        let imported = document.import(&[0, 1], 10, (100.0, 100.0), false).unwrap();
        assert_eq!(imported.sizes, vec![(100.0, 100.0); 2]);

        // The first page is cropped to 100 by 200, and so is half as large, in the middle.
        let first = unpacked(&imported.objects[0]);
        assert!(
            first.starts_with(
                "q 0.500000 0.000000 0.000000 0.500000 20.000000 -10.000000 cm 10 20 100 200 re W n /P Do\n"
            ),
            "{first}"
        );
        // The box that is ticked shows as such, brought into its place; the hidden one does not.
        assert!(
            first.contains("q 2.000000 0.000000 0.000000 4.000000 20.000000 40.000000 cm /A0 Do Q"),
            "{first}"
        );
        assert!(!first.contains("/A1"), "{first}");
        // The second one lies on its side.
        let second = unpacked(&imported.objects[1]);
        assert!(
            second.starts_with("q 0.000000 -0.500000 0.500000 0.000000 25.000000 100.000000 cm"),
            "{second}"
        );

        let page = String::from_utf8(imported.objects[2].clone()).unwrap();
        assert!(page.contains("/BBox [10 20 110 220]"), "{page}");
        assert!(page.contains("BT /F1 9 Tf (one) Tj\n(two) Tj ET\n"), "{page}");
        assert!(
            imported
                .objects
                .iter()
                .any(|object| object.ends_with(b"\non\nendstream")),
            "the ticked box is copied"
        );
        assert!(
            !imported
                .objects
                .iter()
                .any(|object| object.ends_with(b"\noff\nendstream"))
        );

        let catalog = String::from_utf8(imported.catalog.clone()).unwrap();
        let layer = catalog.split("/OFF [").nth(1).unwrap().split(' ').next().unwrap();
        let layer: usize = layer.parse().unwrap();
        assert!(String::from_utf8_lossy(&imported.objects[layer - 10]).contains("/OCG"));

        assert_eq!(
            document.links(0, (100.0, 100.0)),
            vec![TabLink {
                x: 25.0,
                y: 50.0,
                width: 25.0,
                height: 50.0,
                target: TabTarget::Address("https://example.com/(a)".to_string())
            }]
        );
    }

    #[test]
    fn links_to_pages_of_the_document_are_found() {
        let mut inside = PAGES.to_vec();
        inside[0].1 =
            "<< /Type /Catalog /Pages 2 0 R /Dests << /ze#64 [3 0 R /XYZ null null null]>> /Names << /Dests 11 0 R>>>>";
        inside[2].1 = "<< /Type /Page /MediaBox [0 0 100 200] /Resources 6 0 R /Contents 20 0 R /Annots [12 0 R 13 0 R 14 0 R \
                       15 0 R 16 0 R 17 0 R]>>";
        inside[3].1 = "<< /Type /Page /MediaBox [0 0 100 100] /Resources 6 0 R /Contents 20 0 R>>";
        inside.extend([
            (10, "<< /Type /OCG /Name (Drafts)>>"),
            (11, "<< /Kids [18 0 R 19 0 R]>>"),
            (12, "<< /Subtype /Link /Rect [0 0 10 10] /Dest [4 0 R /XYZ 0 75 0]>>"),
            (
                13,
                "<< /Subtype /Link /Rect [0 0 10 10] /A << /S /GoTo /D (chapter)>>>>",
            ),
            (14, "<< /Subtype /Link /Rect [0 0 10 10] /A << /S /GoTo /D /Old>>>>"),
            (15, "<< /Subtype /Link /Rect [0 0 10 10] /Dest <7A6564>>>"),
            (16, "<< /Subtype /Link /Rect [0 0 10 10] /Dest (nowhere)>>"),
            (
                17,
                "<< /Subtype /Link /Rect [0 0 10 10] /A << /S /GoToR /D [0 /Fit]>>>>",
            ),
            (
                18,
                "<< /Limits [(a) (d)] /Names [(chapter) << /D [4 0 R /FitH 50]>> <FEFF004F006C0064> [4 0 R /Fit]]>>",
            ),
            (19, "<< /Limits [(e) (zoo)] /Names [(zoo) [4 0 R]]>>"),
        ]);
        let document = PdfTabDocument::read(written_document(&inside, &streams()), 2, 0, &[]).unwrap();
        let targets: Vec<TabTarget> = document
            .links(0, (100.0, 200.0))
            .into_iter()
            .map(|link| link.target)
            .collect();
        let page = |page, y| TabTarget::Page { page, y };
        assert_eq!(targets, [page(1, 25.0), page(1, 50.0), page(1, 0.0), page(0, 0.0)]);
    }

    #[test]
    fn a_tab_in_black_and_white_keeps_its_pages() {
        let document = PdfTabDocument::read(document(), 2, 0, &[]).unwrap();
        let imported = document.import(&[1], 1, (100.0, 100.0), true).unwrap();
        let sheet = unpacked(&imported.objects[0]);
        assert!(sheet.starts_with("q 1 1 1 rg 0 0 100 100 re f Q\nq "), "{sheet}");
        assert!(sheet.ends_with("/Gray gs 1 1 1 rg 0 0 100 100 re f\n"), "{sheet}");
        assert!(String::from_utf8_lossy(&imported.objects[0]).contains("/BM /Color"));
        assert!(imported.catalog.is_empty(), "the document says nothing of its layers");
    }

    #[test]
    fn what_only_pictures_show_is_an_error() {
        let read = |bytes, layers: &[PdfLayer]| PdfTabDocument::read(bytes, 2, 0, layers).map(|_| ());
        assert!(read(document(), &[layer("Another", false)]).is_err());
        assert!(read(document(), &[layer("DraftŠs", false), layer("DraftŠs", true)]).is_err());
        assert!(PdfTabDocument::read(document(), 3, 0, &[]).is_err());
        let mut inside = PAGES.to_vec();
        inside[7].1 = "<< /Subtype /Square /F 4 /Rect [20 40 40 60]>>";
        assert!(read(written_document(&inside, &streams()), &[]).is_err());
        let whole = document();
        for end in (0..whole.len()).step_by(37) {
            assert!(read(whole[..end].to_vec(), &[]).is_err());
        }
    }

    #[test]
    fn strings_are_read_as_they_are_written() {
        assert_eq!(string(b"(a\\(b\\)\\\\\\101\\7z\\\nc)").unwrap(), b"a(b)\\A\x07zc");
        assert_eq!(string(b"<41 4>").unwrap(), b"A@");
        assert_eq!(text(b"\xfe\xff\x65\xe5\x00a"), "日a");
        assert_eq!(text(b"caf\xe9 \x84 \xa0"), "café — €");
    }
}
