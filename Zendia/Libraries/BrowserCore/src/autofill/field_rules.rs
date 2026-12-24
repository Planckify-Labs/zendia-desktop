// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.

//! What a form field's name, id, placeholder and label say about its kind.
//!
//! The rules are Firefox 160's (`toolkit/components/formautofill/shared/HeuristicsRegExp.sys.mjs`), which are its
//! own, Bitwarden's and Chromium's, without the passport ones. They are
//! matched against lowercase text. Two things differ in how they are written:
//!
//! - A capture group marks what must *not* count as a match (Firefox's `(?<neg>…)`); every other group is `(?:…)`.
//! - The `regex` crate has no lookahead, so `unit(?!e)` is `unit(?:[^e]|$)` and so on.
//!
//! One rule is narrower: `^nom` (French for a name) leaves out Indonesian `nomor` (a number).

use super::FieldKind;

pub(super) type RuleSet = &'static [(FieldKind, &'static str)];

/// The kinds in the order they are tried; the first that matches wins.
pub(super) const RULE_ORDER: &[FieldKind] = &[
    FieldKind::Email,
    FieldKind::TelCountryCode,
    FieldKind::Tel,
    FieldKind::HouseSuffix,
    FieldKind::HouseNumber,
    FieldKind::StreetAddress,
    FieldKind::AddressLine1,
    FieldKind::AddressLine2,
    FieldKind::AddressLine3,
    FieldKind::PostalCode,
    FieldKind::AddressLevel3,
    FieldKind::AddressLevel2,
    FieldKind::AddressLevel1,
    // After the address, whose fields can name an organization too.
    FieldKind::Organization,
    FieldKind::Country,
    // Before the plain name, which it contains.
    FieldKind::CcName,
    FieldKind::Name,
    FieldKind::GivenName,
    FieldKind::AdditionalName,
    FieldKind::FamilyName,
    FieldKind::CcCsc,
    FieldKind::CcNumber,
    FieldKind::CcExpMonth,
    FieldKind::CcExpYear,
    FieldKind::CcExp,
    FieldKind::CcType,
];

/// A street or postal code field that searches for an address (Firefox's `EXTRA_RULES.lookup`).
pub(super) const LOOKUP_RULE: &str = "lookup|search|suchen";

/// Names of a card's number that mean nothing else, unlike `number`, `nummer` or `número`.
pub(super) const CARD_NUMBER_SURE_RULE: &str = "(?:card|cc|kk).?(?:number|#|num|pan|(?:no|nr)(?:[^a-z]|$))|^cc$|^credit-?card$|カード番号|номер.*карты|信用卡|카드";

/// Zendia's own: Firefox has no Indonesian rules beyond `alamat`.
const INDONESIAN: RuleSet = &[
    (FieldKind::Tel, "telepon|\\btelp\\b|\\b(?:no|nomor)\\b.{0,2}\\bhp\\b"),
    (FieldKind::PostalCode, "kode.?pos"),
    (FieldKind::AddressLevel2, "\\bkota\\b|\\bkabupaten\\b"),
    (FieldKind::AddressLevel1, "\\bprovinsi\\b"),
    (FieldKind::Name, "^nama$|nama.?lengkap"),
    (FieldKind::GivenName, "nama.?depan"),
    (FieldKind::FamilyName, "nama.?belakang"),
];

pub(super) const RULE_SETS: &[RuleSet] = &[
    &[
        (
            FieldKind::StreetAddress,
            concat!(
                "ulica(?:.*(?:numer|nr))?", // pl-PL
                "|straat",                  // nl
            ),
        ),
        (
            FieldKind::AddressLine1,
            concat!(
                "addrline1|address_1|addl1",
                "|(nome.*)|endereço", // es
            ),
        ),
        (
            FieldKind::AddressLine2,
            concat!(
                "addrline2|address_2|addl2",
                "|landmark",                         // common in IN
                "|complement|interior|interno|dpto", // es-MX
            ),
        ),
        (
            FieldKind::AddressLine3,
            concat!(
                "addrline3|address_3|addl3",
                "|complement|interior|interno|dpto", // es-MX
            ),
        ),
        (
            FieldKind::AddressLevel2,
            concat!(
                "città",                           // it-IT
                "|miasto|miejscowosc|miejscowość", //pl-PL
                "|\\bstad|woonplaats|plaats",      // nl
                "|ciudad",                         // es-MX
            ),
        ),
        (
            FieldKind::HouseNumber,
            concat!(
                "(?:house|building|street1?)[\\s\\-_]*number|hausnummer|haus|house[a-z-]*n(?:r|o)",
                "|n[úu]mero\\s*(?:$|[^\\si]|i$|i[^n]|in$|in[^t])|exterior",
                "|domu",       // pl-PL
                "|huisnummer", // nl
            ),
        ),
        (
            FieldKind::HouseSuffix,
            "toevoeging|toev.?", // nl
        ),
        (
            FieldKind::AddressLevel3,
            concat!(
                "(?:^address-?level-?3$)",
                "|neighbou*rhood|barrio|bairro|colonia|suburb", // en/es/pt/mx/au/nz
            ),
        ),
        (
            FieldKind::PostalCode,
            concat!(
                "^plz(?:\\b|\\*)", // de-DE
                "|kod.?pocztowy",  // pl-PL
            ),
        ),
        (
            FieldKind::GivenName,
            concat!(
                "imię",      // pl-PL
                "|voornaam", // nl
            ),
        ),
        (
            FieldKind::AdditionalName,
            concat!(
                "apellido.?materno|lastlastname",
                "|voorletters?|tussenvoegsel", // nl
            ),
        ),
        (
            FieldKind::FamilyName,
            concat!(
                "nazwisko",
                "|achternaam", // nl
            ),
        ),
        (
            FieldKind::CcName,
            concat!(
                "accountholdername",
                "|titulaire", // fr-FR
            ),
        ),
        (
            FieldKind::CcNumber,
            "(?:cc|kk)nr", // de-DE
        ),
        (
            FieldKind::CcExp,
            concat!(
                "ważna.*do",           // pl-PL
                "|data.*ważności",     // pl-PL
                "|mm\\s*[\\-/]\\s*yy", // en-US
                "|mm\\s*[\\-/]\\s*aa", // es-ES
                "|mm\\s*[\\-/]\\s*jj", // de-AT
                "|vervaldatum",        // nl-NL
            ),
        ),
        (
            FieldKind::CcExpMonth,
            concat!(
                "month",
                "|(?:cc|kk)month", // de-DE
                "|miesiąc",        // pl-PL
                "|mes",            // es-ES
                "|maand",          // nl-NL
            ),
        ),
        (
            FieldKind::CcExpYear,
            concat!(
                "year",
                "|(?:cc|kk)year", // de-DE
                "|rok",           // pl-PL
                "|(?:anno|año)",  // es-ES
                "|jaar",          // nl-NL
            ),
        ),
        (
            FieldKind::CcType,
            concat!(
                "(?:cc|card).*(?:type)",
                "|kartenmarke", // de-DE
                "|typ.*karty",  // pl-PL
            ),
        ),
        (
            FieldKind::CcCsc,
            "(?:\\bcvn\\b|\\bcvv\\b|\\bcvc\\b|\\bcsc\\b|\\bcvd\\b|\\bcid\\b|\\bccv\\b)",
        ),
        (
            FieldKind::TelCountryCode,
            concat!(
                "phone.*country|country.*phone",
                "|tel.*country|country.*tel",
                "|(phone-local|tel-local)|phone.*prefix|tel.*prefix",
                "|prefix.*phone|prefix.*tel",
            ),
        ),
        (
            FieldKind::Tel,
            concat!(
                "(?:numer|nr)?\\.?telefonu", //pl-PL
                "|telefoon",                 // nl
                                             // should be removed once the ML model supports passport fields.
            ),
        ),
    ],
    &[
        (FieldKind::Email, "(?:^e-?mail$)|(?:^email-?address$)"),
        (
            FieldKind::Tel,
            concat!(
                "(?:^phone$)",
                "|(?:^mobile$)",
                "|(?:^mobile-?phone$)",
                "|(?:^tel$)",
                "|(?:^telephone$)",
                "|(?:^phone-?number$)",
            ),
        ),
        (
            FieldKind::Organization,
            concat!(
                "(?:^company$)",
                "|(?:^company-?name$)",
                "|(?:^organization$)",
                "|(?:^organization-?name$)",
            ),
        ),
        (
            FieldKind::StreetAddress,
            concat!(
                "(?:^address$)",
                "|(?:^street-?address$)",
                "|(?:^addr$)",
                "|(?:^street$)",
                "|(?:^mailing-?addr(?:ess)?$)", // Modified to not grab lines, below
                "|(?:^billing-?addr(?:ess)?$)", // Modified to not grab lines, below
                "|(?:^mail-?addr(?:ess)?$)",    // Modified to not grab lines, below
                "|(?:^bill-?addr(?:ess)?$)",    // Modified to not grab lines, below
            ),
        ),
        (
            FieldKind::AddressLine1,
            concat!(
                "(?:^address-?1$)",
                "|(?:^address-?line-?1$)",
                "|(?:^addr-?1$)",
                "|(?:^street-?1$)",
            ),
        ),
        (
            FieldKind::AddressLine2,
            concat!(
                "(?:^address-?2$)",
                "|(?:^address-?line-?2$)",
                "|(?:^addr-?2$)",
                "|(?:^street-?2$)",
            ),
        ),
        (
            FieldKind::AddressLine3,
            concat!(
                "(?:^address-?3$)",
                "|(?:^address-?line-?3$)",
                "|(?:^addr-?3$)",
                "|(?:^street-?3$)",
            ),
        ),
        (
            FieldKind::AddressLevel2,
            concat!(
                "(?:^city$)",
                "|(?:^town$)",
                "|(?:^address-?level-?2$)",
                "|(?:^address-?city$)",
                "|(?:^address-?town$)",
            ),
        ),
        (
            FieldKind::AddressLevel1,
            concat!(
                "(?:^state$)",
                "|(?:^province$)",
                "|(?:^provence$)",
                "|(?:^address-?level-?1$)",
                "|(?:^address-?state$)",
                "|(?:^address-?province$)",
            ),
        ),
        (
            FieldKind::PostalCode,
            concat!(
                "(?:^postal$)",
                "|(?:^zip$)",
                "|(?:^zip2$)",
                "|(?:^zip-?code$)",
                "|(?:^postal-?code$)",
                "|(?:^post-?code$)",
                "|(?:^address-?zip$)",
                "|(?:^address-?postal$)",
                "|(?:^address-?code$)",
                "|(?:^address-?postal-?code$)",
                "|(?:^address-?zip-?code$)",
            ),
        ),
        (
            FieldKind::Country,
            concat!(
                "(?:^country$)",
                "|(?:^country-?code$)",
                "|(?:^country-?name$)",
                "|(?:^address-?country$)",
                "|(?:^address-?country-?name$)",
                "|(?:^address-?country-?code$)",
            ),
        ),
        (FieldKind::Name, "(?:^name$)|full-?name|your-?name"),
        (
            FieldKind::GivenName,
            concat!(
                "(?:^f-?name$)",
                "|(?:^first-?name$)",
                "|(?:^given-?name$)",
                "|(?:^first-?n$)",
            ),
        ),
        (
            FieldKind::AdditionalName,
            concat!(
                "(?:^m-?name$)",
                "|(?:^middle-?name$)",
                "|(?:^additional-?name$)",
                "|(?:^middle-?initial$)",
                "|(?:^middle-?n$)",
                "|(?:^middle-?i$)",
            ),
        ),
        (
            FieldKind::FamilyName,
            concat!(
                "(?:^l-?name$)",
                "|(?:^last-?name$)",
                "|(?:^s-?name$)",
                "|(?:^surname$)",
                "|(?:^family-?name$)",
                "|(?:^family-?n$)",
                "|(?:^last-?n$)",
            ),
        ),
        (
            FieldKind::CcName,
            concat!(
                "cc-?name",
                "|card-?name",
                "|cardholder-?name",
                "|cardholder",
                // "|(^name$)" + // Removed to avoid overwriting "name", above.
            ),
        ),
        (
            FieldKind::CcNumber,
            concat!(
                "cc-?number",
                "|cc-?num",
                "|card-?number",
                "|card-?num",
                "|(?:^number$)",
                "|(?:^cc$)",
                "|cc-?no",
                "|card-?no",
                "|(?:^credit-?card$)",
                "|numero-?carte",
                "|(?:^carte$)",
                "|(?:^carte-?credit$)",
                "|num-?carte",
                "|cb-?num",
            ),
        ),
        (
            FieldKind::CcExp,
            concat!(
                "(?:^cc-?exp$)",
                "|(?:^card-?exp$)",
                "|(?:^cc-?expiration$)",
                "|(?:^card-?expiration$)",
                "|(?:^cc-?ex$)",
                "|(?:^card-?ex$)",
                "|(?:^card-?expire$)",
                "|(?:^card-?expiry$)",
                "|(?:^validite$)",
                "|(?:^expiration$)",
                "|(?:^expiry$)",
                "|mm-?yy",
                "|mm-?yyyy",
                "|yy-?mm",
                "|yyyy-?mm",
                "|expiration-?date",
                "|payment-?card-?expiration",
                "|(?:^payment-?cc-?date$)",
            ),
        ),
        (
            FieldKind::CcExpMonth,
            concat!(
                "(?:^exp-?month$)",
                "|(?:^cc-?exp-?month$)",
                "|(?:^cc-?month$)",
                "|(?:^card-?month$)",
                "|(?:^cc-?mo$)",
                "|(?:^card-?mo$)",
                "|(?:^exp-?mo$)",
                "|(?:^card-?exp-?mo$)",
                "|(?:^cc-?exp-?mo$)",
                "|(?:^card-?expiration-?month$)",
                "|(?:^expiration-?month$)",
                "|(?:^cc-?mm$)",
                "|(?:^cc-?m$)",
                "|(?:^card-?mm$)",
                "|(?:^card-?m$)",
                "|(?:^card-?exp-?mm$)",
                "|(?:^cc-?exp-?mm$)",
                "|(?:^exp-?mm$)",
                "|(?:^exp-?m$)",
                "|(?:^expire-?month$)",
                "|(?:^expire-?mo$)",
                "|(?:^expiry-?month$)",
                "|(?:^expiry-?mo$)",
                "|(?:^card-?expire-?month$)",
                "|(?:^card-?expire-?mo$)",
                "|(?:^card-?expiry-?month$)",
                "|(?:^card-?expiry-?mo$)",
                "|(?:^mois-?validite$)",
                "|(?:^mois-?expiration$)",
                "|(?:^m-?validite$)",
                "|(?:^m-?expiration$)",
                "|(?:^expiry-?date-?field-?month$)",
                "|(?:^expiration-?date-?month$)",
                "|(?:^expiration-?date-?mm$)",
                "|(?:^exp-?mon$)",
                "|(?:^validity-?mo$)",
                "|(?:^exp-?date-?mo$)",
                "|(?:^cb-?date-?mois$)",
                "|(?:^date-?m$)",
            ),
        ),
        (
            FieldKind::CcExpYear,
            concat!(
                "(?:^exp-?year$)",
                "|(?:^cc-?exp-?year$)",
                "|(?:^cc-?year$)",
                "|(?:^card-?year$)",
                "|(?:^cc-?yr$)",
                "|(?:^card-?yr$)",
                "|(?:^exp-?yr$)",
                "|(?:^card-?exp-?yr$)",
                "|(?:^cc-?exp-?yr$)",
                "|(?:^card-?expiration-?year$)",
                "|(?:^expiration-?year$)",
                "|(?:^cc-?yy$)",
                "|(?:^cc-?y$)",
                "|(?:^card-?yy$)",
                "|(?:^card-?y$)",
                "|(?:^card-?exp-?yy$)",
                "|(?:^cc-?exp-?yy$)",
                "|(?:^exp-?yy$)",
                "|(?:^exp-?y$)",
                "|(?:^cc-?yyyy$)",
                "|(?:^card-?yyyy$)",
                "|(?:^card-?exp-?yyyy$)",
                "|(?:^cc-?exp-?yyyy$)",
                "|(?:^expire-?year$)",
                "|(?:^expire-?yr$)",
                "|(?:^expiry-?year$)",
                "|(?:^expiry-?yr$)",
                "|(?:^card-?expire-?year$)",
                "|(?:^card-?expire-?yr$)",
                "|(?:^card-?expiry-?year$)",
                "|(?:^card-?expiry-?yr$)",
                "|(?:^an-?validite$)",
                "|(?:^an-?expiration$)",
                "|(?:^annee-?validite$)",
                "|(?:^annee-?expiration$)",
                "|(?:^expiry-?date-?field-?year$)",
                "|(?:^expiration-?date-?year$)",
                "|(?:^cb-?date-?ann$)",
                "|(?:^expiration-?date-?yy$)",
                "|(?:^expiration-?date-?yyyy$)",
                "|(?:^validity-?year$)",
                "|(?:^exp-?date-?year$)",
                "|(?:^date-?y$)",
            ),
        ),
        (
            FieldKind::CcType,
            concat!(
                "(?:^cc-?type$)",
                "|(?:^card-?type$)",
                "|(?:^card-?brand$)",
                "|(?:^cc-?brand$)",
                "|(?:^cb-?type$)",
            ),
        ),
    ],
    &[
        (
            FieldKind::Email,
            concat!(
                "e.?mail",
                "|courriel",                  // fr
                "|correo.*electr(?:o|ó)nico", // es-ES
                "|メールアドレス",            // ja-JP
                "|электронной.?почты",        // ru
                "|邮件|邮箱",                 // zh-CN
                "|電郵地址",                  // zh-TW
                "|ഇ-മെയില്‍|ഇലക്ട്രോണിക്.?",
                "മെയിൽ",                     // ml
                "|ایمیل|پست.*الکترونیک",     // fa
                "|ईमेल|इलॅक्ट्रॉनिक.?मेल",        // hi
                "|(?:\\b|_)eposta(?:\\b|_)", // tr
                "|(?:이메일|전자.?우편|[ee]-?mail)(?:.?주소)?", // ko-KR
                                             // ==== Telephone ====
            ),
        ),
        (
            FieldKind::Tel,
            concat!(
                "(phonetic)",
                "|phone|mobile|contact.?number",
                "|telefonnummer",                     // de-DE
                "|telefono|teléfono",                 // es
                "|telfixe",                           // fr-FR
                "|電話",                              // ja-JP
                "|telefone|telemovel",                // pt-BR, pt-PT
                "|телефон",                           // ru
                "|मोबाइल",                            // hi for mobile
                "|(?:\\b|_|\\*)telefon(?:\\b|_|\\*)", // tr
                "|电话",                              // zh-CN
                "|മൊബൈല്‍",                             // ml for mobile
                "|(?:전화|핸드폰|휴대폰|휴대전화)(?:.?번호)?", // ko-KR
                                                      // ==== Address Fields ====
            ),
        ),
        (
            FieldKind::Organization,
            concat!(
                "company|business|organization|organisation",
                "|(confirma)",
                "|firma|firmenname",   // de-DE
                "|empresa",            // es
                "|societe|société",    // fr-FR
                "|ragione.?sociale",   // it-IT
                "|会社",               // ja-JP
                "|название.?компании", // ru
                "|单位|公司",          // zh-CN
                "|شرکت",               // fa
                "|회사|직장",          // ko-KR
            ),
        ),
        (FieldKind::StreetAddress, "streetaddress|street-address"),
        (
            FieldKind::AddressLine1,
            concat!(
                "^address$|address[_-]?line(?:one)?|address1|addr1|street",
                "|(?:shipping|billing)address$",
                "|strasse|straße",      // de-DE
                "|house.?name",         // en-GB
                "|direccion|dirección", // es
                "|adresse",             // fr-FR
                "|indirizzo",           // it-IT
                "|^住所$|住所1",        // ja-JP
                "|morada",              // pt-BR, pt-PT
                "|(identificação do endereço)",
                "|(?:endereço)",                                                // pt-BR, pt-PT
                "|адрес",                                                       // ru
                "|地址",                                                        // zh-CN
                "|((?:\\b|_)adres (?:başlığı|tarifi))|(?:\\b|_)adres(?:\\b|_)", // tr
                "|^주소.?$|주소.?1",                                            // ko-KR
            ),
        ),
        (
            FieldKind::AddressLine2,
            concat!(
                "address[_-]?line(?:2|two)|address2|addr2|street|suite|unit(?:[^e]|$)", // Firefox adds `(?!e)` to unit to skip `United State`
                "|adresszusatz|ergänzende.?angaben",                                    // de-DE
                "|direccion2|adicional",                                                // es
                "|addresssuppl|complementnom|appartement",                              // fr-FR
                "|indirizzo2",                                                          // it-IT
                "|住所2",                                                               // ja-JP
                "|complemento|addrcomplement",                                          // pt-BR, pt-PT
                "|улица",                                                               // ru
                "|地址2",                                                               // zh-CN
                "|주소.?2",                                                             // ko-KR
            ),
        ),
        (
            FieldKind::AddressLine3,
            concat!(
                "address[_-]?line(?:3|three)|address3|addr3|street|suite|unit(?:[^e]|$)", // Firefox adds `(?!e)` to unit to skip `United State`
                "|adresszusatz|ergänzende.?angaben",                                      // de-DE
                "|direccion3|adicional",                                                  // es
                "|addresssuppl|complementnom|appartement",                                // fr-FR
                "|indirizzo3",                                                            // it-IT
                "|住所3",                                                                 // ja-JP
                "|complemento|addrcomplement",                                            // pt-BR, pt-PT
                "|улица",                                                                 // ru
                "|地址3",                                                                 // zh-CN
                "|주소.?3",                                                               // ko-KR
            ),
        ),
        (
            FieldKind::AddressLevel2,
            concat!(
                "city|town",
                "|\\bort\\b|stadt",                                           // de-DE
                "|suburb",                                                    // en-AU
                "|ciudad|localidad|poblacion",                                // es
                "|ville|commune",                                             // fr-FR
                "|localita",                                                  // it-IT
                "|市区町村",                                                  // ja-JP
                "|cidade",                                                    // pt-BR, pt-PT
                "|город",                                                     // ru
                "|市",                                                        // zh-CN
                "|分區",                                                      // zh-TW
                "|شهر",                                                       // fa
                "|शहर",                                                       // hi for city
                "|ग्राम|गाँव",                                                  // hi for village
                "|നഗരം|ഗ്രാമം",                                                 // ml for town|village
                "|(?:(?:\\b|_|\\*)(?:[i̇ii̇]l[cç]e(?:miz|niz)?)(?:\\b|_|\\*))", // tr
                "|^시[^도·・]|시[·・]?군[·・]?구",                            // ko-KR
            ),
        ),
        (
            FieldKind::AddressLevel1,
            concat!(
                "(united?.state|hist?.state|history?.state)",
                "|state|county|region|province",
                "|principality",                                                           // en-UK
                "|都道府県",                                                               // ja-JP
                "|estado|provincia",                                                       // pt-BR, pt-PT
                "|область",                                                                // ru
                "|省",                                                                     // zh-CN
                "|地區",                                                                   // zh-TW
                "|സംസ്ഥാനം",                                                                 // ml
                "|استان",                                                                  // fa
                "|राज्य",                                                                   // hi
                "|(?:(?:\\b|_|\\*)(?:eyalet|[şs]ehir|[i̇ii̇]l(?:imiz)?|kent)(?:\\b|_|\\*))", // tr
                "|^시[·・]?도",                                                            // ko-KR
            ),
        ),
        (
            FieldKind::PostalCode,
            concat!(
                "zip|postal|post.*code|pcode",
                "|pin.?code",                    // en-IN
                "|postleitzahl",                 // de-DE
                "|\\bcp\\b",                     // es
                "|\\bcdp\\b",                    // fr-FR
                "|\\bcap\\b",                    // it-IT
                "|郵便番号",                     // ja-JP
                "|codigo|codpos|\\bcep\\b",      // pt-BR, pt-PT
                "|почтовый.?индекс",             // ru
                "|पिन.?कोड",                     // hi
                "|പിന്‍കോഡ്",                       // ml
                "|邮政编码|邮编",                // zh-CN
                "|郵遞區號",                     // zh-TW
                "|(?:\\b|_)posta kodu(?:\\b|_)", // tr
                "|우편.?번호",                   // ko-KR
            ),
        ),
        (
            FieldKind::Country,
            concat!(
                "country|countries",
                "|país|pais",                                             // es
                "|((?:\\b|_)land(?:\\b|_).*mark)|(?:\\b|_)land(?:\\b|_)", // de-DE landmark is a type in india.
                "|(入国|出国)",
                "|国",                                   // ja-JP
                "|国家",                                 // zh-CN
                "|국가|나라",                            // ko-KR
                "|(?:\\b|_)(?:ülke|ulce|ulke)(?:\\b|_)", // tr
                "|کشور",                                 // fa
                                                         // ==== Name Fields ====
            ),
        ),
        (
            FieldKind::CcName,
            concat!(
                "card.?(?:holder|owner)|name.*(?:\\b)?on(?:\\b)?.*card",
                "|^(?:credit[-\\s]?card|card).*name|cc.?full.?name",
                "|karteninhaber",                  // de-DE
                "|nombre.*tarjeta",                // es
                "|nom.*carte",                     // fr-FR
                "|nome.*cart",                     // it-IT
                "|名前",                           // ja-JP
                "|имя.*карты",                     // ru
                "|信用卡开户名|开户名|持卡人姓名", // zh-CN
                "|持卡人姓名",                     // zh-TW
            ),
        ),
        (
            FieldKind::Name,
            concat!(
                "^name|full.?name|your.?name|customer.?name|bill.?name|ship.?name",
                "|name.*first.*last|firstandlastname",
                "|nombre.*y.*apellidos",                       // es
                "|^nom(?:$|[^bo]|b$|b[^r]|br$|br[^e])",        // fr-FR
                "|お名前|氏名",                                // ja-JP
                "|^nome",                                      // pt-BR, pt-PT
                "|نام.*نام.*خانوادگی",                         // fa
                "|姓名",                                       // zh-CN
                "|(?:\\b|_|\\*)ad[ı]? soyad[ı]?(?:\\b|_|\\*)", // tr
                "|성명",                                       // ko-KR
            ),
        ),
        (
            FieldKind::GivenName,
            concat!(
                "first.*name|initials|fname|first$|given.*name",
                "|vorname",                                                    // de-DE
                "|nombre",                                                     // es
                "|forename|prénom|prenom",                                     // fr-FR
                "|(?:^|[^\\p{L}\\p{N}])名(?:[^\\p{L}\\p{N}]|$)",               // ja-JP
                "|nome",                                                       // pt-BR, pt-PT
                "|имя",                                                        // ru
                "|نام",                                                        // fa
                "|이름",                                                       // ko-KR
                "|പേര്",                                                        // ml
                "|(?:\\b|_|\\*)(?:isim|ad|ad(?:i|ı|iniz|ınız)?)(?:\\b|_|\\*)", // tr
                "|नाम",                                                        // hi
            ),
        ),
        (
            FieldKind::AdditionalName,
            "middle.*name|mname|middle$|middle.*initial|m\\.i\\.|mi$|\\bmi\\b",
        ),
        (
            FieldKind::FamilyName,
            concat!(
                "last.*name|lname|surname|last$|secondname|family.*name",
                "|nachname",                                                      // de-DE
                "|apellidos?",                                                    // es
                "|famille|^nom(?:$|[^bo]|b$|b[^r]|br$|br[^e])",                   // fr-FR
                "|cognome",                                                       // it-IT
                "|姓",                                                            // ja-JP
                "|apelidos|surename|sobrenome",                                   // pt-BR, pt-PT
                "|фамилия",                                                       // ru
                "|نام.*خانوادگی",                                                 // fa
                "|उपनाम",                                                         // hi
                "|മറുപേര്",                                                         // ml
                "|(?:\\b|_|\\*)(?:soyisim|soyad(?:i|ı|iniz|ınız)?)(?:\\b|_|\\*)", // tr
                "|\\b성(?:[^명]|\\b)",                                            // ko-KR
                                                                                  // ==== Credit Card Fields ====
                                                                                  // Note: `cc-name` expression has been moved up, above `name`, in
                                                                                  // order to handle specialization through ordering.
            ),
        ),
        (
            FieldKind::CcNumber,
            concat!(
                "(?:add)?(?:card|cc|acct).?(?:number|#|no|num|field(?:[^s]|$)|pan)",
                "|(telefonnummer|hausnummer|personnummer|fødselsnummer)", // de-DE, sv-SE, no
                "|nummer",
                "|カード番号",          // ja-JP
                "|номер.*карты",        // ru
                "|信用卡号|信用卡号码", // zh-CN
                "|信用卡卡號",          // zh-TW
                "|카드",                // ko-KR
                // es/pt/fr
                "|((?:numero|número|numéro).*(?:document|fono|phone|réservation))|numero|número|numéro",
            ),
        ),
        (
            FieldKind::CcExpMonth,
            concat!(
                "expir|exp.*mo|exp.*date|ccmonth|cardmonth|addmonth",
                "|gueltig|gültig|monat", // de-DE
                "|fecha",                // es
                "|date.*exp",            // fr-FR
                "|scadenza",             // it-IT
                "|有効期限",             // ja-JP
                "|validade",             // pt-BR, pt-PT
                "|срок действия карты",  // ru
                "|月",                   // zh-CN
            ),
        ),
        (
            FieldKind::CcExpYear,
            concat!(
                "exp(?:[^a-hj-z]|$)|^/|(?:add)?year",
                "|ablaufdatum|gueltig|gültig|jahr", // de-DE
                "|fecha",                           // es
                "|scadenza",                        // it-IT
                "|有効期限",                        // ja-JP
                "|validade",                        // pt-BR, pt-PT
                "|срок действия карты",             // ru
                "|年|有效期",                       // zh-CN
            ),
        ),
        (
            FieldKind::CcExp,
            concat!(
                "expir|exp.*date|^expfield$",
                "|gueltig|gültig",      // de-DE
                "|fecha",               // es
                "|date.*exp",           // fr-FR
                "|scadenza",            // it-IT
                "|有効期限",            // ja-JP
                "|validade",            // pt-BR, pt-PT
                "|срок действия карты", // ru
            ),
        ),
        (
            FieldKind::CcCsc,
            concat!(
                "verification|card.?identification|security.?code|card.?code",
                "|security.?value",
                "|security.?number|card.?pin|c-v-v",
                // We omit this regexp in favor of being less generic.
                // See "Firefox-specific" rules for cc-csc
                // "|(cvn|cvv|cvc|csc|cvd|cid|ccv)(field)?" +
                "|\\bcid\\b",
            ),
        ),
    ],
    INDONESIAN,
];

/// Rules for labels only: their words are too common to look for in names and ids.
pub(super) const LABEL_RULE_SETS: &[RuleSet] = &[
    &[(
        FieldKind::AddressLine1,
        concat!(
            "(?:^\\W*address)",
            "|(?:address\\W*$)",
            "|(?:shipping|billing|mailing|pick.?up|drop.?off|delivery|sender|postal|",
            "recipient|home|work|office|school|business|mail)[\\s\\-]+address",
            "|address\\s+(?:of|for|to|from)",
            "|adresse",                                         // fr-FR
            "|indirizzo",                                       // it-IT
            "|住所",                                            // ja-JP
            "|地址",                                            // zh-CN
            "|((?:\\b|_)adres tarifi)|(?:\\b|_)adres(?:\\b|_)", // tr
            "|주소",                                            // ko-KR
            "|^alamat",                                         // id
            // Should contain street and any other address component, in any order
            "|street.*(?:house|building|apartment|floor)", // en
            "|(?:house|building|apartment|floor).*street",
            "|(?:sokak|cadde).*(?:apartman|bina|daire|mahalle)", // tr
            "|(?:apartman|bina|daire|mahalle).*(?:sokak|cadde)",
            "|улиц.*(?:дом|корпус|квартир|этаж)|(?:дом|корпус|квартир|этаж).*улиц", // ru
        ),
    )],
    &[(
        FieldKind::AddressLine2,
        concat!(
            "address|line",
            "|house|building|apartment|floor",                     // de-DE
            "|apartamento",                                        // pt
            "|adresse|maison|bâtiment|immeuble|appartement|étage", // fr-FR
            "|indirizzo",                                          // it-IT
            "|地址",                                               // zh-CN
            "|주소",                                               // ko-KR
            "|mieszkan(?:ie|ia)",                                  // pl-PL
        ),
    )],
];
