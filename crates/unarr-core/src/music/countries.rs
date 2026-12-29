//! Lidarr's `IsoCountries`: the release countries MusicBrainz names
//! (`wiki.musicbrainz.org/Release_Country`), found by code or by name.

/// `IsoCountry`.
#[derive(Debug, PartialEq, Eq)]
pub struct IsoCountry {
    pub two_letter_code: &'static str,
    pub name: &'static str,
}

pub static ALL: &[IsoCountry] = &[
    IsoCountry {
        two_letter_code: "AF",
        name: "Afghanistan",
    },
    IsoCountry {
        two_letter_code: "AX",
        name: "Åland Islands",
    },
    IsoCountry {
        two_letter_code: "AL",
        name: "Albania",
    },
    IsoCountry {
        two_letter_code: "DZ",
        name: "Algeria",
    },
    IsoCountry {
        two_letter_code: "AS",
        name: "American Samoa",
    },
    IsoCountry {
        two_letter_code: "AD",
        name: "Andorra",
    },
    IsoCountry {
        two_letter_code: "AO",
        name: "Angola",
    },
    IsoCountry {
        two_letter_code: "AI",
        name: "Anguilla",
    },
    IsoCountry {
        two_letter_code: "AQ",
        name: "Antarctica",
    },
    IsoCountry {
        two_letter_code: "AG",
        name: "Antigua and Barbuda",
    },
    IsoCountry {
        two_letter_code: "AR",
        name: "Argentina",
    },
    IsoCountry {
        two_letter_code: "AM",
        name: "Armenia",
    },
    IsoCountry {
        two_letter_code: "AW",
        name: "Aruba",
    },
    IsoCountry {
        two_letter_code: "AU",
        name: "Australia",
    },
    IsoCountry {
        two_letter_code: "AT",
        name: "Austria",
    },
    IsoCountry {
        two_letter_code: "AZ",
        name: "Azerbaijan",
    },
    IsoCountry {
        two_letter_code: "BS",
        name: "Bahamas",
    },
    IsoCountry {
        two_letter_code: "BH",
        name: "Bahrain",
    },
    IsoCountry {
        two_letter_code: "BD",
        name: "Bangladesh",
    },
    IsoCountry {
        two_letter_code: "BB",
        name: "Barbados",
    },
    IsoCountry {
        two_letter_code: "BY",
        name: "Belarus",
    },
    IsoCountry {
        two_letter_code: "BE",
        name: "Belgium",
    },
    IsoCountry {
        two_letter_code: "BZ",
        name: "Belize",
    },
    IsoCountry {
        two_letter_code: "BJ",
        name: "Benin",
    },
    IsoCountry {
        two_letter_code: "BM",
        name: "Bermuda",
    },
    IsoCountry {
        two_letter_code: "BT",
        name: "Bhutan",
    },
    IsoCountry {
        two_letter_code: "BO",
        name: "Bolivia",
    },
    IsoCountry {
        two_letter_code: "BA",
        name: "Bosnia and Herzegovina",
    },
    IsoCountry {
        two_letter_code: "BW",
        name: "Botswana",
    },
    IsoCountry {
        two_letter_code: "BV",
        name: "Bouvet Island",
    },
    IsoCountry {
        two_letter_code: "BR",
        name: "Brazil",
    },
    IsoCountry {
        two_letter_code: "IO",
        name: "British Indian Ocean Territory",
    },
    IsoCountry {
        two_letter_code: "BN",
        name: "Brunei Darussalam",
    },
    IsoCountry {
        two_letter_code: "BG",
        name: "Bulgaria",
    },
    IsoCountry {
        two_letter_code: "BF",
        name: "Burkina Faso",
    },
    IsoCountry {
        two_letter_code: "BI",
        name: "Burundi",
    },
    IsoCountry {
        two_letter_code: "KH",
        name: "Cambodia",
    },
    IsoCountry {
        two_letter_code: "CM",
        name: "Cameroon",
    },
    IsoCountry {
        two_letter_code: "CA",
        name: "Canada",
    },
    IsoCountry {
        two_letter_code: "CV",
        name: "Cape Verde",
    },
    IsoCountry {
        two_letter_code: "KY",
        name: "Cayman Islands",
    },
    IsoCountry {
        two_letter_code: "CF",
        name: "Central African Republic",
    },
    IsoCountry {
        two_letter_code: "TD",
        name: "Chad",
    },
    IsoCountry {
        two_letter_code: "CL",
        name: "Chile",
    },
    IsoCountry {
        two_letter_code: "CN",
        name: "China",
    },
    IsoCountry {
        two_letter_code: "CX",
        name: "Christmas Island",
    },
    IsoCountry {
        two_letter_code: "CC",
        name: "Cocos (Keeling) Islands",
    },
    IsoCountry {
        two_letter_code: "CO",
        name: "Colombia",
    },
    IsoCountry {
        two_letter_code: "KM",
        name: "Comoros",
    },
    IsoCountry {
        two_letter_code: "CG",
        name: "Congo",
    },
    IsoCountry {
        two_letter_code: "CD",
        name: "Congo, The Democratic Republic of the",
    },
    IsoCountry {
        two_letter_code: "CK",
        name: "Cook Islands",
    },
    IsoCountry {
        two_letter_code: "CR",
        name: "Costa Rica",
    },
    IsoCountry {
        two_letter_code: "CI",
        name: "Cote d'Ivoire",
    },
    IsoCountry {
        two_letter_code: "HR",
        name: "Croatia",
    },
    IsoCountry {
        two_letter_code: "CU",
        name: "Cuba",
    },
    IsoCountry {
        two_letter_code: "CY",
        name: "Cyprus",
    },
    IsoCountry {
        two_letter_code: "XC",
        name: "Czechoslovakia",
    },
    IsoCountry {
        two_letter_code: "CZ",
        name: "Czech Republic",
    },
    IsoCountry {
        two_letter_code: "DK",
        name: "Denmark",
    },
    IsoCountry {
        two_letter_code: "DJ",
        name: "Djibouti",
    },
    IsoCountry {
        two_letter_code: "DM",
        name: "Dominica",
    },
    IsoCountry {
        two_letter_code: "DO",
        name: "Dominican Republic",
    },
    IsoCountry {
        two_letter_code: "XG",
        name: "East Germany",
    },
    IsoCountry {
        two_letter_code: "EC",
        name: "Ecuador",
    },
    IsoCountry {
        two_letter_code: "EG",
        name: "Egypt",
    },
    IsoCountry {
        two_letter_code: "SV",
        name: "El Salvador",
    },
    IsoCountry {
        two_letter_code: "GQ",
        name: "Equatorial Guinea",
    },
    IsoCountry {
        two_letter_code: "ER",
        name: "Eritrea",
    },
    IsoCountry {
        two_letter_code: "EE",
        name: "Estonia",
    },
    IsoCountry {
        two_letter_code: "ET",
        name: "Ethiopia",
    },
    IsoCountry {
        two_letter_code: "XE",
        name: "Europe",
    },
    IsoCountry {
        two_letter_code: "FK",
        name: "Falkland Islands (Malvinas)",
    },
    IsoCountry {
        two_letter_code: "FO",
        name: "Faroe Islands",
    },
    IsoCountry {
        two_letter_code: "FJ",
        name: "Fiji",
    },
    IsoCountry {
        two_letter_code: "FI",
        name: "Finland",
    },
    IsoCountry {
        two_letter_code: "FR",
        name: "France",
    },
    IsoCountry {
        two_letter_code: "GF",
        name: "French Guiana",
    },
    IsoCountry {
        two_letter_code: "PF",
        name: "French Polynesia",
    },
    IsoCountry {
        two_letter_code: "TF",
        name: "French Southern Territories",
    },
    IsoCountry {
        two_letter_code: "GA",
        name: "Gabon",
    },
    IsoCountry {
        two_letter_code: "GM",
        name: "Gambia",
    },
    IsoCountry {
        two_letter_code: "GE",
        name: "Georgia",
    },
    IsoCountry {
        two_letter_code: "DE",
        name: "Germany",
    },
    IsoCountry {
        two_letter_code: "GH",
        name: "Ghana",
    },
    IsoCountry {
        two_letter_code: "GI",
        name: "Gibraltar",
    },
    IsoCountry {
        two_letter_code: "GR",
        name: "Greece",
    },
    IsoCountry {
        two_letter_code: "GL",
        name: "Greenland",
    },
    IsoCountry {
        two_letter_code: "GD",
        name: "Grenada",
    },
    IsoCountry {
        two_letter_code: "GP",
        name: "Guadeloupe",
    },
    IsoCountry {
        two_letter_code: "GU",
        name: "Guam",
    },
    IsoCountry {
        two_letter_code: "GT",
        name: "Guatemala",
    },
    IsoCountry {
        two_letter_code: "GG",
        name: "Guernsey",
    },
    IsoCountry {
        two_letter_code: "GN",
        name: "Guinea",
    },
    IsoCountry {
        two_letter_code: "GW",
        name: "Guinea-Bissau",
    },
    IsoCountry {
        two_letter_code: "GY",
        name: "Guyana",
    },
    IsoCountry {
        two_letter_code: "HT",
        name: "Haiti",
    },
    IsoCountry {
        two_letter_code: "HM",
        name: "Heard and Mc Donald Islands",
    },
    IsoCountry {
        two_letter_code: "HN",
        name: "Honduras",
    },
    IsoCountry {
        two_letter_code: "HK",
        name: "Hong Kong",
    },
    IsoCountry {
        two_letter_code: "HU",
        name: "Hungary",
    },
    IsoCountry {
        two_letter_code: "IS",
        name: "Iceland",
    },
    IsoCountry {
        two_letter_code: "IN",
        name: "India",
    },
    IsoCountry {
        two_letter_code: "ID",
        name: "Indonesia",
    },
    IsoCountry {
        two_letter_code: "IR",
        name: "Iran (Islamic Republic of)",
    },
    IsoCountry {
        two_letter_code: "IQ",
        name: "Iraq",
    },
    IsoCountry {
        two_letter_code: "IE",
        name: "Ireland",
    },
    IsoCountry {
        two_letter_code: "IM",
        name: "Isle of Man",
    },
    IsoCountry {
        two_letter_code: "IL",
        name: "Israel",
    },
    IsoCountry {
        two_letter_code: "IT",
        name: "Italy",
    },
    IsoCountry {
        two_letter_code: "JM",
        name: "Jamaica",
    },
    IsoCountry {
        two_letter_code: "JP",
        name: "Japan",
    },
    IsoCountry {
        two_letter_code: "JE",
        name: "Jersey",
    },
    IsoCountry {
        two_letter_code: "JO",
        name: "Jordan",
    },
    IsoCountry {
        two_letter_code: "KZ",
        name: "Kazakhstan",
    },
    IsoCountry {
        two_letter_code: "KE",
        name: "Kenya",
    },
    IsoCountry {
        two_letter_code: "KI",
        name: "Kiribati",
    },
    IsoCountry {
        two_letter_code: "KP",
        name: "Korea (North), Democratic People's Republic of",
    },
    IsoCountry {
        two_letter_code: "KR",
        name: "Korea (South), Republic of",
    },
    IsoCountry {
        two_letter_code: "KW",
        name: "Kuwait",
    },
    IsoCountry {
        two_letter_code: "KG",
        name: "Kyrgyzstan",
    },
    IsoCountry {
        two_letter_code: "LA",
        name: "Lao People's Democratic Republic",
    },
    IsoCountry {
        two_letter_code: "LV",
        name: "Latvia",
    },
    IsoCountry {
        two_letter_code: "LB",
        name: "Lebanon",
    },
    IsoCountry {
        two_letter_code: "LS",
        name: "Lesotho",
    },
    IsoCountry {
        two_letter_code: "LR",
        name: "Liberia",
    },
    IsoCountry {
        two_letter_code: "LY",
        name: "Libyan Arab Jamahiriya",
    },
    IsoCountry {
        two_letter_code: "LI",
        name: "Liechtenstein",
    },
    IsoCountry {
        two_letter_code: "LT",
        name: "Lithuania",
    },
    IsoCountry {
        two_letter_code: "LU",
        name: "Luxembourg",
    },
    IsoCountry {
        two_letter_code: "MO",
        name: "Macau",
    },
    IsoCountry {
        two_letter_code: "MK",
        name: "Macedonia, The Former Yugoslav Republic of",
    },
    IsoCountry {
        two_letter_code: "MG",
        name: "Madagascar",
    },
    IsoCountry {
        two_letter_code: "MW",
        name: "Malawi",
    },
    IsoCountry {
        two_letter_code: "MY",
        name: "Malaysia",
    },
    IsoCountry {
        two_letter_code: "MV",
        name: "Maldives",
    },
    IsoCountry {
        two_letter_code: "ML",
        name: "Mali",
    },
    IsoCountry {
        two_letter_code: "MT",
        name: "Malta",
    },
    IsoCountry {
        two_letter_code: "MH",
        name: "Marshall Islands",
    },
    IsoCountry {
        two_letter_code: "MQ",
        name: "Martinique",
    },
    IsoCountry {
        two_letter_code: "MR",
        name: "Mauritania",
    },
    IsoCountry {
        two_letter_code: "MU",
        name: "Mauritius",
    },
    IsoCountry {
        two_letter_code: "YT",
        name: "Mayotte",
    },
    IsoCountry {
        two_letter_code: "MX",
        name: "Mexico",
    },
    IsoCountry {
        two_letter_code: "FM",
        name: "Micronesia, Federated States of",
    },
    IsoCountry {
        two_letter_code: "MD",
        name: "Moldova, Republic of",
    },
    IsoCountry {
        two_letter_code: "MC",
        name: "Monaco",
    },
    IsoCountry {
        two_letter_code: "MN",
        name: "Mongolia",
    },
    IsoCountry {
        two_letter_code: "ME",
        name: "Montenegro",
    },
    IsoCountry {
        two_letter_code: "MS",
        name: "Montserrat",
    },
    IsoCountry {
        two_letter_code: "MA",
        name: "Morocco",
    },
    IsoCountry {
        two_letter_code: "MZ",
        name: "Mozambique",
    },
    IsoCountry {
        two_letter_code: "MM",
        name: "Myanmar",
    },
    IsoCountry {
        two_letter_code: "NA",
        name: "Namibia",
    },
    IsoCountry {
        two_letter_code: "NR",
        name: "Nauru",
    },
    IsoCountry {
        two_letter_code: "NP",
        name: "Nepal",
    },
    IsoCountry {
        two_letter_code: "NL",
        name: "Netherlands",
    },
    IsoCountry {
        two_letter_code: "AN",
        name: "Netherlands Antilles",
    },
    IsoCountry {
        two_letter_code: "NC",
        name: "New Caledonia",
    },
    IsoCountry {
        two_letter_code: "NZ",
        name: "New Zealand",
    },
    IsoCountry {
        two_letter_code: "NI",
        name: "Nicaragua",
    },
    IsoCountry {
        two_letter_code: "NE",
        name: "Niger",
    },
    IsoCountry {
        two_letter_code: "NG",
        name: "Nigeria",
    },
    IsoCountry {
        two_letter_code: "NU",
        name: "Niue",
    },
    IsoCountry {
        two_letter_code: "NF",
        name: "Norfolk Island",
    },
    IsoCountry {
        two_letter_code: "MP",
        name: "Northern Mariana Islands",
    },
    IsoCountry {
        two_letter_code: "NO",
        name: "Norway",
    },
    IsoCountry {
        two_letter_code: "OM",
        name: "Oman",
    },
    IsoCountry {
        two_letter_code: "PK",
        name: "Pakistan",
    },
    IsoCountry {
        two_letter_code: "PW",
        name: "Palau",
    },
    IsoCountry {
        two_letter_code: "PS",
        name: "Palestinian Territory",
    },
    IsoCountry {
        two_letter_code: "PA",
        name: "Panama",
    },
    IsoCountry {
        two_letter_code: "PG",
        name: "Papua New Guinea",
    },
    IsoCountry {
        two_letter_code: "PY",
        name: "Paraguay",
    },
    IsoCountry {
        two_letter_code: "PE",
        name: "Peru",
    },
    IsoCountry {
        two_letter_code: "PH",
        name: "Philippines",
    },
    IsoCountry {
        two_letter_code: "PN",
        name: "Pitcairn",
    },
    IsoCountry {
        two_letter_code: "PL",
        name: "Poland",
    },
    IsoCountry {
        two_letter_code: "PT",
        name: "Portugal",
    },
    IsoCountry {
        two_letter_code: "PR",
        name: "Puerto Rico",
    },
    IsoCountry {
        two_letter_code: "QA",
        name: "Qatar",
    },
    IsoCountry {
        two_letter_code: "RE",
        name: "Reunion",
    },
    IsoCountry {
        two_letter_code: "RO",
        name: "Romania",
    },
    IsoCountry {
        two_letter_code: "RU",
        name: "Russian Federation",
    },
    IsoCountry {
        two_letter_code: "RW",
        name: "Rwanda",
    },
    IsoCountry {
        two_letter_code: "BL",
        name: "Saint Barthélemy",
    },
    IsoCountry {
        two_letter_code: "SH",
        name: "Saint Helena",
    },
    IsoCountry {
        two_letter_code: "KN",
        name: "Saint Kitts and Nevis",
    },
    IsoCountry {
        two_letter_code: "LC",
        name: "Saint Lucia",
    },
    IsoCountry {
        two_letter_code: "MF",
        name: "Saint Martin",
    },
    IsoCountry {
        two_letter_code: "PM",
        name: "Saint Pierre and Miquelon",
    },
    IsoCountry {
        two_letter_code: "VC",
        name: "Saint Vincent and The Grenadines",
    },
    IsoCountry {
        two_letter_code: "WS",
        name: "Samoa",
    },
    IsoCountry {
        two_letter_code: "SM",
        name: "San Marino",
    },
    IsoCountry {
        two_letter_code: "ST",
        name: "Sao Tome and Principe",
    },
    IsoCountry {
        two_letter_code: "SA",
        name: "Saudi Arabia",
    },
    IsoCountry {
        two_letter_code: "SN",
        name: "Senegal",
    },
    IsoCountry {
        two_letter_code: "RS",
        name: "Serbia",
    },
    IsoCountry {
        two_letter_code: "CS",
        name: "Serbia and Montenegro",
    },
    IsoCountry {
        two_letter_code: "SC",
        name: "Seychelles",
    },
    IsoCountry {
        two_letter_code: "SL",
        name: "Sierra Leone",
    },
    IsoCountry {
        two_letter_code: "SG",
        name: "Singapore",
    },
    IsoCountry {
        two_letter_code: "SK",
        name: "Slovakia",
    },
    IsoCountry {
        two_letter_code: "SI",
        name: "Slovenia",
    },
    IsoCountry {
        two_letter_code: "SB",
        name: "Solomon Islands",
    },
    IsoCountry {
        two_letter_code: "SO",
        name: "Somalia",
    },
    IsoCountry {
        two_letter_code: "ZA",
        name: "South Africa",
    },
    IsoCountry {
        two_letter_code: "GS",
        name: "South Georgia and the South Sandwich Islands",
    },
    IsoCountry {
        two_letter_code: "SU",
        name: "Soviet Union",
    },
    IsoCountry {
        two_letter_code: "ES",
        name: "Spain",
    },
    IsoCountry {
        two_letter_code: "LK",
        name: "Sri Lanka",
    },
    IsoCountry {
        two_letter_code: "SD",
        name: "Sudan",
    },
    IsoCountry {
        two_letter_code: "SR",
        name: "Suriname",
    },
    IsoCountry {
        two_letter_code: "SJ",
        name: "Svalbard and Jan Mayen",
    },
    IsoCountry {
        two_letter_code: "SZ",
        name: "Swaziland",
    },
    IsoCountry {
        two_letter_code: "SE",
        name: "Sweden",
    },
    IsoCountry {
        two_letter_code: "CH",
        name: "Switzerland",
    },
    IsoCountry {
        two_letter_code: "SY",
        name: "Syrian Arab Republic",
    },
    IsoCountry {
        two_letter_code: "TW",
        name: "Taiwan",
    },
    IsoCountry {
        two_letter_code: "TJ",
        name: "Tajikistan",
    },
    IsoCountry {
        two_letter_code: "TZ",
        name: "Tanzania, United Republic of",
    },
    IsoCountry {
        two_letter_code: "TH",
        name: "Thailand",
    },
    IsoCountry {
        two_letter_code: "TL",
        name: "Timor-Leste",
    },
    IsoCountry {
        two_letter_code: "TG",
        name: "Togo",
    },
    IsoCountry {
        two_letter_code: "TK",
        name: "Tokelau",
    },
    IsoCountry {
        two_letter_code: "TO",
        name: "Tonga",
    },
    IsoCountry {
        two_letter_code: "TT",
        name: "Trinidad and Tobago",
    },
    IsoCountry {
        two_letter_code: "TN",
        name: "Tunisia",
    },
    IsoCountry {
        two_letter_code: "TR",
        name: "Turkey",
    },
    IsoCountry {
        two_letter_code: "TM",
        name: "Turkmenistan",
    },
    IsoCountry {
        two_letter_code: "TC",
        name: "Turks and Caicos Islands",
    },
    IsoCountry {
        two_letter_code: "TV",
        name: "Tuvalu",
    },
    IsoCountry {
        two_letter_code: "UG",
        name: "Uganda",
    },
    IsoCountry {
        two_letter_code: "UA",
        name: "Ukraine",
    },
    IsoCountry {
        two_letter_code: "AE",
        name: "United Arab Emirates",
    },
    IsoCountry {
        two_letter_code: "GB",
        name: "United Kingdom",
    },
    IsoCountry {
        two_letter_code: "US",
        name: "United States",
    },
    IsoCountry {
        two_letter_code: "UM",
        name: "United States Minor Outlying Islands",
    },
    IsoCountry {
        two_letter_code: "XU",
        name: "[Unknown Country]",
    },
    IsoCountry {
        two_letter_code: "UY",
        name: "Uruguay",
    },
    IsoCountry {
        two_letter_code: "UZ",
        name: "Uzbekistan",
    },
    IsoCountry {
        two_letter_code: "VU",
        name: "Vanuatu",
    },
    IsoCountry {
        two_letter_code: "VA",
        name: "Vatican City State (Holy See)",
    },
    IsoCountry {
        two_letter_code: "VE",
        name: "Venezuela",
    },
    IsoCountry {
        two_letter_code: "VN",
        name: "Viet Nam",
    },
    IsoCountry {
        two_letter_code: "VG",
        name: "Virgin Islands, British",
    },
    IsoCountry {
        two_letter_code: "VI",
        name: "Virgin Islands, U.S.",
    },
    IsoCountry {
        two_letter_code: "WF",
        name: "Wallis and Futuna Islands",
    },
    IsoCountry {
        two_letter_code: "EH",
        name: "Western Sahara",
    },
    IsoCountry {
        two_letter_code: "XW",
        name: "[Worldwide]",
    },
    IsoCountry {
        two_letter_code: "YE",
        name: "Yemen",
    },
    IsoCountry {
        two_letter_code: "YU",
        name: "Yugoslavia",
    },
    IsoCountry {
        two_letter_code: "ZM",
        name: "Zambia",
    },
    IsoCountry {
        two_letter_code: "ZW",
        name: "Zimbabwe",
    },
];

/// `IsoCountries.Find`: two letters, three (the first two count), or the
/// name, case aside.
pub fn find(value: &str) -> Option<&'static IsoCountry> {
    if value.trim().is_empty() {
        return None;
    }
    let n = value.chars().count();
    if n == 2 || n == 3 {
        let code: String = value.chars().take(2).collect();
        ALL.iter().find(|c| c.two_letter_code.eq_ignore_ascii_case(&code))
    } else {
        let lower = value.to_lowercase();
        ALL.iter().find(|c| c.name.to_lowercase() == lower)
    }
}
