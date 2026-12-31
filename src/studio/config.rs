use super::skin::Skin;
use devices::mfc::{FIRST_ADDRESS, MAX_METERS};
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
    #[serde(default)]
    pub mfc_map_revision: u8,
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
    pub hover_readings: bool,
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
            meters: (1..=6)
                .map(|n| MeterConfig::new(n, FIRST_ADDRESS - 1 + n as u8))
                .collect(),
            first: FIRST_ADDRESS,
            mfc_map_revision: 1,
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
            hover_readings: false,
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
            v.meters = Self::default().meters;
            v.first = FIRST_ADDRESS;
        }
        // Correct only the exact former default sequence. A custom map
        // requires review rather than silently reassigning physical devices.
        if v.mfc_map_revision == 0
            && v.first == 38
            && v.meters.len() <= MAX_METERS
            && v.meters
                .iter()
                .enumerate()
                .all(|(i, m)| m.id == i as u32 + 1 && m.address == 38 + i as u8)
        {
            v.first = FIRST_ADDRESS;
            for (i, m) in v.meters.iter_mut().enumerate() {
                m.address = FIRST_ADDRESS + i as u8;
            }
        }
        v.mfc_map_revision = 1;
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
fn old_default_map_migrates_without_changing_user_scales_or_custom_addresses() {
    let dir = tempfile::tempdir().unwrap();
    let mut v = Settings {
        first: 38,
        ..Settings::read(dir.path())
    };
    for (i, meter) in v.meters.iter_mut().enumerate() {
        meter.address = 38 + i as u8;
    }
    v.meters[4].full_scale = 752.;
    v.meters[0].name = "测试气".into();
    let mut legacy = serde_json::to_value(&v).unwrap();
    legacy.as_object_mut().unwrap().remove("mfc_map_revision");
    archive::save_json(&dir.path().join("studio.json"), &legacy).unwrap();
    let migrated = Settings::read(dir.path());
    assert_eq!(migrated.first, 33);
    assert_eq!(migrated.meters[5].address, 38);
    assert_eq!(migrated.meters[4].full_scale, 752.);
    assert_eq!(migrated.meters[0].name, "测试气");
    v.meters[1].address = 35;
    legacy["meters"][1]["address"] = 35.into();
    archive::save_json(&dir.path().join("studio.json"), &legacy).unwrap();
    assert_eq!(Settings::read(dir.path()), v);
    // A new, intentionally configured single meter at address 38 must
    // never be remapped on the next restart.
    v.meters.truncate(1);
    v.save(dir.path()).unwrap();
    assert_eq!(Settings::read(dir.path()).meters[0].address, 38);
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
