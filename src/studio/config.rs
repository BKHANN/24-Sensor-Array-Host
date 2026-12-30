use super::skin::Skin;
use experiment::{Port, archive, script::Meter};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct Curves {
    pub on: BTreeSet<String>,
    pub colors: BTreeMap<String, [u8; 3]>,
}
impl Curves {
    pub fn select(&mut self, key: &str, on: bool) {
        if on {
            self.on.insert(key.to_owned());
        } else {
            self.on.remove(key);
        }
    }
    pub fn toggle(&mut self, key: &str) {
        self.select(key, !self.on.contains(key))
    }
    pub fn color(&self, s: Skin, key: &str, index: usize) -> egui::Color32 {
        s.color(index, self.colors.get(key).copied())
    }
}
/// Deliberately excludes transient percent ceilings, active commands, heater
/// drafts, power limits, response states, and per-experiment execution state.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct MeterConfig {
    pub id: u32,
    pub name: String,
    pub address: u8,
    pub full_scale: f64,
}
impl MeterConfig {
    pub fn new(id: u32, address: u8) -> Self {
        Self {
            id,
            name: format!("MFC{id}"),
            address,
            full_scale: 200.,
        }
    }
    pub fn meter(&self, limit: f64) -> Meter {
        Meter {
            id: self.id,
            address: self.address,
            name: self.name.clone(),
            full_scale: self.full_scale,
            limit,
        }
    }
}
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    pub appearance: usize,
    pub palette: usize,
    pub scale: i8,
    pub curves: BTreeMap<String, Curves>,
    pub ports: [Port; 2],
    pub root: PathBuf,
    pub interval: u64,
    pub meters: Vec<MeterConfig>,
    pub first: u8,
    pub collapsed: bool,
    pub pinned: bool,
    pub extra_dirs: Vec<PathBuf>,
    pub recent: Option<PathBuf>,
    pub size: [f32; 2],
    pub position: Option<[f32; 2]>,
    pub split: f32,
    pub device: Option<PathBuf>,
    pub marks: bool,
    pub climate: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: 0,
            palette: 0,
            scale: 0,
            curves: BTreeMap::new(),
            ports: [0, 1].map(|_| Port {
                name: String::new(),
                baud: 115200,
            }),
            root: PathBuf::new(),
            interval: 60,
            meters: (1..=6).map(|n| MeterConfig::new(n, 37 + n as u8)).collect(),
            first: 38,
            collapsed: false,
            pinned: false,
            extra_dirs: vec![],
            recent: None,
            size: [1360., 860.],
            position: None,
            split: 0.655,
            device: None,
            marks: true,
            climate: true,
        }
    }
}
pub fn home(root: &Path, demo: bool) -> PathBuf {
    if demo {
        root.join("demo-workspace")
    } else {
        root.into()
    }
}
impl Settings {
    pub fn read(home: &Path) -> Self {
        let mut v = archive::load_json::<Self>(&home.join("studio.json")).unwrap_or_default();
        if v.root.as_os_str().is_empty() {
            v.root = home.join("output_data")
        }
        v.palette = v.palette.min(5);
        v.appearance = v.appearance.min(2);
        v.scale = v.scale.clamp(-1, 1);
        v.split = v.split.clamp(0.36, 0.8);
        if v.interval != 300 {
            v.interval = 60
        }
        if v.meters.is_empty() {
            v.meters = Self::default().meters
        }
        if v.meters.len() > 256 {
            v.meters.truncate(256)
        }
        v.size[0] = v.size[0].clamp(1036., 3400.);
        v.size[1] = v.size[1].clamp(476., 4700.);
        v
    }
    pub fn save(&self, home: &Path) -> Result<(), String> {
        std::fs::create_dir_all(home)
            .and_then(|_| archive::save_json(&home.join("studio.json"), self))
            .map_err(|e| format!("无法保存偏好 · {e}"))
    }
}
#[test]
fn preferences_do_not_persist_temporary_controls() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Settings::read(dir.path());
    assert_eq!(s.size, [1360., 860.]);
    s.palette = 4;
    s.scale = -1;
    s.meters[0].address = 44;
    s.curves
        .entry("array24".into())
        .or_default()
        .toggle("data1");
    s.save(dir.path()).unwrap();
    let other = Settings::read(dir.path());
    assert_eq!(s, other);
    let disk = std::fs::read_to_string(dir.path().join("studio.json")).unwrap();
    assert!(!disk.contains("limit") && !disk.contains("power") && !disk.contains("target"));
}
