use crate::script::{Draft, Meter, Plan};
use chrono::Local;
use devices::{Device, Field, Sample, heating};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    Board,
    Gas,
}
impl Role {
    pub fn label(self) -> &'static str {
        match self {
            Self::Board => "阵列板",
            Self::Gas => "流量计总线",
        }
    }
    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Port {
    pub name: String,
    pub baud: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Group {
    pub query: String,
    pub file: String,
    pub fields: Vec<Field>,
}

impl Group {
    pub fn header(&self) -> String {
        let mut s = String::from("Time,elapsed-s");
        for f in &self.fields {
            s.push(',');
            s.push_str(&f.key);
        }
        s
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Schema {
    pub id: String,
    pub revision: u32,
    pub groups: Vec<Group>,
    /// Logical channel numbers, in physical display order.
    pub layout: Vec<Vec<usize>>,
}
impl Schema {
    pub fn from_device(d: &Device) -> Self {
        let groups = d
            .queries()
            .iter()
            .enumerate()
            .map(|(i, q)| Group {
                query: q.id.into(),
                fields: q.fields.clone(),
                file: match (i, q.id) {
                    (0, _) => "sensor.csv".into(),
                    (_, "status") => "heating.csv".into(),
                    _ => format!("query{i}.csv"),
                },
            })
            .collect();
        let layout = if d.id == "array24" {
            (0..4)
                .map(|r| (1..=6).rev().map(|n| r * 6 + n).collect())
                .collect()
        } else {
            vec![]
        };
        Self {
            id: d.id.clone(),
            revision: d.revision,
            groups,
            layout,
        }
    }
    pub fn array(&self) -> bool {
        self.id == "array24"
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heat {
    pub power: bool,
    pub limit_mw: u16,
    pub values: Vec<String>,
}

impl Heat {
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        let mode = if self.power {
            heating::Mode::Power {
                limit_mw: self.limit_mw,
            }
        } else {
            heating::Mode::Voltage
        };
        heating::encode_settings(
            mode,
            &self.values.iter().map(String::as_str).collect::<Vec<_>>(),
        )
    }
    pub fn unit(&self) -> &'static str {
        if self.power { "mW" } else { "mV" }
    }
    pub fn mode(&self) -> &'static str {
        if self.power { "恒功率" } else { "恒电压" }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Recipe {
    pub draft: Draft,
    pub source: String,
    pub modified: bool,
    pub meters: Vec<Meter>,
    pub extra: u64,
}
impl Recipe {
    pub fn plan(&self) -> Result<Plan, String> {
        let mut p = self.draft.compile(&self.meters, self.extra)?;
        p.source.clone_from(&self.source);
        p.modified = self.modified;
        Ok(p)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Start {
    pub root: PathBuf,
    pub name: String,
    pub interval: u64,
    pub recipe: Option<Recipe>,
}

impl Start {
    pub fn validate(&self) -> Result<Option<Plan>, String> {
        if self.root.as_os_str().is_empty() {
            return Err("请选择保存根目录".into());
        }
        if self.name.trim().is_empty()
            || self.name.trim() != self.name
            || self.name.ends_with('.')
            || self
                .name
                .chars()
                .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
        {
            return Err("实验名称为空或包含无效文件名字符".into());
        }
        if ![60, 300].contains(&self.interval) {
            return Err("保存间隔应为 1 或 5 分钟".into());
        }
        self.recipe.as_ref().map(Recipe::plan).transpose()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frontier {
    pub last: Option<u64>,
    pub complete: Option<u64>,
    pub sensor: Option<u64>,
    pub heating: Option<u64>,
}
impl Frontier {
    pub fn observe(&mut self, row: &Row) {
        self.last = Some(row.sec);
        if row.readings.iter().all(Option::is_some) {
            self.complete = self.last
        }
        if row.readings.first().is_some_and(Option::is_some) {
            self.sensor = self.last
        }
        if row.readings.get(1).is_some_and(Option::is_some) {
            self.heating = self.last
        }
    }
    pub fn rows(&self) -> u64 {
        self.last.map_or(0, |v| v.saturating_add(1))
    }
}
#[derive(Debug, Clone)]
pub struct Row {
    pub sec: u64,
    pub readings: Vec<Option<Sample>>,
    pub gas: std::collections::BTreeMap<u32, devices::mfc::Reading>,
}

#[derive(Debug, Clone, Default)]
pub struct Point {
    pub sec: u64,
    pub values: Vec<Option<Arc<[f64]>>>,
}
impl From<&Row> for Point {
    fn from(row: &Row) -> Self {
        Self {
            sec: row.sec,
            values: row
                .readings
                .iter()
                .map(|s| s.as_ref().map(|v| v.values.clone().into()))
                .collect(),
        }
    }
}
impl Point {
    pub fn value(&self, group: usize, key: usize) -> Option<f64> {
        self.values
            .get(group)?
            .as_ref()?
            .get(key)
            .copied()
            .filter(|v| v.is_finite())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Running,
    Completed,
    Stopped,
    Fault,
    Sleep,
    Storage,
}
impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "运行中",
            Self::Completed => "正常完成",
            Self::Stopped => "手动停止",
            Self::Fault => "设备故障",
            Self::Sleep => "休眠中断",
            Self::Storage => "保存失败",
        }
    }
    pub fn fault(self) -> bool {
        matches!(self, Self::Fault | Self::Sleep | Self::Storage)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub at: String,
    pub sec: Option<u64>,
    pub kind: String,
    pub message: String,
    #[serde(skip_serializing_if = "serde_json::Value::is_null", default)]
    pub detail: serde_json::Value,
}
impl Event {
    pub fn new(sec: Option<u64>, kind: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            at: stamp(),
            sec,
            kind: kind.into(),
            message: message.into(),
            detail: serde_json::Value::Null,
        }
    }
    pub fn detail(mut self, value: serde_json::Value) -> Self {
        self.detail = value;
        self
    }
}

pub fn stamp() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string()
}

#[derive(Default, Debug, Clone, Serialize, Deserialize)]
pub struct Progress {
    pub file: String,
    pub confirmed: u64,
    pub error: Option<String>,
    pub recovery: Option<String>,
    pub recovered: u64,
    pub recovery_error: Option<String>,
}
impl Progress {
    pub fn ok(&self) -> bool {
        self.error.is_none()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Receipt {
    Unsent,
    Waiting,
    Retry,
    Confirmed,
    Unconfirmed,
}
impl Receipt {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unsent => "未执行",
            Self::Waiting => "等待应答",
            Self::Retry => "待补发",
            Self::Confirmed => "已应答",
            Self::Unconfirmed => "未确认",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Delivery {
    pub id: u32,
    pub address: u8,
    pub percent: String,
    pub attempts: u8,
    #[serde(default)]
    pub sent_at: Option<String>,
    #[serde(default)]
    pub result_at: Option<String>,
    pub status: Receipt,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meta {
    pub format: u32,
    pub name: String,
    pub kind: String,
    pub simulated: bool,
    pub started: String,
    pub ended: Option<String>,
    pub outcome: Outcome,
    pub reason: String,
    pub ports: [Option<Port>; 2],
    pub schema: Schema,
    pub initial_heat: Option<Heat>,
    pub plan: Option<Arc<Plan>>,
    pub frontier: Frontier,
    pub files: Vec<Progress>,
    pub finish: Vec<Delivery>,
    pub events: Vec<Event>,
}
impl Meta {
    pub fn clean(&self) -> bool {
        self.files.iter().all(Progress::ok)
            && self.finish.iter().all(|d| d.status == Receipt::Confirmed)
            && self
                .plan
                .as_ref()
                .is_none_or(|p| p.meters.len() == self.finish.len())
    }
    pub fn tables(&self) -> Vec<(String, String)> {
        let mut tables = self
            .schema
            .groups
            .iter()
            .map(|g| (g.file.clone(), g.header()))
            .collect::<Vec<_>>();
        if let Some(p) = &self.plan {
            let header = if self.format == 2 {
                p.measured_header()
            } else {
                p.header()
            };
            tables.push(("mfc.csv".into(), header))
        }
        tables
    }
}
