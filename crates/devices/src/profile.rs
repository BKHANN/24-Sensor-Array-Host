use crate::{Framing, MAX_FRAME, csv_tokens};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Number {
    #[default]
    Decimal,
    Signed16,
}

/// Stable keys identify channels independently of position and localized labels.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub key: String,
    pub name: String,
    pub unit: String,
    pub group: String,
    pub decimals: u8,
    #[serde(default)]
    pub number: Number,
    #[serde(default = "one")]
    pub scale: f64,
}

fn one() -> f64 {
    1.0
}

impl Field {
    pub(crate) fn new(key: String, group: &str, unit: &str, decimals: u8) -> Self {
        Self {
            name: key.clone(),
            key,
            group: group.into(),
            unit: unit.into(),
            decimals,
            number: Number::Decimal,
            scale: 1.0,
        }
    }

    pub fn legend(&self) -> String {
        if self.unit.is_empty() {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, self.unit)
        }
    }
}

/// Validated numbers for calculations and their lossless or protocol-formatted archive text.
/// A failed query is an error, never a fabricated sample of zeroes.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub values: Vec<f64>,
    pub csv: Vec<String>,
}

type Decoder = fn(&[Field], &[u8]) -> Result<Sample, String>;

/// Each read operation owns its wire format, output schema and decoder.
/// Write commands are deliberately separate and are never retried as reads.
#[derive(Debug)]
pub struct Query {
    pub id: &'static str,
    pub request: &'static [u8],
    pub framing: Framing,
    pub fields: Vec<Field>,
    pub(crate) decoder: Decoder,
}

impl Query {
    pub(crate) fn csv(fields: Vec<Field>) -> Self {
        Self {
            id: "data",
            request: b"data\r\n",
            fields,
            framing: Framing::Line,
            decoder: decimal_reply,
        }
    }

    pub fn csv_header(&self) -> String {
        let mut header = String::from("Time,elapsed-s");
        for field in &self.fields {
            header.push(',');
            header.push_str(&field.key);
        }
        header
    }

    pub fn decode(&self, frame: &[u8]) -> Result<Sample, String> {
        let sample = (self.decoder)(&self.fields, frame)?;
        if sample.values.len() != self.fields.len()
            || sample.csv.len() != self.fields.len()
            || sample.values.iter().any(|v| !v.is_finite())
        {
            return Err("测量值与设备定义不符".into());
        }
        Ok(sample)
    }
}

fn decimal_reply(fields: &[Field], frame: &[u8]) -> Result<Sample, String> {
    let tokens = csv_tokens(frame, fields.len())?;
    let mut values = Vec::with_capacity(fields.len());
    let mut csv = Vec::with_capacity(fields.len());
    for (token, field) in tokens.into_iter().zip(fields) {
        let raw = match field.number {
            Number::Decimal => token.parse::<f64>().ok(),
            Number::Signed16 => token.parse::<i16>().ok().map(f64::from),
        }
        .ok_or_else(|| format!("{} 的数值无效", field.key))?;
        let value = raw * field.scale;
        if !value.is_finite() {
            return Err(format!("{} 的数值超出范围", field.key));
        }
        values.push(value);
        csv.push(if field.scale == 1.0 {
            token.to_owned()
        } else {
            value.to_string()
        });
    }
    Ok(Sample { values, csv })
}

#[derive(Debug)]
pub struct Device {
    pub id: String,
    pub revision: u32,
    pub(crate) queries: Vec<Query>,
}

impl Device {
    pub fn queries(&self) -> &[Query] {
        &self.queries
    }

    pub fn query(&self, id: &str) -> Result<&Query, String> {
        self.queries
            .iter()
            .find(|query| query.id == id)
            .ok_or_else(|| format!("设备 {} 不支持操作 {id}", self.id))
    }
}

/// Configurable profiles describe known read-only CSV devices. Configuration
/// cannot inject commands, override a built-in protocol or enable heater writes.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CsvConfig {
    id: String,
    revision: u32,
    fields: Vec<Field>,
}

fn valid_key(key: &str) -> bool {
    key.starts_with(|c: char| c.is_ascii_alphabetic())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn load_csv_device(json: &str) -> Result<Device, String> {
    let cfg: CsvConfig = serde_json::from_str(json).map_err(|e| e.to_string())?;
    if cfg.revision == 0 || !valid_key(&cfg.id) || crate::builtin(&cfg.id).is_some() {
        return Err("设备编号或版本无效，不能覆盖内置设备".into());
    }
    // Every field needs at least one digit and one delimiter in a complete line.
    if cfg.fields.is_empty() || cfg.fields.len() > MAX_FRAME / 2 {
        return Err("设备字段数无效".into());
    }
    let mut keys = HashSet::from(["Time", "elapsed-s"]);
    for field in &cfg.fields {
        if !valid_key(&field.key) || !keys.insert(field.key.as_str()) {
            return Err(format!("字段名无效或重复：{}", field.key));
        }
        if field.name.trim().is_empty()
            || field.group.trim().is_empty()
            || [&field.name, &field.group, &field.unit]
                .iter()
                .any(|s| s.contains(char::is_control))
            || !field.scale.is_finite()
            || field.scale == 0.0
            || field.decimals > 15
        {
            return Err(format!("字段 {} 的配置无效", field.key));
        }
    }
    Ok(Device {
        id: cfg.id,
        revision: cfg.revision,
        queries: vec![Query::csv(cfg.fields)],
    })
}
