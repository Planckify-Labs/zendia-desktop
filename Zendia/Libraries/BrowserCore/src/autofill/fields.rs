// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! Which fields of a form are an address or a card.
//!
//! A port of Firefox 160's form autofill, which the old Zendia used: `FormAutofillHeuristics.sys.mjs` (a kind for
//! each field, corrected by the fields around it) and `FormAutofillSection.sys.mjs` (fields grouped into sections,
//! and which sections count). The regular expressions are in `field_rules.rs`.
//!
//! A kind that was only guessed proves little: many search boxes, filters and comment fields match some rule. So a
//! guessed address counts only when its form has at least [`ADDRESS_MIN_FIELDS`] different kinds, and a guessed card
//! only when a clear card number stands with a name or an expiry date. A kind the page names in `autocomplete`
//! always counts.
//!
//! Left out: passports, the ML model (off by default), and Fathom, the model that tells card numbers apart. Its place
//! is taken by [`field_rules::CARD_NUMBER_SURE_RULE`].

use super::field_rules::{self, LABEL_RULE_SETS, LOOKUP_RULE, RULE_ORDER, RULE_SETS, RuleSet};
use super::{ADDRESS_MIN_FIELDS, FieldKind};
use regex::Regex;
use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;
use zendia_automation::PageField;

/// A field of a [`FormSection`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormField {
    pub field_ref: u64,
    pub kind: FieldKind,
    /// 1 to 4 for a card number split over four fields, else 0.
    pub part: u8,
    /// Searches for an address instead of holding one.
    lookup: bool,
    visible: bool,
}

/// Fields that together are one address or one card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormSection {
    pub card: bool,
    pub fields: Vec<FormField>,
}

impl FormSection {
    pub fn field(&self, field_ref: u64) -> Option<&FormField> {
        self.fields.iter().find(|field| field.field_ref == field_ref)
    }

    /// The fields a saved record goes into.
    pub fn fields_to_fill(&self) -> Vec<FormField> {
        self.fields.iter().filter(|field| self.fills(field)).cloned().collect()
    }

    /// `FormAutofillSection.shouldAutofillField`.
    fn fills(&self, field: &FormField) -> bool {
        if field.kind == FieldKind::CcCsc {
            return false;
        }
        if !field.visible {
            return !self
                .fields
                .iter()
                .any(|other| other.kind == field.kind && other.visible);
        }
        if field.lookup {
            let same: &[FieldKind] = if STREET.contains(&field.kind) {
                &STREET
            } else {
                &[FieldKind::PostalCode]
            };
            return !self
                .fields
                .iter()
                .any(|other| same.contains(&other.kind) && other.visible && !other.lookup);
        }
        true
    }
}

const STREET: [FieldKind; 4] = [
    FieldKind::StreetAddress,
    FieldKind::AddressLine1,
    FieldKind::AddressLine2,
    FieldKind::AddressLine3,
];

const EXPIRY: [FieldKind; 3] = [FieldKind::CcExp, FieldKind::CcExpMonth, FieldKind::CcExpYear];

const CARD_NAMES: [FieldKind; 4] = [
    FieldKind::CcName,
    FieldKind::CcGivenName,
    FieldKind::CcAdditionalName,
    FieldKind::CcFamilyName,
];

/// The addresses and cards among a form's `fields`, which are in document order.
pub fn sections(fields: &[PageField]) -> Vec<FormSection> {
    let mut form = Form {
        fields: fields.iter().map(Found::infer).collect(),
        at: 0,
    };
    form.correct_names_and_phones();
    form.correct_the_rest();
    let mut sections = Vec::new();
    for card in [false, true] {
        let of_type: Vec<&Found> = form
            .fields
            .iter()
            .filter(|found| found.kind.is_some_and(|kind| kind.is_card() == card))
            .collect();
        for section in group(&of_type) {
            let valid = if card { is_card(&section) } else { is_address(&section) };
            if valid {
                sections.push(FormSection {
                    card,
                    fields: section.iter().filter_map(|found| found.form_field()).collect(),
                });
            }
        }
    }
    sections
}

/// Whether a field asks for a card's security code, which is never kept, whatever form it is in.
pub fn is_security_code(field: &PageField) -> bool {
    let found = Found::infer(field);
    found.kind == Some(FieldKind::CcCsc)
}

/// `FormAutofillUtils.isValidSection`.
fn is_address(section: &[&Found]) -> bool {
    section.iter().any(|found| found.reason == Reason::Autocomplete)
        || section
            .iter()
            .filter_map(|found| found.kind)
            .collect::<BTreeSet<_>>()
            .len()
            >= ADDRESS_MIN_FIELDS
}

/// `FormAutofillCreditCardSection.isValidSection`.
fn is_card(section: &[&Found]) -> bool {
    let with = |kinds: &[FieldKind]| {
        section
            .iter()
            .rev()
            .find(|found| found.kind.is_some_and(|kind| kinds.contains(&kind)))
    };
    let number = with(&[FieldKind::CcNumber]);
    let name = with(&CARD_NAMES);
    let expiry = with(&EXPIRY);
    [number, name, expiry]
        .into_iter()
        .flatten()
        .any(|found| found.reason == Reason::Autocomplete)
        || (number.is_some_and(|found| found.firm) && (name.is_some() || expiry.is_some()))
}

/// `FormAutofillSection.groupFields`: a new section starts at another section name, or where a kind comes again.
fn group<'a, 'f>(fields: &[&'a Found<'f>]) -> Vec<Vec<&'a Found<'f>>> {
    let mut seen = BTreeSet::new();
    let repeated = fields
        .iter()
        .filter(|found| !seen.insert(found.kind) && found.visible())
        .count();
    // One field that comes twice (a repeated email) does not make a second section.
    let one_section = repeated <= 1 && fields.iter().all(|found| found.section.is_empty());
    let mut sections: Vec<(String, Vec<&Found>)> = Vec::new();
    for &found in fields {
        let candidate = if found.section.is_empty() {
            sections.len().checked_sub(1)
        } else {
            sections
                .iter()
                .rposition(|(name, _)| name.is_empty() || *name == found.section)
        };
        match candidate {
            Some(index) if one_section || !starts_again(&sections[index].1, found) => {
                let (name, members) = &mut sections[index];
                if name.is_empty() {
                    name.clone_from(&found.section);
                }
                members.push(found);
            }
            _ => sections.push((found.section.clone(), vec![found])),
        }
    }
    sections.into_iter().map(|(_, members)| members).collect()
}

/// Whether `found` repeats a field of the section in a way that means another section begins.
fn starts_again(members: &[&Found], found: &Found) -> bool {
    let is_name = |kind: Option<FieldKind>| {
        matches!(
            kind,
            Some(FieldKind::Name | FieldKind::GivenName | FieldKind::AdditionalName | FieldKind::FamilyName)
        )
    };
    let Some(first) = members
        .iter()
        .position(|other| other.kind == found.kind && other.visible() && found.visible() && !other.lookup)
    else {
        return false;
    };
    if members.last().is_some_and(|last| last.kind == found.kind) {
        return false;
    }
    !(is_name(found.kind) && members[first..].iter().all(|other| is_name(other.kind)))
}

/// How a field's kind was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reason {
    /// The page says so.
    Autocomplete,
    /// A rule matched, or none did.
    Rule,
    /// The fields around it say so.
    Neighbours,
}

/// A field with the kind found for it so far (Firefox's `FieldDetail`).
#[derive(Clone, Debug)]
struct Found<'f> {
    field: &'f PageField,
    texts: Texts,
    kind: Option<FieldKind>,
    /// A card field's kind if it is part of an address instead.
    address_kind: Option<FieldKind>,
    reason: Reason,
    /// Found by something surer than the general rules.
    firm: bool,
    section: String,
    lookup: bool,
    part: u8,
}

/// What a field is called, lowercase.
#[derive(Clone, Debug)]
struct Texts {
    names: Vec<String>,
    labels: Vec<String>,
}

impl Texts {
    fn any(&self, rule: &Regex) -> bool {
        self.names.iter().chain(&self.labels).any(|text| matches(rule, text))
    }
}

/// `FormAutofillHeuristics.testRegex`: a match inside a capture group is one the rule excludes.
fn matches(rule: &Regex, text: &str) -> bool {
    rule.is_match(text)
        && rule
            .captures_iter(text)
            .any(|found| !found[0].is_empty() && found.iter().skip(1).all(|excluded| excluded.is_none()))
}

type Rules = HashMap<FieldKind, Regex>;

fn compile(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a field rule is a valid regular expression")
}

fn compile_sets(sets: &[RuleSet]) -> Rules {
    let mut patterns: HashMap<FieldKind, Vec<&str>> = HashMap::new();
    for (kind, pattern) in sets.iter().copied().flatten() {
        patterns.entry(*kind).or_default().push(pattern);
    }
    patterns
        .into_iter()
        .map(|(kind, patterns)| (kind, compile(&patterns.join("|"))))
        .collect()
}

static RULES: LazyLock<Rules> = LazyLock::new(|| compile_sets(RULE_SETS));
static LABEL_RULES: LazyLock<Rules> = LazyLock::new(|| compile_sets(LABEL_RULE_SETS));
static LOOKUP: LazyLock<Regex> = LazyLock::new(|| compile(LOOKUP_RULE));
static CARD_NUMBER_SURE: LazyLock<Regex> = LazyLock::new(|| compile(field_rules::CARD_NUMBER_SURE_RULE));
static EXTENSION: LazyLock<Regex> = LazyLock::new(|| compile("\\bext|ext\\b|extension|ramal"));

/// The kinds a rule may find for an element of this type (`_getPossibleFieldNames`), cards first.
fn possible_kinds(input_type: &str) -> impl Iterator<Item = FieldKind> + use<> {
    let allowed: Option<&'static [FieldKind]> = match input_type {
        "search" => Some(&[
            FieldKind::AddressLevel1,
            FieldKind::AddressLevel2,
            FieldKind::AddressLine1,
            FieldKind::AddressLine2,
            FieldKind::AddressLine3,
            FieldKind::StreetAddress,
            FieldKind::PostalCode,
        ]),
        "select" => Some(&[
            FieldKind::AddressLevel1,
            FieldKind::AddressLevel2,
            FieldKind::Country,
            FieldKind::CcExpMonth,
            FieldKind::CcExpYear,
            FieldKind::CcExp,
            FieldKind::CcType,
            FieldKind::TelCountryCode,
        ]),
        "textarea" => Some(&[FieldKind::StreetAddress]),
        _ => None,
    };
    let of_type = |card: bool| RULE_ORDER.iter().copied().filter(move |kind| kind.is_card() == card);
    of_type(true)
        .chain(of_type(false))
        .filter(move |kind| allowed.is_none_or(|allowed| allowed.contains(kind)))
}

/// `_findMatchedFieldNames`: the first card kind and the first address kind the rules find, label rules last.
fn matched_kinds(texts: &Texts, kinds: impl Iterator<Item = FieldKind> + Clone) -> Vec<FieldKind> {
    let mut found: Vec<FieldKind> = Vec::new();
    for labels_only in [false, true] {
        for kind in kinds.clone() {
            if found.iter().any(|other| other.is_card() == kind.is_card()) {
                continue;
            }
            let hit = if labels_only {
                LABEL_RULES
                    .get(&kind)
                    .is_some_and(|rule| texts.labels.iter().any(|label| matches(rule, label)))
            } else {
                RULES.get(&kind).is_some_and(|rule| texts.any(rule))
            };
            if hit {
                found.push(kind);
            }
        }
    }
    found
}

impl<'f> Found<'f> {
    /// `inferFieldInfo` and `parseAdditionalAttributes`.
    fn infer(field: &'f PageField) -> Self {
        let lower = |texts: &[String]| {
            texts
                .iter()
                // Turkish "İ" becomes "i" and a loose dot.
                .map(|text| text.trim().to_lowercase().replace('\u{307}', ""))
                .filter(|text| !text.is_empty())
                .collect()
        };
        let mut found = Self {
            field,
            texts: Texts {
                names: lower(&field.names),
                labels: lower(&field.labels),
            },
            kind: None,
            address_kind: None,
            reason: Reason::Rule,
            firm: false,
            section: String::new(),
            lookup: false,
            part: 0,
        };
        found.infer_kind();
        found.lookup = found
            .kind
            .is_some_and(|kind| STREET.contains(&kind) || kind == FieldKind::PostalCode)
            && found.texts.any(&LOOKUP);
        found
    }

    fn infer_kind(&mut self) {
        match Autocomplete::parse(&self.field.autocomplete) {
            Autocomplete::Field { kind, section } => {
                self.kind = kind;
                self.section = section;
                self.reason = Reason::Autocomplete;
                self.firm = true;
                return;
            }
            Autocomplete::Unknown => {}
        }
        let input_type = self.field.input_type.as_str();
        let kinds: Vec<FieldKind> = possible_kinds(input_type).collect();
        if input_type == "email" {
            self.kind = Some(FieldKind::Email);
            return;
        }
        if let Some(kind) = FieldKind::from_token(&self.field.select_kind) {
            self.kind = Some(kind);
            self.firm = true;
            return;
        }
        if kinds.contains(&FieldKind::CcNumber) && self.texts.any(&CARD_NUMBER_SURE) {
            self.kind = Some(FieldKind::CcNumber);
            self.firm = true;
            return;
        }
        let matched = matched_kinds(&self.texts, kinds.into_iter());
        self.kind = matched.first().copied();
        self.address_kind = matched.get(1).copied();
        // Some sites use `tel` for its number keys (a postal code), so it is the last thing to go by.
        if self.kind.is_none() && input_type == "tel" {
            self.kind = Some(FieldKind::Tel);
        }
    }

    fn visible(&self) -> bool {
        self.field.visible
    }

    fn is_select(&self) -> bool {
        self.field.input_type == "select"
    }

    fn could_be(&self, kind: FieldKind) -> bool {
        !matched_kinds(&self.texts, std::iter::once(kind)).is_empty()
    }

    fn form_field(&self) -> Option<FormField> {
        Some(FormField {
            field_ref: self.field.field_ref,
            kind: self.kind?,
            part: self.part,
            lookup: self.lookup,
            visible: self.visible(),
        })
    }
}

/// What a field's `autocomplete` says.
enum Autocomplete {
    /// Nothing that names a field: the rules decide.
    Unknown,
    /// A field, with no kind when it is none we save (`username`, `one-time-code`).
    Field { kind: Option<FieldKind>, section: String },
}

impl Autocomplete {
    fn parse(value: &str) -> Self {
        let value = value.to_ascii_lowercase();
        let mut tokens: Vec<&str> = value.split_whitespace().collect();
        if tokens.len() > 1 && tokens.last() == Some(&"webauthn") {
            tokens.pop();
        }
        let Some(name) = tokens.pop() else {
            return Self::Unknown;
        };
        let kind = FieldKind::from_token(name);
        if kind.is_none() && !OTHER_AUTOCOMPLETE.contains(&name) {
            return Self::Unknown;
        }
        let section = tokens
            .iter()
            .find(|token| token.starts_with("section-"))
            .or_else(|| tokens.iter().find(|token| matches!(**token, "shipping" | "billing")))
            .map(ToString::to_string)
            .unwrap_or_default();
        Self::Field { kind, section }
    }
}

/// HTML's other autofill field names.
const OTHER_AUTOCOMPLETE: &[&str] = &[
    "bday",
    "bday-day",
    "bday-month",
    "bday-year",
    "current-password",
    "honorific-prefix",
    "honorific-suffix",
    "impp",
    "language",
    "new-password",
    "nickname",
    "one-time-code",
    "organization-title",
    "photo",
    "sex",
    "transaction-amount",
    "transaction-currency",
    "url",
    "username",
];

/// A form's fields and the one being looked at (Firefox's `FieldScanner`).
struct Form<'f> {
    fields: Vec<Found<'f>>,
    at: usize,
}

impl Form<'_> {
    fn kind(&self, index: usize) -> Option<FieldKind> {
        self.fields.get(index)?.kind
    }

    fn kind_before(&self, index: usize) -> Option<FieldKind> {
        self.kind(index.checked_sub(1)?)
    }

    fn set(&mut self, index: usize, kind: Option<FieldKind>) {
        if self
            .fields
            .get(index)
            .is_some_and(|found| found.reason != Reason::Autocomplete)
        {
            self.force(index, kind);
        }
    }

    /// [`Self::set`], also over what `autocomplete` says.
    fn force(&mut self, index: usize, kind: Option<FieldKind>) {
        if let Some(found) = self.fields.get_mut(index)
            && found.kind != kind
        {
            found.kind = kind;
            found.reason = Reason::Neighbours;
        }
    }

    /// How many fields from the current one on are of `kinds`.
    fn run_of(&self, kinds: &[FieldKind]) -> usize {
        self.fields[self.at..]
            .iter()
            .take_while(|found| found.kind.is_some_and(|kind| kinds.contains(&kind)))
            .count()
    }

    fn has_visible(&self, kind: FieldKind) -> bool {
        self.fields
            .iter()
            .any(|found| found.visible() && found.kind == Some(kind))
    }

    /// `parseAndUpdateFieldNamesContent`.
    fn correct_names_and_phones(&mut self) {
        self.at = 0;
        while self.at < self.fields.len() {
            if !self.correct_repeated_name() && !self.correct_phone() {
                self.at += 1;
            }
        }
    }

    /// `parseAndUpdateFieldNamesParent`.
    fn correct_the_rest(&mut self) {
        self.at = 0;
        while self.at < self.fields.len() {
            self.prefer_type_of_previous();
            self.correct_house_number();
            if !(self.correct_name()
                || self.correct_street()
                || self.correct_city()
                || self.correct_expiry()
                || self.correct_card_name()
                || self.correct_card_number())
            {
                self.at += 1;
            }
        }
    }

    /// `_parseNameFieldsContent`: two first names or two last names in a row.
    fn correct_repeated_name(&mut self) -> bool {
        let at = self.at;
        let kind = self.kind(at);
        let other = match kind {
            Some(FieldKind::GivenName) => FieldKind::FamilyName,
            Some(FieldKind::FamilyName) => FieldKind::GivenName,
            _ => return false,
        };
        if self.kind_before(at) != kind {
            return false;
        }
        if self.fields[at].could_be(other) {
            self.set(at, Some(other));
        } else if self.fields[at - 1].could_be(other) {
            self.set(at - 1, Some(other));
        } else if self
            .fields
            .iter()
            .filter(|found| found.visible() && found.kind == Some(other))
            .count()
            == 1
        {
            self.set(at, Some(FieldKind::AdditionalName));
        }
        self.at += 1;
        true
    }

    /// `_parsePhoneFields`: a number split over several fields.
    fn correct_phone(&mut self) -> bool {
        // Each part with the most characters its field may take; 0 for any.
        const SPLITS: [&[(FieldKind, u32)]; 2] = [
            &[
                (FieldKind::TelCountryCode, 3),
                (FieldKind::TelAreaCode, 3),
                (FieldKind::TelLocalPrefix, 3),
                (FieldKind::TelLocalSuffix, 4),
            ],
            &[
                (FieldKind::TelAreaCode, 0),
                (FieldKind::TelLocalPrefix, 3),
                (FieldKind::TelLocalSuffix, 4),
            ],
        ];
        let start = self.at;
        // Firefox also takes fields with no `maxlength` for parts; those are as often a home, work and mobile number.
        let split = SPLITS.iter().find(|parts| {
            parts.iter().enumerate().all(|(index, (_, length))| {
                self.fields.get(start + index).is_some_and(|found| {
                    found.kind == Some(FieldKind::Tel)
                        && found.reason != Reason::Autocomplete
                        && (*length == 0 || found.field.max_length.is_some_and(|max| (1..=*length).contains(&max)))
                })
            })
        });
        if let Some(parts) = split {
            for (kind, _) in *parts {
                self.set(self.at, Some(*kind));
                self.at += 1;
            }
        }
        if let Some(found) = self.fields.get(self.at) {
            let previous = self.kind_before(self.at);
            if previous == Some(FieldKind::TelCountryCode) && found.kind == Some(FieldKind::Tel) {
                self.at += 1;
            } else if previous.is_some_and(FieldKind::is_phone) && found.texts.any(&EXTENSION) {
                self.set(self.at, Some(FieldKind::TelExtension));
                self.at += 1;
            }
        }
        self.at != start
    }

    /// `_checkForAlternateField`: a field that could be of a card or an address goes with the field before it.
    fn prefer_type_of_previous(&mut self) {
        let Some(previous) = self.at.checked_sub(1) else {
            return;
        };
        let previous_is_card = self.kind(previous).is_some_and(FieldKind::is_card);
        let found = &mut self.fields[self.at];
        if found.address_kind.is_some() && found.kind.is_some_and(FieldKind::is_card) != previous_is_card {
            found.kind = found.address_kind;
            found.reason = Reason::Neighbours;
        }
    }

    /// `_parseNameFields`: "name" beside a first or last name is the other one (French "nom", German "Name").
    fn correct_name(&mut self) -> bool {
        let run = self.run_of(&[FieldKind::Name, FieldKind::GivenName, FieldKind::FamilyName]);
        if run != 2 {
            return false;
        }
        let pair = [self.at, self.at + 1];
        let Some(&name) = pair.iter().rev().find(|i| self.kind(**i) == Some(FieldKind::Name)) else {
            return false;
        };
        let has = |kind| pair.iter().any(|i| self.kind(*i) == Some(kind));
        let kind = if has(FieldKind::GivenName) {
            FieldKind::FamilyName
        } else if has(FieldKind::FamilyName) {
            FieldKind::GivenName
        } else {
            return false;
        };
        self.set(name, Some(kind));
        self.at += 2;
        true
    }

    /// `_parseHouseNumberFields`: a house number with no street field is the street field.
    fn correct_house_number(&mut self) {
        if self.kind(self.at) == Some(FieldKind::HouseNumber)
            && self.kind(self.at + 1) != Some(FieldKind::HouseSuffix)
            && !self
                .fields
                .iter()
                .any(|found| matches!(found.kind, Some(FieldKind::AddressLine1 | FieldKind::StreetAddress)))
        {
            self.set(self.at, Some(FieldKind::StreetAddress));
        }
    }

    /// `_parseStreetAddressFields`: which line of the address each street field is.
    fn correct_street(&mut self) -> bool {
        let mut streets = Vec::new();
        let mut house_numbers = Vec::new();
        let mut end = self.at;
        while let Some(found) = self.fields.get(end) {
            if found.kind == Some(FieldKind::HouseNumber)
                || (found.reason == Reason::Rule && found.address_kind == Some(FieldKind::HouseNumber))
            {
                house_numbers.push(end);
            } else if !found.kind.is_some_and(|kind| STREET.contains(&kind)) {
                break;
            } else if !found.lookup {
                streets.push(end);
            }
            end += 1;
        }
        let by_page = |form: &Self, index: usize| form.fields[index].reason == Reason::Autocomplete;
        match streets.as_slice() {
            [] => return false,
            [only] => {
                if !by_page(self, *only)
                    && matches!(
                        self.kind(*only),
                        Some(FieldKind::AddressLine2 | FieldKind::AddressLine3)
                    )
                    && !self.street_came_before()
                    && !self
                        .fields
                        .iter()
                        .any(|found| found.visible() && found.kind == Some(FieldKind::AddressLine1) && found.lookup)
                {
                    self.set(*only, Some(FieldKind::AddressLine1));
                }
            }
            [first, second] => {
                if !by_page(self, *first) {
                    self.set(*first, Some(FieldKind::AddressLine1));
                } else if self.kind(*first) == Some(FieldKind::StreetAddress)
                    && (self.kind(*second) == Some(FieldKind::AddressLine2) || !by_page(self, *second))
                {
                    self.force(*first, Some(FieldKind::AddressLine1));
                }
                self.set(*second, Some(FieldKind::AddressLine2));
            }
            [first, second, third, ..] => {
                self.set(*first, Some(FieldKind::AddressLine1));
                self.set(*second, Some(FieldKind::AddressLine2));
                self.set(*third, Some(FieldKind::AddressLine3));
            }
        }
        for index in house_numbers {
            self.set(index, Some(FieldKind::HouseNumber));
        }
        self.at = end;
        true
    }

    /// Whether the address before the current field has its street already.
    fn street_came_before(&self) -> bool {
        for found in self.fields[..self.at].iter().rev() {
            match found.kind {
                Some(FieldKind::StreetAddress | FieldKind::AddressLine1 | FieldKind::HouseNumber) => return true,
                Some(
                    FieldKind::AddressLevel1
                    | FieldKind::AddressLevel2
                    | FieldKind::AddressLevel3
                    | FieldKind::PostalCode
                    | FieldKind::Organization,
                ) => {}
                _ => return false,
            }
        }
        false
    }

    /// `_parseAddressFields`: a suburb with no city is the city; an unnamed list beside the city is the state.
    fn correct_city(&mut self) -> bool {
        let at = self.at;
        let mut done = false;
        if self.kind(at) == Some(FieldKind::AddressLevel3) && !self.has_visible(FieldKind::AddressLevel2) {
            self.set(at, Some(FieldKind::AddressLevel2));
            done = true;
        }
        if self.kind(at) == Some(FieldKind::AddressLevel2) && !self.has_visible(FieldKind::AddressLevel1) {
            let unnamed_list = |found: Option<&Found>| found.is_some_and(|f| f.kind.is_none() && f.is_select());
            if at > 0 && unnamed_list(self.fields.get(at - 1)) {
                self.set(at - 1, Some(FieldKind::AddressLevel1));
                self.at += 1;
                return true;
            }
            if unnamed_list(self.fields.get(at + 1)) {
                self.set(at + 1, Some(FieldKind::AddressLevel1));
                self.at += 2;
                return true;
            }
            done = true;
        }
        if done {
            self.at += 1;
        }
        done
    }

    /// The card kinds of the fields right before the current one.
    fn card_kinds_before(&self) -> Vec<FieldKind> {
        self.fields[..self.at]
            .iter()
            .rev()
            .map_while(|found| found.kind.filter(|kind| kind.is_card()))
            .collect()
    }

    /// `_parseCreditCardExpiryFields`: expiry fields count only after a card's number or name.
    fn correct_expiry(&mut self) -> bool {
        let run = self.run_of(&EXPIRY);
        if run == 0 {
            return false;
        }
        let kinds: Vec<Option<FieldKind>> = (self.at..self.at + run).map(|index| self.kind(index)).collect();
        if kinds == [Some(FieldKind::CcExp)] || kinds == [Some(FieldKind::CcExpMonth), Some(FieldKind::CcExpYear)] {
            self.at += run;
            return true;
        }
        let before = self.card_kinds_before();
        if before
            .iter()
            .any(|kind| matches!(kind, FieldKind::CcNumber | FieldKind::CcName))
            && !before.iter().any(|kind| EXPIRY.contains(kind))
        {
            if run == 1 {
                self.set(self.at, Some(FieldKind::CcExp));
            } else if run == 2 {
                self.set(self.at, Some(FieldKind::CcExpMonth));
                self.set(self.at + 1, Some(FieldKind::CcExpYear));
            }
            self.at += run;
            return true;
        }
        for index in self.at..self.at + run {
            self.set(index, None);
        }
        false
    }

    /// `_parseCreditCardNameFields`: a name among a card's fields is the name on the card.
    fn correct_card_name(&mut self) -> bool {
        let run = self.run_of(&[
            FieldKind::Name,
            FieldKind::GivenName,
            FieldKind::AdditionalName,
            FieldKind::FamilyName,
        ]);
        if run == 0 {
            return false;
        }
        let nameless = |kinds: &[FieldKind]| {
            kinds.contains(&FieldKind::CcNumber) && !kinds.iter().any(|kind| CARD_NAMES.contains(kind))
        };
        let before = self.card_kinds_before();
        let after: Vec<FieldKind> = self.fields[self.at + run..]
            .iter()
            .map_while(|found| found.kind.filter(|kind| kind.is_card() && found.firm))
            .collect();
        let is_last = self.at + 1 >= self.fields.len();
        if !(nameless(&before) && (is_last || !before.contains(&FieldKind::CcCsc)) || nameless(&after)) {
            return false;
        }
        for index in self.at..self.at + run {
            let kind = match self.kind(index) {
                _ if run == 1 => FieldKind::CcName,
                Some(FieldKind::GivenName) => FieldKind::CcGivenName,
                Some(FieldKind::AdditionalName) => FieldKind::CcAdditionalName,
                Some(FieldKind::FamilyName) => FieldKind::CcFamilyName,
                _ => FieldKind::CcName,
            };
            self.set(index, Some(kind));
        }
        self.at += run;
        true
    }

    /// `_parseCreditCardNumberFields`: four number fields in a row are one number.
    fn correct_card_number(&mut self) -> bool {
        const PARTS: usize = 4;
        let run = self.run_of(&[FieldKind::CcNumber]);
        if run == 0 {
            return false;
        }
        let fields = &mut self.fields[self.at..self.at + run];
        if fields.iter().all(|found| found.visible()) {
            if run != PARTS {
                return false;
            }
            for (part, found) in (1..).zip(fields) {
                found.part = part;
            }
        }
        self.at += run;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A visible text field with this name and label.
    fn field(field_ref: u64, name: &str, label: &str) -> PageField {
        PageField {
            field_ref,
            field_name: name.into(),
            names: vec![name.into()],
            labels: vec![label.into()],
            input_type: "text".into(),
            visible: true,
            ..PageField::default()
        }
    }

    fn form(fields: &[(&str, &str)]) -> Vec<PageField> {
        (1..)
            .zip(fields)
            .map(|(i, (name, label))| field(i, name, label))
            .collect()
    }

    fn kinds(fields: &[PageField]) -> Vec<Vec<FieldKind>> {
        sections(fields)
            .iter()
            .map(|section| section.fields.iter().map(|field| field.kind).collect())
            .collect()
    }

    #[test]
    fn search_boxes_are_no_address() {
        // YouTube in Indonesian: "Telusuri" (search) starts with "tel".
        let youtube = PageField {
            autocomplete: "off".into(),
            names: vec!["".into(), "search_query".into(), "Telusuri".into()],
            ..field(1, "search_query", "Telusuri")
        };
        assert_eq!(Found::infer(&youtube).kind, None);
        assert!(sections(&[youtube]).is_empty());
        // One field that does match a rule is not a form either.
        for (name, label) in [
            ("tel", "Telephone"),
            ("q", "Search by city"),
            ("message", "Message"),
            ("company", ""),
        ] {
            assert!(sections(&[field(1, name, label)]).is_empty(), "{name}");
        }
        let filters = form(&[("search", "Search"), ("city", "City"), ("country", "Country")]);
        assert!(sections(&filters).is_empty());
    }

    #[test]
    fn words_inside_other_words_do_not_count() {
        for name in ["hotel", "captcha", "Telusuri", "search_query", "caption", "username"] {
            assert_eq!(Found::infer(&field(1, name, "")).kind, None, "{name}");
        }
    }

    #[test]
    fn guessed_fields_need_a_form_of_three_kinds() {
        use FieldKind::*;
        let address = form(&[
            ("fname", "First name"),
            ("lname", "Last name"),
            ("addr", "Street address"),
            ("addr_extra", "Apartment, suite"),
            ("town", "City"),
            ("zip", "ZIP code"),
            ("phone", "Phone"),
        ]);
        assert_eq!(
            kinds(&address),
            [[
                GivenName,
                FamilyName,
                AddressLine1,
                AddressLine2,
                AddressLevel2,
                PostalCode,
                Tel
            ]]
        );
        let indonesian = form(&[
            ("a", "Nama lengkap"),
            ("b", "Nomor HP"),
            ("c", "Alamat lengkap"),
            ("d", "Kota"),
            ("e", "Kode pos"),
            ("f", "Nomor KTP"),
        ]);
        assert_eq!(
            kinds(&indonesian),
            [[Name, Tel, AddressLine1, AddressLevel2, PostalCode]]
        );
    }

    #[test]
    fn what_the_page_says_always_counts() {
        let mut email = field(1, "x", "");
        email.autocomplete = "section-a shipping email".into();
        assert_eq!(kinds(&[email.clone()]), [[FieldKind::Email]]);
        email.autocomplete = "username".into();
        email.names = vec!["email".into()];
        assert!(sections(&[email]).is_empty());
    }

    #[test]
    fn shipping_and_billing_are_filled_apart() {
        let part = |from: u64, name: &str| {
            ["name", "street-address", "postal-code"]
                .iter()
                .zip(from..)
                .map(|(token, i)| PageField {
                    autocomplete: format!("{name} {token}"),
                    ..field(i, "", "")
                })
                .collect::<Vec<_>>()
        };
        let both = [part(1, "shipping"), part(4, "billing")].concat();
        let found = sections(&both);
        assert_eq!(found.len(), 2);
        assert!(found[0].field(3).is_some() && found[0].field(4).is_none());
        assert_eq!(found[1].fields_to_fill().len(), 3);
    }

    #[test]
    fn a_field_that_looks_an_address_up_is_not_filled() {
        let fields = form(&[
            ("lookup", "Search for your street address"),
            ("name", "Full name"),
            ("street", "Street"),
            ("city", "City"),
        ]);
        let found = sections(&fields);
        let filled: Vec<u64> = found[0].fields_to_fill().iter().map(|field| field.field_ref).collect();
        assert!(!filled.contains(&1) && filled.contains(&3), "{filled:?}");
    }

    #[test]
    fn a_card_needs_a_clear_number_and_a_name_or_expiry() {
        use FieldKind::*;
        let card = form(&[
            ("name", "Name"),
            ("cardnumber", "Card number"),
            ("expiry", "Expiration date"),
            ("cvc", "CVC"),
        ]);
        assert_eq!(kinds(&card), [[CcName, CcNumber, CcExp, CcCsc]]);
        assert!(
            sections(&card)[0]
                .fields_to_fill()
                .iter()
                .all(|field| field.kind != CcCsc)
        );
        assert!(is_security_code(&card[3]));
        let order = form(&[("number", "Number"), ("month", "Month"), ("year", "Year")]);
        assert!(sections(&order).is_empty());
        let split = form(&[
            ("card_no", "Card number"),
            ("card_no", "Card number"),
            ("card_no", "Card number"),
            ("card_no", "Card number"),
            ("expiry", "Expiry date"),
        ]);
        let parts: Vec<u8> = sections(&split)[0].fields.iter().map(|field| field.part).collect();
        assert_eq!(parts, [1, 2, 3, 4, 0]);
    }

    #[test]
    fn elements_only_hold_what_fits_them() {
        let of_type = |input_type: &str, name: &str| {
            let field = PageField {
                input_type: input_type.into(),
                ..field(1, name, "")
            };
            Found::infer(&field).kind
        };
        assert_eq!(of_type("textarea", "email"), None);
        assert_eq!(of_type("search", "phone"), None);
        assert_eq!(of_type("select", "country"), Some(FieldKind::Country));
        assert_eq!(of_type("tel", "zip"), Some(FieldKind::PostalCode));
        assert_eq!(of_type("tel", "x1"), Some(FieldKind::Tel));
        assert_eq!(of_type("text", "İl"), Some(FieldKind::AddressLevel1));
    }
}
