//! A single writer owns all files for a run. A successful sync advances just
//! that file. Failed writes retain their entire unconfirmed batch for recovery.
use crate::{Delivery, Event, Meta, Outcome, Progress, Row, stamp};
use chrono::{Local, NaiveDateTime, TimeDelta};
use crossbeam_channel::{Receiver, Sender, unbounded};
use std::{
    fs::{self, File},
    io::{self, Write as _},
    path::{Path, PathBuf},
};

const BOM: &[u8] = b"\xef\xbb\xbf";
pub const META: &str = "experiment.json";
pub const DATE: &str = "%Y-%m-%d %H:%M:%S%.3f";

pub fn atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub fn save_json(path: &Path, object: &impl serde::Serialize) -> io::Result<()> {
    atomic(path, &serde_json::to_vec_pretty(object)?)
}
pub fn load_json<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<T> {
    Ok(serde_json::from_reader(io::BufReader::new(File::open(
        path,
    )?))?)
}

fn create_dir(root: &Path, name: &str, now: NaiveDateTime) -> io::Result<PathBuf> {
    fs::create_dir_all(root)?;
    let prefix = format!("{}_{name}", now.format("%Y-%m-%d_%H-%M-%S"));
    for idx in 1u64.. {
        let dir = if idx == 1 {
            root.join(&prefix)
        } else {
            root.join(format!("{prefix}_{idx}"))
        };
        match fs::create_dir(&dir) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
            Ok(()) => return Ok(dir),
        }
    }
    unreachable!()
}

// Length alone cannot tell a replaced path from the open file we are
// appending to. Check file identity as well, both before and after sync.
#[cfg(unix)]
fn same_file(open: &File, named: &File) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let a = open.metadata()?;
    let b = named.metadata()?;
    Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
}
#[cfg(windows)]
fn same_file(open: &File, named: &File) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    fn key(f: &File) -> io::Result<(u32, u32, u32)> {
        let mut data = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the borrowed File retains a valid handle throughout the call,
        // and the API writes exactly one initialized information structure.
        if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut data) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((
            data.dwVolumeSerialNumber,
            data.nFileIndexHigh,
            data.nFileIndexLow,
        ))
    }
    Ok(key(open)? == key(named)?)
}
#[cfg(not(any(unix, windows)))]
fn same_file(_open: &File, _named: &File) -> io::Result<bool> {
    Ok(true)
}

struct Table {
    file: File,
    header: Vec<u8>,
    pending: Vec<u8>,
    rows: u64,
    synced_len: u64,
    state: Progress,
}

impl Table {
    fn open(dir: &Path, name: String, header: String) -> io::Result<Self> {
        let mut file = File::create_new(dir.join(&name))?;
        let header = [BOM, header.as_bytes(), b"\r\n"].concat();
        file.write_all(&header)?;
        file.sync_all()?;
        Ok(Self {
            file,
            synced_len: header.len() as u64,
            header,
            pending: vec![],
            rows: 0,
            state: Progress {
                file: name,
                ..Default::default()
            },
        })
    }
    fn append(&mut self, values: &[String]) -> io::Result<()> {
        let mut w = csv::WriterBuilder::new()
            .terminator(csv::Terminator::CRLF)
            .from_writer(&mut self.pending);
        w.write_record(values)?;
        w.flush()?;
        self.rows += 1;
        Ok(())
    }
    fn check_file(&self, dir: &Path, len: u64) -> io::Result<()> {
        let named = File::open(dir.join(&self.state.file))?;
        if !same_file(&self.file, &named)? {
            return Err(io::Error::other("文件被外部替换，停止追加"));
        }
        if named.metadata()?.len() != len || self.file.metadata()?.len() != len {
            return Err(io::Error::other("文件长度被外部修改，停止追加"));
        }
        Ok(())
    }
    fn sync(&mut self, dir: &Path) -> io::Result<()> {
        if !self.state.ok() {
            return Ok(());
        }
        self.check_file(dir, self.synced_len)?;
        if self.pending.is_empty() {
            return Ok(());
        }
        self.file.write_all(&self.pending)?;
        self.file.sync_all()?;
        let len = self.synced_len + self.pending.len() as u64;
        self.check_file(dir, len)?;
        self.synced_len = len;
        self.state.confirmed = self.rows;
        self.pending.clear();
        Ok(())
    }
    fn recover(&mut self, dir: &Path) {
        if self.pending.is_empty() || self.state.ok() {
            return;
        }
        let name = self.state.file.replace(".csv", ".recovery.csv");
        let save = || -> io::Result<()> {
            let mut file = File::create_new(dir.join(&name))?;
            file.write_all(&self.header)?;
            file.write_all(&self.pending)?;
            file.sync_all()
        };
        match save() {
            Ok(()) => {
                self.state.recovery = Some(name);
                self.state.recovered = self.rows - self.state.confirmed;
            }
            Err(e) => self.state.recovery_error = Some(e.to_string()),
        }
    }
}

pub(crate) enum Write {
    Begin(String),
    Row(Row),
    Log(Event),
    Flush,
    Stop(Outcome, String, String),
    Final(Vec<Delivery>),
}
#[derive(Debug)]
pub(crate) enum Written {
    Saved(Vec<Progress>),
    Error(String),
    Ended(Box<Meta>),
}

pub(crate) struct Writer {
    pub dir: PathBuf,
    pub tx: Sender<Write>,
    pub rx: Receiver<Written>,
}

struct Archive {
    dir: PathBuf,
    info: Meta,
    start: NaiveDateTime,
    tables: Vec<Table>,
    json: Progress,
}

impl Writer {
    /// Called before the experiment origin and before any equipment command.
    pub fn open(root: &Path, meta: Meta) -> Result<Self, String> {
        let archive = Archive::create(root, meta)
            .map_err(|e| format!("无法创建实验文件 · {} · {e}", root.display()))?;
        let dir = archive.dir.clone();
        let (tx, commands) = unbounded();
        let (events, rx) = unbounded();
        std::thread::Builder::new()
            .name("serial24-archive".into())
            .spawn(move || archive.run(commands, events))
            .map_err(|e| e.to_string())?;
        Ok(Self { dir, tx, rx })
    }
}

impl Archive {
    fn create(root: &Path, mut info: Meta) -> io::Result<Self> {
        let start = Local::now().naive_local();
        let dir = create_dir(root, &info.name, start)?;
        let mut tables = vec![];
        for (name, header) in info.tables() {
            tables.push(
                Table::open(&dir, name.clone(), header)
                    .map_err(|e| io::Error::other(format!("{name} · {e}")))?,
            );
        }
        let json = Progress {
            file: META.into(),
            ..Default::default()
        };
        info.started = start.format(DATE).to_string();
        info.files = tables
            .iter()
            .map(|t| t.state.clone())
            .chain([json.clone()])
            .collect();
        save_json(&dir.join(META), &info).map_err(|e| io::Error::other(format!("{META} · {e}")))?;
        Ok(Self {
            dir,
            start,
            tables,
            json,
            info,
        })
    }

    fn push(&mut self, row: Row) -> io::Result<()> {
        if row.sec != self.info.frontier.rows()
            || row.readings.len() != self.info.schema.groups.len()
        {
            return Err(io::Error::other("采样顺序或数据表数量不一致"));
        }
        let at = self
            .start
            .checked_add_signed(TimeDelta::seconds(row.sec as i64))
            .ok_or_else(|| io::Error::other("采样时间超出范围"))?;
        let common = [
            at.format("%Y/%m/%d %H:%M:%S").to_string(),
            row.sec.to_string(),
        ];
        for (i, r) in row.readings.iter().enumerate() {
            let len = self.info.schema.groups[i].fields.len();
            let mut values = common.to_vec();
            if let Some(s) = r {
                if s.csv.len() != len {
                    return Err(io::Error::other("测量字段数量不符"));
                }
                values.extend_from_slice(&s.csv)
            } else {
                values.resize(len + 2, String::new());
            }
            self.tables[i].append(&values)?;
        }
        if let Some(plan) = &self.info.plan {
            let (step, post) = plan.current(row.sec);
            let mut values = common.to_vec();
            if post {
                values.extend(["post".into(), "Extra".into()])
            } else {
                values.extend([step.number.clone(), step.label.clone()]);
            }
            for target in &step.targets {
                values.push(target.percent.clone());
                let text = format!("{:.6}", target.sccm);
                values.push(text.trim_end_matches('0').trim_end_matches('.').into());
            }
            if self.info.format == 2 {
                for m in &plan.meters {
                    if let Some(v) = row.gas.get(&m.id) {
                        values.extend([
                            format!("{:.6}", v.percent),
                            format!("{:.6}", v.sccm(m.full_scale)),
                            format!("{:.6}", v.pressure_kpa),
                            format!("{:.6}", v.valve_percent),
                            format!("{:.2}", v.temperature_c),
                        ]);
                    } else {
                        values.resize(values.len() + 5, String::new());
                    }
                }
            }
            self.tables.last_mut().unwrap().append(&values)?;
        }
        self.info.frontier.observe(&row);
        Ok(())
    }

    fn progress(&self) -> Vec<Progress> {
        self.tables
            .iter()
            .map(|t| t.state.clone())
            .chain([self.json.clone()])
            .collect()
    }

    fn save(&mut self, last: bool, events: &Sender<Written>) {
        for t in &mut self.tables {
            if let Err(e) = t.sync(&self.dir) {
                t.state.error = Some(e.to_string());
                let msg = format!(
                    "{} · 从第 {} 秒起未确认 · {e}",
                    t.state.file, t.state.confirmed
                );
                let _ = events.send(Written::Error(msg.clone()));
                self.info.events.push(Event::new(None, "写盘故障", msg));
            }
            if last {
                t.recover(&self.dir)
            }
        }
        self.info.files = self.progress();
        let json_index = self.tables.len();
        let rows = self.info.frontier.rows();
        if self.json.ok() {
            self.info.files[json_index].confirmed = rows;
            if let Err(e) = save_json(&self.dir.join(META), &self.info) {
                self.json.error = Some(e.to_string());
                let _ = events.send(Written::Error(format!("{META} · {e}")));
                self.info
                    .events
                    .push(Event::new(None, "实验信息保存失败", e.to_string()));
            } else {
                self.json.confirmed = rows;
            }
        }
        if last && !self.json.ok() {
            let name = "experiment.recovery.json";
            self.info.files = self.progress();
            let result = (|| -> io::Result<()> {
                let mut f = File::create_new(self.dir.join(name))?;
                serde_json::to_writer_pretty(&mut f, &self.info)?;
                f.sync_all()
            })();
            match result {
                Ok(()) => {
                    self.json.recovery = Some(name.into());
                    self.json.recovered = rows;
                }
                Err(e) => self.json.recovery_error = Some(e.to_string()),
            }
        }
        self.info.files = self.progress();
        let _ = events.send(Written::Saved(self.info.files.clone()));
    }

    fn run(mut self, commands: Receiver<Write>, events: Sender<Written>) {
        for cmd in commands {
            match cmd {
                Write::Begin(when) => {
                    self.start =
                        NaiveDateTime::parse_from_str(&when, DATE).expect("internal timestamp");
                    self.info.started = when;
                    self.save(false, &events);
                }
                Write::Log(e) => self.info.events.push(e),
                Write::Row(row) => {
                    if let Err(e) = self.push(row) {
                        let _ = events.send(Written::Error(e.to_string()));
                    }
                }
                Write::Flush => self.save(false, &events),
                Write::Stop(status, reason, end) => {
                    self.info.outcome = status;
                    self.info.ended = Some(end);
                    self.info.reason = reason;
                    self.save(false, &events);
                }
                Write::Final(results) => {
                    self.info.finish = results;
                    self.save(true, &events);
                    let _ = events.send(Written::Ended(Box::new(self.info)));
                    return;
                }
            }
        }
        self.info.ended = Some(stamp());
        self.info.outcome = Outcome::Fault;
        self.info.reason = "协调器已退出，未完成收尾确认".into();
        self.save(true, &events);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Frontier, Schema,
        script::{Draft, Meter},
    };
    fn example(linked: bool) -> Meta {
        let plan = linked.then(|| {
            let meters: Vec<_> = (1..=4).map(|id| Meter::new(id, id as u8 + 32)).collect();
            let txt = include_str!("../tests/fixtures/simulated.txt");
            let draft = Draft::parse(txt).unwrap();
            assert_eq!(draft.txt(), txt);
            draft.compile(&meters, 60).unwrap().into()
        });
        Meta {
            format: 1,
            name: "测试 实验".into(),
            kind: "模拟".into(),
            simulated: true,
            started: stamp(),
            ended: None,
            outcome: Outcome::Running,
            reason: String::new(),
            ports: [None, None],
            schema: Schema::from_device(&devices::array24()),
            initial_heat: None,
            plan,
            frontier: Frontier::default(),
            files: vec![],
            finish: vec![],
            events: vec![],
        }
    }
    fn empty(sec: u64) -> Row {
        Row {
            gas: Default::default(),
            sec,
            readings: vec![None, None],
        }
    }
    #[test]
    fn sync_failure_is_per_table_and_recovers_only_uncertain_tail() {
        let root = tempfile::tempdir().unwrap();
        let mut a = Archive::create(root.path(), example(false)).unwrap();
        let (tx, rx) = unbounded();
        a.push(empty(0)).unwrap();
        a.save(false, &tx);
        // Model external damage after the first confirmed batch.
        a.tables[0].file.set_len(1).unwrap();
        a.push(empty(1)).unwrap();
        a.save(false, &tx);
        assert!(rx.try_iter().any(|w| matches!(w, Written::Error(_))));
        a.push(empty(2)).unwrap();
        a.save(true, &tx);
        let m: Meta = load_json(&a.dir.join(META)).unwrap();
        assert_eq!(m.files[1].confirmed, 3);
        assert_eq!(m.files[0].confirmed, 1);
        assert_eq!(m.files[0].recovered, 2);
        assert!(!m.clean());
        let path = a.dir.join(m.files[0].recovery.as_ref().unwrap());
        let txt = fs::read_to_string(path).unwrap();
        assert_eq!(txt.lines().count(), 3);
        assert!(txt.lines().nth(1).unwrap().contains(",1,"));
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }
    #[test]
    fn batch_boundaries_and_the_reference_script_are_byte_exact() {
        let root = tempfile::tempdir().unwrap();
        let mut a = Archive::create(root.path(), example(true)).unwrap();
        a.start = NaiveDateTime::parse_from_str("2000-01-01 09:00:00.000", DATE).unwrap();
        let (tx, _) = unbounded();
        for sec in 0..4199 {
            a.push(empty(sec)).unwrap();
            if sec % 60 == 59 {
                a.save(false, &tx)
            }
        }
        a.save(true, &tx);
        let csv = fs::read_to_string(a.dir.join("mfc.csv")).unwrap();
        let fixture = include_str!("../tests/fixtures/mfc-expected.txt");
        assert_eq!(csv.lines().count(), 4200);
        assert_eq!(csv.lines().next(), fixture.lines().next());
        assert_eq!(
            csv.lines().skip(4138).take(3).collect::<Vec<_>>(),
            fixture.lines().skip(1).collect::<Vec<_>>()
        );
        for (file, len) in [("sensor.csv", 34), ("heating.csv", 122), ("mfc.csv", 12)] {
            let bytes = fs::read_to_string(a.dir.join(file)).unwrap();
            assert_eq!(bytes.matches('\u{feff}').count(), 1);
            assert_eq!(bytes.matches("\r\n").count(), 4200);
            assert!(bytes.lines().all(|l| l.split(',').count() == len));
        }
    }
    #[test]
    fn measured_rows_preserve_per_meter_gaps_and_old_target_only_history() {
        let root = tempfile::tempdir().unwrap();
        for format in [1, 2] {
            let mut info = example(true);
            info.format = format;
            let mut a = Archive::create(root.path(), info).unwrap();
            let (tx, _) = unbounded();
            let mut row = empty(0);
            row.gas.insert(
                2,
                devices::mfc::Reading {
                    percent: 10.25,
                    pressure_kpa: 23.,
                    valve_percent: 1.2,
                    temperature_c: 28.63,
                },
            );
            a.push(row).unwrap();
            a.push(empty(1)).unwrap();
            a.save(true, &tx);
            let replay = crate::replay::open(&a.dir).unwrap();
            assert!(
                !replay.entry.issues.iter().any(|s| s.contains("mfc.csv")),
                "{:?}",
                replay.entry.issues
            );
            if format == 1 {
                assert!(replay.gas.is_empty());
                continue;
            }
            assert_eq!(replay.gas.len(), 4);
            assert!(
                replay
                    .gas
                    .iter()
                    .all(|t| t.len() == 2 && t.get(0, 1).is_none())
            );
            assert_eq!(replay.gas[0].get(0, 0), None);
            let measured = &replay.gas[1];
            for (ch, val) in [10.25, 20.5, 23., 1.2, 28.63].into_iter().enumerate() {
                assert!((measured.get(ch, 0).unwrap() - val).abs() < 0.00001);
            }
        }
    }
    #[test]
    fn no_overwrite_same_name_same_second() {
        let root = tempfile::tempdir().unwrap();
        let now = Local::now().naive_local();
        let a = create_dir(root.path(), "A", now).unwrap();
        let b = create_dir(root.path(), "A", now).unwrap();
        assert_eq!(b.to_str().unwrap(), format!("{}_2", a.display()));
    }

    #[test]
    fn replacement_with_identical_length_cannot_receive_confirmation() {
        let root = tempfile::tempdir().unwrap();
        let mut a = Archive::create(root.path(), example(false)).unwrap();
        let table = a.dir.join("sensor.csv");
        let moved = a.dir.join("renamed.csv");
        fs::rename(&table, &moved).unwrap();
        fs::copy(&moved, &table).unwrap();
        let (tx, _) = unbounded();
        a.push(empty(0)).unwrap();
        a.save(true, &tx);
        assert_eq!(a.tables[0].state.confirmed, 0);
        assert_eq!(a.tables[0].state.recovered, 1);
        assert_eq!(a.tables[1].state.confirmed, 1);
        assert!(a.tables[0].state.error.as_deref().unwrap().contains("替换"));
        let replay = crate::replay::open(&a.dir).unwrap();
        assert!(replay.entry.issues.iter().any(|w| w.contains("recovery")));
        assert_eq!(replay.series[0].len(), 0);
        assert_eq!(replay.series[1].len(), 1);
    }
    #[test]
    fn csv_time_mismatch_limits_only_that_table_and_bad_metadata_is_rejected() {
        let root = tempfile::tempdir().unwrap();
        let mut a = Archive::create(root.path(), example(false)).unwrap();
        let (tx, _) = unbounded();
        for s in 0..3 {
            a.push(empty(s)).unwrap();
        }
        a.save(true, &tx);
        let path = a.dir.join("sensor.csv");
        let bytes = fs::read_to_string(&path).unwrap();
        let mut lines = bytes.split("\r\n").map(str::to_owned).collect::<Vec<_>>();
        lines[2].replace_range(0..19, "1999/12/31 23:59:58");
        fs::write(path, lines.join("\r\n")).unwrap();
        let r = crate::replay::open(&a.dir).unwrap();
        assert_eq!(r.series[0].len(), 1);
        assert_eq!(r.series[1].len(), 3);
        assert!(
            r.entry
                .issues
                .iter()
                .any(|m| m.contains("第 1 秒") && m.contains("Time"))
        );
        a.info.frontier.last = Some(u64::MAX);
        save_json(&a.dir.join(META), &a.info).unwrap();
        assert!(crate::replay::inspect(&a.dir).is_err());
    }

    #[test]
    fn full_export_combines_a_frozen_tail_with_confirmed_prefix_during_flush() {
        let tmp = tempfile::tempdir().unwrap();
        let mut a = Archive::create(tmp.path(), example(false)).unwrap();
        let (tx, _) = unbounded();
        let mut trace = history::Traces::new(32, 5);
        let row = |sec: u64| {
            let mut r = empty(sec);
            if !matches!(sec, 2 | 8) {
                r.readings[0] = Some(devices::Sample {
                    values: vec![sec as f64; 32],
                    csv: vec![sec.to_string(); 32],
                });
            }
            r
        };
        for sec in 0..11 {
            let r = row(sec);
            trace.append(r.readings[0].as_ref().map(|s| s.values.as_slice()));
            a.push(r).unwrap();
            if sec == 5 {
                a.save(false, &tx);
            }
        }
        let snap = trace.clone();
        assert_eq!(snap.start(), 6);
        let dir = a.dir.clone();
        let schema = a.info.schema.clone();
        let verify = || {
            let full = crate::replay::full_trace(&dir, &schema, 0, snap.clone()).unwrap();
            assert_eq!(full.len(), 11);
            assert_eq!(full.start(), 0);
            for sec in 0..11 {
                assert_eq!(
                    full.get(27, sec),
                    (!matches!(sec, 2 | 8)).then_some(sec as f64)
                );
            }
            assert_eq!(full.get(27, 11), None);
        };
        verify();
        std::thread::scope(|s| {
            let flush = s.spawn(move || {
                for sec in 11..19 {
                    trace.append(Some(&[sec as f64; 32]));
                    a.push(row(sec)).unwrap();
                    a.save(false, &tx);
                }
                a.save(true, &tx);
            });
            for _ in 0..12 {
                verify();
            }
            flush.join().unwrap();
        });
        verify();
    }
}
