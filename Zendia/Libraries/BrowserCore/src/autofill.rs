// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Form autofill: saved addresses and payment cards, and form history (what was typed in a field before).
//!
//! It does what the old Zendia's (Firefox 160's) `formautofill` and `satchel` did: a sent form with at least three
//! address fields offers to save the address (`extensions.formautofill.addresses.capture.requiredFields` count), one
//! with a valid card number offers to save the card (never its security code); a new record that only adds to a
//! saved one updates it; a field of a known kind lists the saved records under it and fills the form's other fields
//! with the one picked. `autofill/fields.rs` finds out which fields those are. Form history keeps what was typed in text fields, per field name, and lists matches as the
//! user types; it skips passwords, `autocomplete=off` fields and anything that looks like a card number.
//!
//! Addresses are kept as JSON in the profile; card numbers are sealed with the password manager's key
//! (`passwords.rs`), as Firefox seals them with its OS key store.

mod field_rules;
pub mod fields;

use crate::passwords::{LoginsKey, write_private};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const AUTOFILL_FILE: &str = "autofill.json";
/// Why a card can't be saved without the password manager's key.
pub const CARDS_LOCKED: &str = "Saved payment methods are locked by the primary password";
pub const FORM_HISTORY_FILE: &str = "formhistory.json";
/// Firefox's minimum of filled address fields for a form to count as an address.
pub const ADDRESS_MIN_FIELDS: usize = 3;
/// Form history keeps at most this many entries (Firefox expires by age; this bounds the file).
pub const FORM_HISTORY_MAX: usize = 5000;
/// Entries unused this long go (`browser.formfill.expire_days`, 180).
pub const FORM_HISTORY_EXPIRE_MILLIS: i64 = 180 * 24 * 60 * 60 * 1000;

/// The kind of a form field, as its `autocomplete` token names it (HTML's autofill field names), and the parts of a
/// street address that only the rules find. A saved record has no value for the split phone numbers and house numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FieldKind {
    Name,
    GivenName,
    AdditionalName,
    FamilyName,
    Organization,
    StreetAddress,
    AddressLine1,
    AddressLine2,
    AddressLine3,
    HouseNumber,
    HouseSuffix,
    AddressLevel3,
    AddressLevel2,
    AddressLevel1,
    PostalCode,
    Country,
    Tel,
    TelCountryCode,
    TelAreaCode,
    TelLocalPrefix,
    TelLocalSuffix,
    TelExtension,
    Email,
    CcName,
    CcGivenName,
    CcAdditionalName,
    CcFamilyName,
    CcNumber,
    CcExp,
    CcExpMonth,
    CcExpYear,
    CcType,
    CcCsc,
}

impl FieldKind {
    /// The kind for an `autocomplete` field name (`street-address` → `StreetAddress`).
    pub fn from_token(name: &str) -> Option<Self> {
        Some(match name {
            "name" => Self::Name,
            "given-name" => Self::GivenName,
            "additional-name" => Self::AdditionalName,
            "family-name" => Self::FamilyName,
            "organization" => Self::Organization,
            "street-address" => Self::StreetAddress,
            "address-line1" => Self::AddressLine1,
            "address-line2" => Self::AddressLine2,
            "address-line3" => Self::AddressLine3,
            "address-level3" => Self::AddressLevel3,
            "address-level2" => Self::AddressLevel2,
            "address-level1" => Self::AddressLevel1,
            "postal-code" => Self::PostalCode,
            "country" | "country-name" => Self::Country,
            "tel" | "tel-national" => Self::Tel,
            "tel-country-code" => Self::TelCountryCode,
            "tel-area-code" => Self::TelAreaCode,
            // `tel-local` is the number without its area code, which a saved number does not tell apart either.
            "tel-local" | "tel-local-prefix" => Self::TelLocalPrefix,
            "tel-local-suffix" => Self::TelLocalSuffix,
            "tel-extension" => Self::TelExtension,
            "email" => Self::Email,
            "cc-name" => Self::CcName,
            "cc-given-name" => Self::CcGivenName,
            "cc-additional-name" => Self::CcAdditionalName,
            "cc-family-name" => Self::CcFamilyName,
            "cc-number" => Self::CcNumber,
            "cc-exp" => Self::CcExp,
            "cc-exp-month" => Self::CcExpMonth,
            "cc-exp-year" => Self::CcExpYear,
            "cc-type" => Self::CcType,
            "cc-csc" => Self::CcCsc,
            _ => return None,
        })
    }

    pub const fn is_card(self) -> bool {
        matches!(
            self,
            Self::CcName
                | Self::CcGivenName
                | Self::CcAdditionalName
                | Self::CcFamilyName
                | Self::CcNumber
                | Self::CcExp
                | Self::CcExpMonth
                | Self::CcExpYear
                | Self::CcType
                | Self::CcCsc
        )
    }

    pub const fn is_phone(self) -> bool {
        matches!(
            self,
            Self::Tel
                | Self::TelCountryCode
                | Self::TelAreaCode
                | Self::TelLocalPrefix
                | Self::TelLocalSuffix
                | Self::TelExtension
        )
    }
}

/// The first word of a full name, the last, or the ones between.
fn name_part(name: &str, kind: FieldKind) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    match (kind, words.as_slice()) {
        (FieldKind::GivenName | FieldKind::CcGivenName, [first, ..]) => first.to_string(),
        (FieldKind::FamilyName | FieldKind::CcFamilyName, [.., last]) => last.to_string(),
        (FieldKind::AdditionalName | FieldKind::CcAdditionalName, [_, middle @ .., _]) => middle.join(" "),
        _ => String::new(),
    }
}

/// A saved address.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", default)]
pub struct Address {
    pub guid: String,
    pub name: String,
    pub organization: String,
    pub street_address: String,
    pub address_level2: String,
    pub address_level1: String,
    pub postal_code: String,
    pub country: String,
    pub tel: String,
    pub email: String,
    pub time_created: i64,
    pub time_last_used: i64,
    pub times_used: u32,
}

impl Address {
    /// What the list shows under the first line: the rest of the address.
    pub fn summary(&self) -> String {
        [
            &self.street_address,
            &self.address_level2,
            &self.postal_code,
            &self.email,
        ]
        .iter()
        .filter(|part| !part.is_empty())
        .map(|part| part.lines().next().unwrap_or_default().to_string())
        .collect::<Vec<_>>()
        .join(", ")
    }

    /// The value for a field of `kind`, with names split and street lines picked.
    pub fn value_for(&self, kind: FieldKind) -> String {
        let lines: Vec<&str> = self.street_address.lines().collect();
        match kind {
            FieldKind::Name => self.name.clone(),
            FieldKind::GivenName | FieldKind::FamilyName | FieldKind::AdditionalName => name_part(&self.name, kind),
            FieldKind::Organization => self.organization.clone(),
            FieldKind::StreetAddress => self.street_address.clone(),
            FieldKind::AddressLine1 => lines.first().copied().unwrap_or_default().to_string(),
            FieldKind::AddressLine2 => lines.get(1).copied().unwrap_or_default().to_string(),
            FieldKind::AddressLine3 => lines.get(2..).map(|rest| rest.join(" ")).unwrap_or_default(),
            FieldKind::AddressLevel2 => self.address_level2.clone(),
            FieldKind::AddressLevel1 => self.address_level1.clone(),
            FieldKind::PostalCode => self.postal_code.clone(),
            FieldKind::Country => self.country.clone(),
            FieldKind::Tel => self.tel.clone(),
            FieldKind::Email => self.email.clone(),
            _ => String::new(),
        }
    }

    /// An address from a sent form's values by kind.
    pub fn from_fields(fields: &BTreeMap<FieldKind, String>) -> Self {
        let get = |kind| fields.get(&kind).map(|v| v.trim().to_string()).unwrap_or_default();
        let name = if fields.contains_key(&FieldKind::Name) {
            get(FieldKind::Name)
        } else {
            [
                get(FieldKind::GivenName),
                get(FieldKind::AdditionalName),
                get(FieldKind::FamilyName),
            ]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
        };
        let street = if fields.contains_key(&FieldKind::StreetAddress) {
            get(FieldKind::StreetAddress)
        } else {
            // "Hauptstraße" and "12" in fields of their own are one line.
            let line1 = [
                get(FieldKind::AddressLine1),
                get(FieldKind::HouseNumber),
                get(FieldKind::HouseSuffix),
            ];
            [
                line1.join(" ").trim().to_string(),
                get(FieldKind::AddressLine2),
                get(FieldKind::AddressLine3),
            ]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
        };
        Self {
            name,
            organization: get(FieldKind::Organization),
            street_address: street,
            address_level2: get(FieldKind::AddressLevel2),
            address_level1: get(FieldKind::AddressLevel1),
            postal_code: get(FieldKind::PostalCode),
            country: get(FieldKind::Country),
            tel: get(FieldKind::Tel),
            email: get(FieldKind::Email),
            ..Self::default()
        }
    }

    fn fields(&self) -> [&str; 9] {
        [
            &self.name,
            &self.organization,
            &self.street_address,
            &self.address_level2,
            &self.address_level1,
            &self.postal_code,
            &self.country,
            &self.tel,
            &self.email,
        ]
    }

    /// How many of its fields are filled.
    pub fn filled_fields(&self) -> usize {
        self.filled()
    }

    fn filled(&self) -> usize {
        self.fields().iter().filter(|f| !f.is_empty()).count()
    }

    /// Whether `other` says nothing this address contradicts: each field equal (ignoring case and spaces) or empty
    /// on one side.
    fn agrees_with(&self, other: &Self) -> bool {
        let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        self.fields()
            .iter()
            .zip(other.fields())
            .all(|(a, b)| a.is_empty() || b.is_empty() || norm(a) == norm(b))
    }

    fn merge_from(&mut self, other: &Self) {
        let take = |mine: &mut String, theirs: &str| {
            if mine.is_empty() {
                *mine = theirs.to_string();
            }
        };
        take(&mut self.name, &other.name);
        take(&mut self.organization, &other.organization);
        take(&mut self.street_address, &other.street_address);
        take(&mut self.address_level2, &other.address_level2);
        take(&mut self.address_level1, &other.address_level1);
        take(&mut self.postal_code, &other.postal_code);
        take(&mut self.country, &other.country);
        take(&mut self.tel, &other.tel);
        take(&mut self.email, &other.email);
    }
}

/// A saved payment card, its number decrypted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CreditCard {
    pub guid: String,
    pub name: String,
    pub number: String,
    pub exp_month: u32,
    pub exp_year: i32,
    pub time_created: i64,
    pub time_last_used: i64,
    pub times_used: u32,
}

impl CreditCard {
    pub fn network(&self) -> &'static str {
        card_network(&self.number)
    }

    /// "•••• 1234".
    pub fn masked(&self) -> String {
        let digits: String = self.number.chars().filter(char::is_ascii_digit).collect();
        let last: String = digits
            .chars()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("•••• {last}")
    }

    /// A quarter of the number, for forms that split it over four fields; `part` counts from 1.
    pub fn number_part(&self, part: u8) -> String {
        let digits = self.number.chars().filter(char::is_ascii_digit);
        let digits = digits.skip(usize::from(part.saturating_sub(1)) * 4);
        if part < 4 {
            digits.take(4).collect()
        } else {
            digits.collect()
        }
    }

    pub fn value_for(&self, kind: FieldKind) -> String {
        match kind {
            FieldKind::CcName => self.name.clone(),
            FieldKind::CcGivenName | FieldKind::CcAdditionalName | FieldKind::CcFamilyName => {
                name_part(&self.name, kind)
            }
            FieldKind::CcNumber => self.number.clone(),
            FieldKind::CcExpMonth if self.exp_month > 0 => format!("{:02}", self.exp_month),
            FieldKind::CcExpYear if self.exp_year > 0 => self.exp_year.to_string(),
            FieldKind::CcExp if self.exp_month > 0 && self.exp_year > 0 => {
                format!("{:02}/{:02}", self.exp_month, self.exp_year % 100)
            }
            FieldKind::CcType => self.network().to_string(),
            _ => String::new(),
        }
    }

    /// A card from a sent form, when its number is valid.
    pub fn from_fields(fields: &BTreeMap<FieldKind, String>) -> Option<Self> {
        let number: String = fields
            .get(&FieldKind::CcNumber)?
            .chars()
            .filter(char::is_ascii_digit)
            .collect();
        if !luhn_valid(&number) {
            return None;
        }
        let (mut month, mut year) = (0, 0);
        if let Some(exp) = fields.get(&FieldKind::CcExp) {
            (month, year) = parse_expiry(exp).unwrap_or((0, 0));
        }
        if let Some(m) = fields
            .get(&FieldKind::CcExpMonth)
            .and_then(|m| m.trim().parse::<u32>().ok())
        {
            month = m;
        }
        if let Some(y) = fields
            .get(&FieldKind::CcExpYear)
            .and_then(|y| y.trim().parse::<i32>().ok())
        {
            year = if y < 100 { 2000 + y } else { y };
        }
        Some(Self {
            name: [
                FieldKind::CcName,
                FieldKind::CcGivenName,
                FieldKind::CcAdditionalName,
                FieldKind::CcFamilyName,
            ]
            .iter()
            .filter_map(|kind| fields.get(kind))
            .map(|name| name.trim())
            .collect::<Vec<_>>()
            .join(" "),
            number,
            exp_month: if (1..=12).contains(&month) { month } else { 0 },
            exp_year: year,
            ..Self::default()
        })
    }
}

/// `MM/YY`, `MM/YYYY`, `MM-YY`, `MMYY`.
pub fn parse_expiry(text: &str) -> Option<(u32, i32)> {
    let digits: Vec<&str> = text
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .collect();
    let (month, year) = match digits.as_slice() {
        [m, y] => (m.parse().ok()?, y.parse::<i32>().ok()?),
        [both] if both.len() == 4 => (both[..2].parse().ok()?, both[2..].parse().ok()?),
        _ => return None,
    };
    let year = if year < 100 { 2000 + year } else { year };
    (1..=12).contains(&month).then_some((month, year))
}

/// The Luhn check every card number passes.
pub fn luhn_valid(digits: &str) -> bool {
    if !(12..=19).contains(&digits.len()) || !digits.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let sum: u32 = digits
        .chars()
        .rev()
        .enumerate()
        .map(|(i, c)| {
            let d = c.to_digit(10).unwrap_or(0);
            if i % 2 == 1 {
                let doubled = d * 2;
                if doubled > 9 { doubled - 9 } else { doubled }
            } else {
                d
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

/// The card's network by its number's prefix.
pub fn card_network(number: &str) -> &'static str {
    let digits: String = number.chars().filter(char::is_ascii_digit).collect();
    let prefix = |len: usize| digits.get(..len).and_then(|p| p.parse::<u32>().ok()).unwrap_or(0);
    if digits.starts_with('4') {
        "Visa"
    } else if (51..=55).contains(&prefix(2)) || (2221..=2720).contains(&prefix(4)) {
        "Mastercard"
    } else if matches!(prefix(2), 34 | 37) {
        "American Express"
    } else if digits.starts_with("6011") || digits.starts_with("65") || (644..=649).contains(&prefix(3)) {
        "Discover"
    } else if (3528..=3589).contains(&prefix(4)) {
        "JCB"
    } else if matches!(prefix(2), 36 | 38) || (300..=305).contains(&prefix(3)) {
        "Diners Club"
    } else if digits.starts_with("62") {
        "UnionPay"
    } else if digits.starts_with("2200")
        || digits.starts_with("2201")
        || digits.starts_with("2202")
        || digits.starts_with("2203")
        || digits.starts_with("2204")
    {
        "Mir"
    } else {
        "Card"
    }
}

/// What a sent form leads to for an address or a card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutofillCapture {
    Ignore,
    /// Saved already (or contained in a saved one): used once more.
    Touch {
        guid: String,
    },
    /// "Save address?" / "Save card?"
    Save,
    /// The saved one gains fields: "Update address?"
    Update {
        guid: String,
    },
}

pub fn address_capture(saved: &[Address], new: &Address) -> AutofillCapture {
    if new.filled() < ADDRESS_MIN_FIELDS {
        return AutofillCapture::Ignore;
    }
    match saved.iter().find(|a| a.agrees_with(new)) {
        Some(existing)
            if new
                .fields()
                .iter()
                .zip(existing.fields())
                .all(|(n, e)| n.is_empty() || !e.is_empty()) =>
        {
            AutofillCapture::Touch {
                guid: existing.guid.clone(),
            }
        }
        Some(existing) => AutofillCapture::Update {
            guid: existing.guid.clone(),
        },
        None => AutofillCapture::Save,
    }
}

pub fn card_capture(saved: &[CreditCard], new: &CreditCard) -> AutofillCapture {
    match saved.iter().find(|card| card.number == new.number) {
        Some(existing)
            if (existing.exp_month == new.exp_month || new.exp_month == 0)
                && (existing.exp_year == new.exp_year || new.exp_year == 0)
                && (existing.name == new.name || new.name.is_empty()) =>
        {
            AutofillCapture::Touch {
                guid: existing.guid.clone(),
            }
        }
        Some(existing) => AutofillCapture::Update {
            guid: existing.guid.clone(),
        },
        None => AutofillCapture::Save,
    }
}

/// Saves or merges `new` into `saved` (an update keeps the saved fields and takes the new ones).
pub fn upsert_address(saved: &mut Vec<Address>, mut new: Address, update: Option<&str>, now: i64) -> String {
    if let Some(guid) = update
        && let Some(existing) = saved.iter_mut().find(|a| a.guid == guid)
    {
        let mut merged = new.clone();
        merged.merge_from(existing);
        merged.guid = existing.guid.clone();
        merged.time_created = existing.time_created;
        merged.times_used = existing.times_used + 1;
        merged.time_last_used = now;
        *existing = merged;
        return guid.to_string();
    }
    new.guid = crate::passwords::new_guid();
    new.time_created = now;
    new.time_last_used = now;
    new.times_used = 1;
    let guid = new.guid.clone();
    saved.push(new);
    guid
}

pub fn upsert_card(saved: &mut Vec<CreditCard>, mut new: CreditCard, update: Option<&str>, now: i64) -> String {
    if let Some(guid) = update
        && let Some(existing) = saved.iter_mut().find(|c| c.guid == guid)
    {
        if !new.name.is_empty() {
            existing.name = new.name;
        }
        if new.exp_month > 0 {
            existing.exp_month = new.exp_month;
        }
        if new.exp_year > 0 {
            existing.exp_year = new.exp_year;
        }
        existing.time_last_used = now;
        existing.times_used += 1;
        return guid.to_string();
    }
    new.guid = crate::passwords::new_guid();
    new.time_created = now;
    new.time_last_used = now;
    new.times_used = 1;
    let guid = new.guid.clone();
    saved.push(new);
    guid
}

/// What [`AUTOFILL_FILE`] holds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct AutofillFile {
    version: u32,
    addresses: Vec<Address>,
    /// Cards with `number` sealed.
    credit_cards: Vec<CreditCard>,
}

/// Addresses and cards, decrypted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutofillStore {
    pub addresses: Vec<Address>,
    pub cards: Vec<CreditCard>,
    /// Cards no key has opened yet (a locked primary password), `number` still sealed. They are written back as they
    /// are.
    sealed_cards: Vec<CreditCard>,
}

impl AutofillStore {
    /// Reads the file. Its cards wait for [`Self::unseal`].
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error.to_string()),
        };
        let file: AutofillFile = serde_json::from_str(&text).map_err(|error| error.to_string())?;
        Ok(Self {
            addresses: file.addresses,
            cards: Vec::new(),
            sealed_cards: file.credit_cards,
        })
    }

    /// Opens the sealed cards that `key` fits. True when there were any.
    pub fn unseal(&mut self, key: &LoginsKey) -> bool {
        let opened = self.cards.len();
        for mut card in std::mem::take(&mut self.sealed_cards) {
            match key.open_text(&card.number) {
                Ok(number) => {
                    card.number = number;
                    self.cards.push(card);
                }
                Err(_) => self.sealed_cards.push(card),
            }
        }
        self.cards.len() > opened
    }

    /// Removes the card with `guid`, also while it is sealed.
    pub fn remove_card(&mut self, guid: &str) {
        self.cards.retain(|card| card.guid != guid);
        self.sealed_cards.retain(|card| card.guid != guid);
    }

    /// Adds `card`, or replaces the one with its guid, also while that one is sealed.
    pub fn put_card(&mut self, card: CreditCard) {
        self.sealed_cards.retain(|sealed| sealed.guid != card.guid);
        match self.cards.iter_mut().find(|existing| existing.guid == card.guid) {
            Some(existing) => *existing = card,
            None => self.cards.push(card),
        }
    }

    /// Writes the file. Only opened cards need `key`; the sealed ones are written as they were read.
    pub fn save(&self, path: &Path, key: Option<&LoginsKey>) -> Result<(), String> {
        let mut cards = self.sealed_cards.clone();
        for card in &self.cards {
            let key = key.ok_or(CARDS_LOCKED)?;
            let mut sealed = card.clone();
            sealed.number = key.seal_text(&card.number)?;
            cards.push(sealed);
        }
        let file = AutofillFile {
            version: 1,
            addresses: self.addresses.clone(),
            credit_cards: cards,
        };
        let text = serde_json::to_string_pretty(&file).map_err(|error| error.to_string())?;
        write_private(path, text.as_bytes())
    }
}

/// A form history entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormHistoryEntry {
    /// The field's `name`, or its `id` when it has none (Firefox's `fieldname`).
    pub field: String,
    pub value: String,
    pub times_used: u32,
    pub first_used: i64,
    pub last_used: i64,
}

/// Form history: what was typed into fields, by field name.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormHistory {
    #[serde(default)]
    pub entries: Vec<FormHistoryEntry>,
}

impl FormHistory {
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).map_err(|error| error.to_string()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.to_string()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string(self).map_err(|error| error.to_string())?;
        write_private(path, text.as_bytes())
    }

    /// Whether a value is worth remembering (`satchel`'s rules: not empty, not long, not a card number).
    pub fn keeps(value: &str) -> bool {
        let value = value.trim();
        let digits: String = value.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
        !value.is_empty() && value.chars().count() <= 200 && !luhn_valid(&digits)
    }

    /// Records `value` typed in `field` at `now`.
    pub fn add(&mut self, field: &str, value: &str, now: i64) {
        let value = value.trim();
        if field.is_empty() || !Self::keeps(value) {
            return;
        }
        match self.entries.iter_mut().find(|e| e.field == field && e.value == value) {
            Some(entry) => {
                entry.times_used += 1;
                entry.last_used = now;
            }
            None => self.entries.push(FormHistoryEntry {
                field: field.to_string(),
                value: value.to_string(),
                times_used: 1,
                first_used: now,
                last_used: now,
            }),
        }
        self.expire(now);
    }

    /// Drops entries unused for 180 days, and the least used past the cap.
    pub fn expire(&mut self, now: i64) {
        self.entries.retain(|e| now - e.last_used < FORM_HISTORY_EXPIRE_MILLIS);
        if self.entries.len() > FORM_HISTORY_MAX {
            self.entries
                .sort_by_key(|e| std::cmp::Reverse((e.times_used, e.last_used)));
            self.entries.truncate(FORM_HISTORY_MAX);
        }
    }

    /// The values for `field` starting with what is typed, best first: often used, recently used (satchel's
    /// frecency in short), at most `limit`.
    pub fn suggestions(&self, field: &str, typed: &str, now: i64, limit: usize) -> Vec<String> {
        let typed = typed.trim().to_lowercase();
        let mut found: Vec<&FormHistoryEntry> = self
            .entries
            .iter()
            .filter(|e| {
                e.field == field && e.value.to_lowercase().starts_with(&typed) && e.value.to_lowercase() != typed
            })
            .collect();
        let score = |e: &FormHistoryEntry| {
            let age_days = ((now - e.last_used).max(0) / 86_400_000) as f64;
            f64::from(e.times_used) / (1.0 + age_days / 7.0)
        };
        found.sort_by(|a, b| score(b).total_cmp(&score(a)));
        found.into_iter().take(limit).map(|e| e.value.clone()).collect()
    }

    pub fn remove(&mut self, field: &str, value: &str) {
        self.entries.retain(|e| !(e.field == field && e.value == value));
    }

    /// Forgets what was typed since `since` (Clear browsing data's form history).
    pub fn clear_since(&mut self, since: i64) {
        self.entries.retain(|e| e.last_used < since);
    }
}

/// "Save address?" / "Update address?" / "Save card?" after a form was sent, from the address bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutofillPrompt {
    pub tab_id: crate::model::TabId,
    pub seq: u64,
    /// The saved record it would update.
    pub update: Option<String>,
    pub address: Option<Address>,
    pub card: Option<CreditCard>,
    pub open: bool,
}

impl AutofillPrompt {
    pub fn message(&self) -> &'static str {
        match (self.card.is_some(), self.update.is_some()) {
            (true, false) => "Save card securely?",
            (true, true) => "Update card?",
            (false, false) => "Save address?",
            (false, true) => "Update address?",
        }
    }
}

/// How a saved-record prompt was answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutofillPromptAction {
    Save,
    NotNow,
    /// Never save cards (or addresses): turns their capture off.
    Never,
}

impl AutofillPromptAction {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text.trim().to_ascii_lowercase().as_str() {
            "save" | "update" => Self::Save,
            "not_now" | "not-now" | "dismiss" => Self::NotNow,
            "never" => Self::Never,
            _ => return None,
        })
    }
}

/// `<profile>/<file>` for the active profile.
pub fn profile_file(file: &str) -> Option<PathBuf> {
    crate::profiles::active_profile_file(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(pairs: &[(FieldKind, &str)]) -> BTreeMap<FieldKind, String> {
        pairs.iter().map(|(k, v)| (*k, v.to_string())).collect()
    }

    #[test]
    fn addresses_need_three_fields_and_merge_when_they_only_add() {
        let partial = Address::from_fields(&fields(&[(FieldKind::GivenName, "Ada"), (FieldKind::Email, "a@b.c")]));
        assert_eq!(address_capture(&[], &partial), AutofillCapture::Ignore);
        let full = Address::from_fields(&fields(&[
            (FieldKind::GivenName, "Ada"),
            (FieldKind::FamilyName, "Lovelace"),
            (FieldKind::AddressLine1, "12 St James's Square"),
            (FieldKind::AddressLevel2, "London"),
        ]));
        assert_eq!(full.name, "Ada Lovelace");
        assert_eq!(address_capture(&[], &full), AutofillCapture::Save);
        let mut saved = Vec::new();
        let guid = upsert_address(&mut saved, full.clone(), None, 1);
        assert_eq!(
            address_capture(&saved, &full),
            AutofillCapture::Touch { guid: guid.clone() }
        );
        let more = Address {
            email: "ada@example.org".into(),
            ..full.clone()
        };
        assert_eq!(
            address_capture(&saved, &more),
            AutofillCapture::Update { guid: guid.clone() }
        );
        upsert_address(&mut saved, more, Some(&guid), 2);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].email, "ada@example.org");
        assert_eq!(saved[0].value_for(FieldKind::GivenName), "Ada");
        assert_eq!(saved[0].value_for(FieldKind::FamilyName), "Lovelace");
        let elsewhere = Address {
            address_level2: "Paris".into(),
            ..full
        };
        assert_eq!(address_capture(&saved, &elsewhere), AutofillCapture::Save);
    }

    #[test]
    fn cards_need_a_valid_number_and_never_keep_the_code() {
        assert!(luhn_valid("4111111111111111"));
        assert!(!luhn_valid("4111111111111112"));
        let card = CreditCard::from_fields(&fields(&[
            (FieldKind::CcNumber, "4111 1111 1111 1111"),
            (FieldKind::CcExp, "08/29"),
            (FieldKind::CcName, "Ada Lovelace"),
            (FieldKind::CcCsc, "123"),
        ]))
        .unwrap();
        assert_eq!((card.exp_month, card.exp_year), (8, 2029));
        assert_eq!(card.network(), "Visa");
        assert_eq!(card.masked(), "•••• 1111");
        assert_eq!(card.value_for(FieldKind::CcExp), "08/29");
        assert!(CreditCard::from_fields(&fields(&[(FieldKind::CcNumber, "1234")])).is_none());
        assert_eq!(card_network("5555555555554444"), "Mastercard");
        assert_eq!(card_network("378282246310005"), "American Express");
        assert_eq!(parse_expiry("1230"), Some((12, 2030)));
    }

    #[test]
    fn the_store_seals_card_numbers() {
        let dir = std::env::temp_dir().join(format!("zendia-autofill-{}", crate::passwords::new_guid()));
        let path = dir.join(AUTOFILL_FILE);
        let key = LoginsKey::generate().unwrap();
        let mut store = AutofillStore::default();
        upsert_card(
            &mut store.cards,
            CreditCard {
                number: "4111111111111111".into(),
                ..CreditCard::default()
            },
            None,
            1,
        );
        assert!(store.save(&path, None).is_err());
        store.save(&path, Some(&key)).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("4111111111111111"));
        // Without the key the card is not shown, but it stays in the file.
        let locked = AutofillStore::load(&path).unwrap();
        assert!(locked.cards.is_empty());
        locked.save(&path, None).unwrap();
        let mut opened = AutofillStore::load(&path).unwrap();
        assert!(!opened.unseal(&LoginsKey::generate().unwrap()));
        assert!(opened.unseal(&key));
        assert_eq!(opened, store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn form_history_suggests_by_use_and_skips_card_numbers() {
        let mut history = FormHistory::default();
        let now = 10 * 86_400_000;
        history.add("q", "rust lang", now);
        history.add("q", "rust lang", now);
        history.add("q", "ruby", now);
        history.add("q", "4111 1111 1111 1111", now);
        history.add("email", "ada@example.org", now);
        assert_eq!(history.suggestions("q", "ru", now, 10), vec!["rust lang", "ruby"]);
        assert_eq!(history.suggestions("q", "rust lang", now, 10), Vec::<String>::new());
        assert!(history.suggestions("q", "4", now, 10).is_empty());
        history.remove("q", "ruby");
        assert_eq!(history.suggestions("q", "", now, 10), vec!["rust lang"]);
        history.expire(now + FORM_HISTORY_EXPIRE_MILLIS + 1);
        assert!(history.entries.is_empty());
    }
}
