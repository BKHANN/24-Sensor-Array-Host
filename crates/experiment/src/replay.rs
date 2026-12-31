//! Read-only replay. Never infer an experiment from orphan CSVs and never
//! merge a recovery tail into the original file without human confirmation.
use crate::{Meta, Outcome, Schema, archive};
use chrono::{NaiveDateTime, TimeDelta};
use history::Traces;
use std::collections::HashSet;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Debug, Clone)]
pub struct Entry {
    pub dir: PathBuf,
    pub info: Arc<Meta>,
    pub issues: Vec<String>,
}

fn start_time(m: &Meta) -> Result<NaiveDateTime, String> {
    NaiveDateTime::parse_from_str(&m.started, archive::DATE)
        .map_err(|_| "实验开始时间无效".to_owned())
}

pub fn inspect(dir: &Path) -> Result<Entry, String> {
    let path = dir.join(archive::META);
    let m: Meta = archive::load_json(&path).map_err(|e| format!("{} · {e}", path.display()))?;
    let start = start_time(&m)?;
    let frontier = &m.frontier;
    if [frontier.complete, frontier.sensor, frontier.heating]
        .iter()
        .any(|v| *v > frontier.last)
        || frontier.last.is_some_and(|last| {
            i64::try_from(last)
                .ok()
                .and_then(TimeDelta::try_seconds)
                .and_then(|dt| start.checked_add_signed(dt))
                .is_none()
        })
    {
        return Err("实验采样序号超出范围".into());
    }
    if !matches!(m.format, 1 | 2)
        || (m.format == 2 && m.plan.is_none())
        || m.schema.groups.is_empty()
        || m.schema.groups.len() > 256
        || m.schema.groups.iter().any(|g| {
            let mut names = HashSet::new();
            g.fields.is_empty()
                || g.fields.len() > 8192
                || g.fields.iter().any(|f| {
                    f.decimals > 15
                        || f.key.is_empty()
                        || f.key.contains([',', '\r', '\n'])
                        || !names.insert(&f.key)
                })
        })
    {
        return Err("不支持的实验格式或字段".into());
    }
    if m.schema.array()
        && (m.schema.groups.len() != 2
            || m.schema.groups[0].fields.len() != 32
            || m.schema.groups[1].fields.len() != 120)
    {
        return Err("阵列字段不完整".into());
    }
    if let Some(p) = &m.plan {
        if p.steps.is_empty()
            || !p.finish().finish()
            || p.meters.is_empty()
            || (m.format == 2 && p.meters.len() > devices::mfc::MAX_METERS)
            || p.total() > u32::MAX as u64
            || frontier.rows() > p.total()
        {
            return Err("配气计划不完整".into());
        }
        let mut next = 0;
        let mut ids = HashSet::new();
        let mut addresses = HashSet::new();
        if p.meters
            .iter()
            .any(|m| !ids.insert(m.id) || !addresses.insert(m.address))
        {
            return Err("配气计划中存在重复编号或地址".into());
        }
        for (i, step) in p.steps.iter().enumerate() {
            if step.start != next
                || step.duration == 0
                || step.finish() != (i + 1 == p.steps.len())
                || step.targets.len() != p.meters.len()
                || step
                    .targets
                    .iter()
                    .zip(&p.meters)
                    .any(|(t, m)| t.id != m.id || t.address != m.address)
            {
                return Err(format!("配气计划第 {} 步的时间或设备不一致", i + 1));
            }
            next = step.end();
        }
    }
    let mut issues = vec![];
    if dir.join("experiment.recovery.json").is_file() {
        issues
            .push("存在 experiment.recovery.json，当前按原实验信息读取，请单独核对恢复文件".into());
    }
    let mut files = HashSet::new();
    for (file, _) in m.tables() {
        if file.contains(['/', '\\', ':']) || !file.ends_with(".csv") || file.starts_with('.') {
            return Err("归档表文件名无效".into());
        }
        if !files.insert(file.to_ascii_lowercase()) {
            return Err("归档存在重名数据表".into());
        }
        if m.files.iter().filter(|p| p.file == file).count() != 1 {
            return Err(format!("{file} 的确认记录缺失或重复"));
        }
        if !dir.join(&file).is_file() {
            issues.push(format!("缺少 {file}"))
        }
    }
    for p in &m.files {
        if p.confirmed > m.frontier.rows()
            || (p.file != archive::META && !files.contains(&p.file.to_ascii_lowercase()))
        {
            return Err(format!("{} 的确认范围或文件名与实验不一致", p.file));
        }
        if p.file != archive::META && p.confirmed < m.frontier.rows() && p.error.is_none() {
            issues.push(format!("{} 仅确认 {} 行", p.file, p.confirmed));
        }
        if let Some(name) = &p.recovery {
            issues.push(format!("{name} 有 {} 行恢复记录，未自动合并", p.recovered));
        }
        if let Some(e) = &p.recovery_error {
            issues.push(format!("{} 恢复失败 · {e}", p.file));
        }
        if p.error.is_some() {
            issues.push(format!("{} 已确认 {} 行，后续未确认", p.file, p.confirmed))
        }
    }
    if m.outcome == Outcome::Running {
        issues.push("没有结束记录，可能仍在运行或上次异常退出".into())
    }
    Ok(Entry {
        dir: dir.into(),
        info: Arc::new(m),
        issues,
    })
}

pub fn scan(root: &Path, others: &[PathBuf]) -> Vec<Entry> {
    let mut dirs = fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(|p| p.ok().map(|p| p.path()))
        .filter(|p| p.join(archive::META).is_file())
        .collect::<Vec<_>>();
    dirs.extend_from_slice(others);
    dirs.sort();
    dirs.dedup();
    let mut entries = dirs
        .iter()
        .filter_map(|dir| inspect(dir).ok())
        .collect::<Vec<_>>();
    entries.sort_by(|a, b| b.info.started.cmp(&a.info.started));
    entries
}

pub fn empty(schema: &Schema, limit: usize) -> Vec<Traces> {
    schema
        .groups
        .iter()
        .map(|g| Traces::new(g.fields.len(), limit))
        .collect()
}

#[derive(Debug)]
pub struct Replay {
    pub entry: Entry,
    pub series: Vec<Traces>,
    /// Per instrument, in plan order. One missing frame affects that instrument only.
    pub gas: Vec<Traces>,
}

pub fn open(dir: &Path) -> Result<Replay, String> {
    let mut entry = inspect(dir)?;
    let m = &entry.info;
    let start = start_time(m)?;
    let mut series = empty(&m.schema, usize::MAX);
    let mut gas = m
        .plan
        .iter()
        .filter(|_| m.format == 2)
        .flat_map(|p| p.meters.iter().map(|_| Traces::new(5, usize::MAX)))
        .collect::<Vec<_>>();
    for (i, (file, header)) in m.tables().into_iter().enumerate() {
        let path = dir.join(&file);
        if !path.is_file() {
            continue;
        }
        let expected = m
            .files
            .iter()
            .find(|p| p.file == file)
            .map_or(m.frontier.rows(), |p| p.confirmed);
        let mut rows = 0;
        let read = (|| -> Result<(), String> {
            let mut csv = reader(&path, &header)?;
            for record in csv.records() {
                if rows >= expected {
                    if m.outcome != Outcome::Running {
                        return Err("含未确认的额外行，未载入".into());
                    }
                    break;
                }
                let rec = record.map_err(|e| e.to_string())?;
                check_second(&rec, rows, start)?;
                if let Some(t) = series.get_mut(i) {
                    let v = parse_measurement(&rec)?;
                    t.append(v.as_deref())
                } else if let Some(p) = &m.plan {
                    let (step, post) = p.current(rows);
                    let (num, label) = if post {
                        ("post", "Extra")
                    } else {
                        (step.number.as_str(), step.label.as_str())
                    };
                    if rec.get(2) != Some(num) || rec.get(3) != Some(label) {
                        return Err("步骤与归档计划不符".into());
                    }
                    for (k, target) in step.targets.iter().enumerate() {
                        let Some(pct) = rec.get(4 + 2 * k) else {
                            return Err("配气列缺失".into());
                        };
                        let flow = rec
                            .get(5 + 2 * k)
                            .and_then(|v| v.parse::<f64>().ok())
                            .ok_or("配气目标流量无效")?;
                        if pct != target.percent
                            || !flow.is_finite()
                            || (flow - target.sccm).abs() > 0.00000051
                        {
                            return Err(format!("MFC{} 目标与计划不符", target.id));
                        }
                    }
                    if m.format == 2 {
                        let offset = 4 + 2 * p.meters.len();
                        let mut values = Vec::with_capacity(gas.len());
                        for (k, meter) in p.meters.iter().enumerate() {
                            let start = offset + 5 * k;
                            let fields = std::array::from_fn::<_, 5, _>(|j| {
                                rec.get(start + j).unwrap_or_default()
                            });
                            if fields.iter().all(|f| f.is_empty()) {
                                values.push(None);
                                continue;
                            }
                            let mut sample = [0.; 5];
                            for (dst, text) in sample.iter_mut().zip(fields) {
                                *dst = text
                                    .parse::<f64>()
                                    .ok()
                                    .filter(|v| v.is_finite())
                                    .ok_or_else(|| format!("MFC{} 实测回包数据不完整", meter.id))?;
                            }
                            values.push(Some(sample));
                        }
                        for (t, value) in gas.iter_mut().zip(&values) {
                            t.append(value.as_ref().map(|v| v.as_slice()));
                        }
                    }
                }
                rows += 1
            }
            if rows != expected {
                return Err(format!("应有 {expected} 行，仅读到 {rows} 行"));
            }
            Ok(())
        })();
        if let Err(e) = read {
            entry.issues.push(format!("{file} · 第 {rows} 秒 · {e}"))
        }
    }
    Ok(Replay { entry, series, gas })
}

fn reader(path: &Path, header: &str) -> Result<csv::Reader<fs::File>, String> {
    let mut reader = csv::Reader::from_path(path).map_err(|e| e.to_string())?;
    let names = reader.headers().map_err(|e| e.to_string())?;
    if !names.iter().eq(header.split(',')) {
        return Err(format!("{} 表头与设备定义不一致", path.display()));
    }
    Ok(reader)
}
fn check_second(record: &csv::StringRecord, sec: u64, start: NaiveDateTime) -> Result<(), String> {
    if record.get(1).and_then(|v| v.parse::<u64>().ok()) != Some(sec) {
        return Err("实验秒序号不连续".into());
    }
    let expected = i64::try_from(sec)
        .ok()
        .and_then(TimeDelta::try_seconds)
        .and_then(|span| start.checked_add_signed(span))
        .ok_or("采样时间溢出")?;
    if record.get(0) != Some(expected.format("%Y/%m/%d %H:%M:%S").to_string().as_str()) {
        return Err("Time 与实验起点和 elapsed-s 不一致".into());
    }
    Ok(())
}
fn parse_measurement(record: &csv::StringRecord) -> Result<Option<Vec<f64>>, String> {
    if record.iter().skip(2).all(str::is_empty) {
        return Ok(None);
    }
    record
        .iter()
        .skip(2)
        .map(|v| {
            v.parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or_else(|| "测量列无效或部分缺失".into())
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// Snapshot's exclusive end was fixed by the UI. A simultaneous flush cannot
/// duplicate or extend the export, and an unconfirmed partial tail is ignored.
pub fn full_trace(
    dir: &Path,
    schema: &Schema,
    group: usize,
    snapshot: Traces,
) -> Result<Traces, String> {
    let definition = schema.groups.get(group).ok_or("字段组不存在")?;
    if snapshot.channels() != definition.fields.len() {
        return Err("快照字段数量不符".into());
    }
    if snapshot.start() == 0 {
        return Ok(snapshot);
    }
    let entry = inspect(dir)?;
    let start = start_time(&entry.info)?;
    if entry
        .info
        .schema
        .groups
        .get(group)
        .is_none_or(|g| g.file != definition.file || g.header() != definition.header())
        || entry
            .info
            .files
            .iter()
            .find(|p| p.file == definition.file)
            .is_none_or(|p| p.confirmed < snapshot.start())
    {
        return Err("实验或早期已确认范围与快照不一致，无法完整导出".into());
    }
    let group = definition;
    let mut table = reader(&dir.join(&group.file), &group.header())?;
    let mut all = Traces::new(group.fields.len(), usize::MAX);
    for r in table.records().take(snapshot.start() as usize) {
        let r = r.map_err(|e| e.to_string())?;
        check_second(&r, all.end(), start)?;
        all.append(parse_measurement(&r)?.as_deref());
    }
    if all.end() != snapshot.start() {
        return Err("早期记录未完整保存，请检查实验目录".into());
    }
    for sec in snapshot.start()..snapshot.end() {
        let values = (0..snapshot.channels())
            .map(|i| snapshot.get(i, sec))
            .collect::<Option<Vec<_>>>();
        all.append(values.as_deref())
    }
    Ok(all)
}
