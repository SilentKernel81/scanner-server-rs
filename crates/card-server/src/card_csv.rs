//! The card files this server writes: one row shape, three formats (this app's own CSV, Moxfield's
//! collection CSV, Archidekt's). The collection export, the buy list and both sides of a trade
//! all go through here, so a format means the same columns wherever it is chosen.

/// One card as a row of an exported file.
#[derive(Debug, Clone, Default)]
pub struct CsvRow {
    pub quantity: i64,
    pub name: String,
    pub set_code: String,
    pub set_name: String,
    pub number: String,
    pub rarity: String,
    pub finish: String,
    pub condition: String,
    pub location: String,
    pub tags: String,
    pub price: Option<f64>,
    pub card_id: String,
    pub timestamp: String,
}

/// The formats offered: (id, label).
pub const FORMATS: [(&str, &str); 3] = [
    ("csv", "Card Scanner CSV (everything)"),
    ("moxfield", "Moxfield CSV"),
    ("archidekt", "Archidekt CSV"),
];

pub fn known(format: &str) -> bool {
    FORMATS.iter().any(|(id, _)| id.eq_ignore_ascii_case(format))
}

pub fn esc(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// The rows as a file in `format` (an unknown one writes this app's own CSV).
pub fn write(format: &str, rows: &[CsvRow]) -> String {
    let mut out = String::new();
    let price = |p: Option<f64>| p.map(|p| format!("{p:.2}")).unwrap_or_default();
    match format.to_ascii_lowercase().as_str() {
        "moxfield" => {
            out.push_str("Count,Tradelist Count,Name,Edition,Condition,Language,Foil,Tags,Last Modified,Collector Number,Alter,Proxy,Purchase Price\n");
            for i in rows {
                // A surge foil (legacy's finish, kept in an adopted others.db) is a foil
                let foil = match i.finish.as_str() {
                    "foil" | "surge" => "foil",
                    "etched" => "etched",
                    _ => "",
                };
                out.push_str(&format!(
                    "{},0,{},{},{},English,{},{},{},{},False,False,{}\n",
                    i.quantity,
                    esc(&i.name),
                    esc(&i.set_code.to_ascii_lowercase()),
                    esc(&i.condition),
                    foil,
                    esc(&i.tags),
                    esc(&i.timestamp),
                    esc(&i.number),
                    price(i.price)
                ));
            }
        }
        "archidekt" => {
            out.push_str("Quantity,Name,Finish,Condition,Date Added,Language,Purchase Price,Tags,Edition Name,Edition Code,Collector Number,Scryfall ID\n");
            for i in rows {
                let fin = match i.finish.as_str() {
                    "foil" | "surge" => "Foil",
                    "etched" => "Etched",
                    _ => "Normal",
                };
                out.push_str(&format!(
                    "{},{},{},{},{},EN,{},{},{},{},{},{}\n",
                    i.quantity,
                    esc(&i.name),
                    fin,
                    esc(&i.condition),
                    esc(&i.timestamp),
                    price(i.price),
                    esc(&i.tags),
                    esc(&i.set_name),
                    esc(&i.set_code),
                    esc(&i.number),
                    esc(&i.card_id)
                ));
            }
        }
        _ => {
            out.push_str("Quantity,Name,Set Code,Set Name,Collector Number,Rarity,Finish,Condition,Location,Tags,Price USD,Scryfall ID,Timestamp\n");
            for i in rows {
                out.push_str(&format!(
                    "{},{},{},{},{},{},{},{},{},{},{},{},{}\n",
                    i.quantity,
                    esc(&i.name),
                    esc(&i.set_code),
                    esc(&i.set_name),
                    esc(&i.number),
                    esc(&i.rarity),
                    esc(&i.finish),
                    esc(&i.condition),
                    esc(&i.location),
                    esc(&i.tags),
                    price(i.price),
                    esc(&i.card_id),
                    esc(&i.timestamp)
                ));
            }
        }
    }
    out
}

/// A name for a downloaded file: letters, digits, `-` and `_` only.
pub fn file_slug(name: &str, fallback: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect();
    while s.contains("__") {
        s = s.replace("__", "_");
    }
    let s = s.trim_matches('_').to_string();
    if s.is_empty() { fallback.to_string() } else { s }
}
