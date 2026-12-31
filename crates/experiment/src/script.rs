//! The editor can hold incomplete steps. Only a checked, immutable plan crosses
//! the coordinator boundary. Labels are opaque; target numbers identify devices.
use devices::mfc::{AddressMap, Input, Limits, TargetError, set_flow_frame};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Meter {
    pub id: u32,
    pub address: u8,
    pub name: String,
    pub full_scale: f64,
    pub limit: f64,
}

impl Meter {
    pub fn new(id: u32, address: u8) -> Self {
        Self {
            id,
            address,
            name: format!("MFC{id}"),
            full_scale: 200.,
            limit: 100.,
        }
    }
    /// Validate the user's decimal before converting the command to binary.
    /// A tiny excess above a legal endpoint must not round down to the limit.
    pub fn parse_target(&self, raw: &str, sccm: bool) -> Result<Setpoint, String> {
        if raw.is_empty() {
            return self.check(Input::Missing);
        }
        if !decimal(raw) {
            return Err(format!("MFC{} 目标无效，请输入非负十进制数", self.id));
        }
        let n = raw
            .parse::<f64>()
            .map_err(|_| format!("MFC{} 目标无效", self.id))?;
        let end = self.check(Input::Percent(self.limit))?;
        let ceiling = if sccm { end.sccm } else { self.limit };
        if n > ceiling || (n == ceiling && greater_decimal(raw, &ceiling.to_string())) {
            return Err(format!(
                "MFC{} 目标 {raw}{} 超过本次上限 {}%",
                self.id,
                if sccm { " sccm" } else { "%" },
                self.limit
            ));
        }
        if n == 0. && raw.bytes().any(|b| matches!(b, b'1'..=b'9')) {
            return Err(format!("MFC{} 目标过小，无法表示", self.id));
        }
        let mut result = self.check(if sccm {
            Input::Sccm(n)
        } else {
            Input::Percent(n)
        })?;
        if !sccm {
            result.percent = raw.into();
        }
        Ok(result)
    }
    pub fn check(&self, input: Input) -> Result<Setpoint, String> {
        let limits = Limits {
            full_scale_sccm: self.full_scale,
            max_percent: self.limit,
        };
        let t = limits.encode(input).map_err(|err| {
            let msg = match err {
                TargetError::InvalidLimit => "本次上限应为 100–150%".into(),
                TargetError::InvalidFullScale => "额定满量程必须大于 0".into(),
                TargetError::Missing => "目标留空".into(),
                TargetError::AboveLimit => format!("目标超过本次上限 {}%", self.limit),
                _ => "请输入有效的非负目标".into(),
            };
            format!("MFC{} {msg}", self.id)
        })?;
        set_flow_frame(self.address, t.code).map_err(|_| format!("MFC{} 编码无效", self.id))?;
        Ok(Setpoint {
            id: self.id,
            address: self.address,
            percent: t.percent.to_string(),
            sccm: t.sccm,
            code: t.code,
        })
    }
}

pub fn check_addresses(meters: &[Meter]) -> Result<(), String> {
    use devices::mfc::MapError::*;
    AddressMap::new(
        devices::mfc::FIRST_ADDRESS,
        &meters
            .iter()
            .map(|m| (m.id, Some(m.address)))
            .collect::<Vec<_>>(),
    )
    .map(|_| ())
    .map_err(|e| match e {
        Conflict {
            address,
            first,
            second,
        } => format!("地址 {address} 冲突，MFC{first} 与 MFC{second}"),
        InvalidAddress(id, address) => {
            format!("MFC{id} 地址 {address} 无效，红色流量计地址应为 33–39")
        }
        DuplicateChannel(id) => format!("重复配置 MFC{id}"),
        _ => "通道编号应从 1 开始".into(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Setpoint {
    pub id: u32,
    pub address: u8,
    pub percent: String,
    pub sccm: f64,
    pub code: u16,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Draft {
    pub count: String,
    pub steps: Vec<EditStep>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct EditStep {
    pub number: String,
    pub label: String,
    pub seconds: String,
    pub targets: Vec<(u32, String)>,
    #[serde(default)]
    pub line: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
    pub number: String,
    pub label: String,
    pub start: u64,
    pub duration: u64,
    pub targets: Vec<Setpoint>,
}
impl Step {
    pub fn end(&self) -> u64 {
        self.start.saturating_add(self.duration)
    }
    pub fn finish(&self) -> bool {
        self.number == "end"
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub source: String,
    pub modified: bool,
    pub text: String,
    pub meters: Vec<Meter>,
    pub steps: Vec<Step>,
    pub extra: u64,
}

impl Plan {
    pub fn finish(&self) -> &Step {
        self.steps.last().expect("validated plan")
    }
    pub fn total(&self) -> u64 {
        self.finish().end().saturating_add(self.extra)
    }
    pub fn index(&self, sec: u64) -> usize {
        self.steps
            .partition_point(|s| s.end() <= sec)
            .min(self.steps.len().saturating_sub(1))
    }
    pub fn current(&self, sec: u64) -> (&Step, bool) {
        (&self.steps[self.index(sec)], sec >= self.finish().end())
    }
    pub fn header(&self) -> String {
        let mut row = String::from("Time,elapsed-s,Step,Label");
        for m in &self.meters {
            write!(row, ",MFC{}_pct,MFC{}_sccm", m.id, m.id).unwrap();
        }
        row
    }
    /// Format 2 appends observations after the entire original target block.
    pub fn measured_header(&self) -> String {
        let mut row = self.header();
        for m in &self.meters {
            for suffix in [
                "actual_pct",
                "actual_sccm",
                "pressure_kPa",
                "valve_pct",
                "temperature_C",
            ] {
                write!(row, ",MFC{}_{suffix}", m.id).unwrap();
            }
        }
        row
    }
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}
fn decimal(s: &str) -> bool {
    s.split_once('.')
        .map_or_else(|| digits(s), |(a, b)| digits(a) && digits(b))
}
fn greater_decimal(a: &str, b: &str) -> bool {
    fn parts(s: &str) -> (&str, &str) {
        let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
        (whole.trim_start_matches('0'), frac.trim_end_matches('0'))
    }
    let (aw, af) = parts(a);
    let (bw, bf) = parts(b);
    (aw.len(), aw, af) > (bw.len(), bw, bf)
}
fn unpad(s: &str) -> String {
    if !decimal(s) {
        return s.into();
    }
    let s = s.trim_start_matches('0');
    if s.is_empty() || s.starts_with('.') {
        format!("0{s}")
    } else {
        s.into()
    }
}
fn padded(s: &str) -> String {
    if !decimal(s) {
        return s.into();
    }
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    format!("{whole:0>3}.{frac:0<2}")
}

impl EditStep {
    pub fn empty(ids: &[u32], number: &str) -> Self {
        Self {
            number: number.into(),
            label: if number == "end" {
                "Finish".into()
            } else {
                format!("Step_{number}")
            },
            seconds: if number == "end" {
                "1".into()
            } else {
                "60".into()
            },
            line: 0,
            targets: ids.iter().map(|&n| (n, String::new())).collect(),
        }
    }
}

impl Draft {
    pub fn blank(ids: &[u32]) -> Self {
        Self {
            count: ids.len().to_string(),
            steps: vec![EditStep::empty(ids, "0"), EditStep::empty(ids, "end")],
        }
    }
    /// Structural errors fall back to raw text editing in the desktop editor.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text
            .trim_start_matches('\u{feff}')
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
            .peekable();
        let Some((_, head)) = lines.next() else {
            return Err("脚本为空".into());
        };
        let count = head
            .split_once(',')
            .filter(|(a, _)| a.trim() == "MFC_number")
            .ok_or("第 1 行应为 MFC_number, 台数")?
            .1
            .trim()
            .to_string();
        let mut steps = vec![];
        while let Some((idx, step)) = lines.next() {
            let line = idx + 1;
            let (number, label) = step
                .split_once(',')
                .ok_or_else(|| format!("第 {line} 行缺少步骤编号或标签"))?;
            let number = number.trim().to_string();
            let (time_line, time) = lines
                .next()
                .ok_or_else(|| format!("第 {line} 行步骤 {number} 缺少 Time(s)"))?;
            let seconds = time
                .split_once(',')
                .filter(|(a, _)| a.trim() == "Time(s)")
                .ok_or_else(|| format!("第 {} 行步骤 {number} 缺少 Time(s)", time_line + 1))?
                .1
                .trim()
                .to_string();
            let mut targets = vec![];
            while let Some(&(pos, entry)) = lines.peek() {
                let Some(rest) = entry.trim().strip_prefix("MFC") else {
                    break;
                };
                let Some((id, v)) = rest.split_once(',') else {
                    return Err(format!("第 {} 行缺少目标", pos + 1));
                };
                let id = id
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|&v| v > 0)
                    .ok_or_else(|| format!("第 {} 行的 MFC 编号无效", pos + 1))?;
                targets.push((id, unpad(v.trim())));
                lines.next();
            }
            steps.push(EditStep {
                number,
                label: label.strip_prefix(' ').unwrap_or(label).into(),
                seconds,
                targets,
                line,
            });
        }
        Ok(Self { count, steps })
    }
    pub fn ids(&self) -> Vec<u32> {
        self.steps
            .iter()
            .flat_map(|s| s.targets.iter().map(|t| t.0))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
    pub fn txt(&self) -> String {
        let mut out = format!("MFC_number, {}\r\n", self.count);
        for step in &self.steps {
            write!(
                out,
                "{}, {}\r\nTime(s),{}\r\n",
                step.number, step.label, step.seconds
            )
            .unwrap();
            for (id, v) in &step.targets {
                write!(out, "MFC{id},{}\r\n", padded(v)).unwrap();
            }
        }
        out
    }
    pub fn compile(&self, meters: &[Meter], extra: u64) -> Result<Plan, String> {
        check_addresses(meters)?;
        let n = self
            .count
            .parse::<usize>()
            .ok()
            .filter(|v| *v > 0 && *v <= devices::mfc::MAX_METERS)
            .ok_or("第 1 行 MFC_number 应为 1–7 的整数")?;
        if self
            .steps
            .last()
            .is_none_or(|s| s.number != "end" || s.label.trim() != "Finish")
        {
            return Err("缺少 end, Finish，须作为最后一个独立步骤".into());
        }
        if self.steps.len() < 2 {
            return Err("请添加普通步骤".into());
        }
        let ids = self
            .steps
            .iter()
            .find_map(|s| {
                let set = s.targets.iter().map(|t| t.0).collect::<BTreeSet<_>>();
                (set.len() == n && s.targets.len() == n).then_some(set)
            })
            .unwrap_or_else(|| self.ids().into_iter().collect());
        let mut errors = vec![];
        if ids.len() != n {
            errors.push(format!("第 1 行声明 {n} 台，实际 {} 台", ids.len()));
        }
        let mut used = vec![];
        for &id in &ids {
            if let Some(m) = meters.iter().find(|m| m.id == id) {
                used.push(m.clone());
            } else {
                errors.push(format!("未配置 MFC{id} 的地址与量程"));
            }
        }
        let mut out = vec![];
        let mut seen = BTreeSet::new();
        let mut start = 0u64;
        let mut line = 2;
        for (index, step) in self.steps.iter().enumerate() {
            let base = if step.line > 0 { step.line } else { line };
            line += 2 + step.targets.len();
            let num = &step.number;
            let loc = format!("第 {base} 行 · 步骤 {num}");
            if index + 1 != self.steps.len()
                && (!digits(num) || !seen.insert(num.trim_start_matches('0')))
            {
                errors.push(format!("{loc} 编号无效或重复"))
            }
            if step.label.trim().is_empty() || step.label.contains(['\n', '\r']) {
                errors.push(format!("{loc} 标签无效"));
            }
            let duration = step.seconds.parse::<u64>().unwrap_or_default();
            if duration == 0 || !digits(&step.seconds) {
                errors.push(format!("{loc} 时长须为正整数秒"))
            }
            let mut found = BTreeMap::new();
            for (i, (id, s)) in step.targets.iter().enumerate() {
                let row = base + 2 + i;
                if found.insert(id, (row, s)).is_some() {
                    errors.push(format!("{loc} 第 {row} 行 MFC{id} 重复"));
                }
                if !ids.contains(id) {
                    errors.push(format!("{loc} 第 {row} 行多出 MFC{id}"));
                }
            }
            let mut targets = vec![];
            for id in &ids {
                let Some(&(row, v)) = found.get(id) else {
                    errors.push(format!("{loc} 缺少 MFC{id}"));
                    continue;
                };
                let Some(m) = used.iter().find(|m| m.id == *id) else {
                    continue;
                };
                match m.parse_target(v, false) {
                    Ok(t) => targets.push(t),
                    Err(e) => errors.push(format!("第 {row} 行 · 步骤 {num} · {e}")),
                }
            }
            out.push(Step {
                number: num.clone(),
                label: step.label.clone(),
                start,
                duration,
                targets,
            });
            start = start.checked_add(duration).ok_or("脚本总时长溢出")?;
        }
        if start.checked_add(extra).is_none_or(|v| v > u32::MAX as u64) {
            return Err("脚本与额外采集总时长超出可表示范围".into());
        }
        if !errors.is_empty() {
            return Err(errors.join("\n"));
        }
        Ok(Plan {
            source: String::new(),
            modified: false,
            text: self.txt(),
            meters: used,
            steps: out,
            extra,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO: &str = "MFC_number, 2\n0, Custom, label\nTime(s),60\nMFC1,012.34500\nMFC6,050.00\nend, Finish\nTime(s),1\nMFC6,000.00\nMFC1,010.00\n";
    fn meters() -> [Meter; 2] {
        [Meter::new(1, 33), Meter::new(6, 38)]
    }

    #[test]
    fn opaque_label_percent_precision_and_sparse_ids_round_trip() {
        let d = Draft::parse(&format!("\u{feff}{}", TWO.replace('\n', "\r\n"))).unwrap();
        assert_eq!(d.txt(), TWO.replace('\n', "\r\n"));
        let plan = d.compile(&meters(), 2).unwrap();
        assert_eq!(plan.total(), 63);
        assert_eq!(plan.current(59).0.label, "Custom, label");
        assert_eq!(plan.current(60).0.number, "end");
        assert!(plan.current(61).1 && plan.current(62).1);
        assert_eq!(plan.current(59).0.targets[0].percent, "12.34500");
        assert_eq!(plan.current(59).0.targets[0].sccm, 24.69);
        assert_eq!(plan.finish().targets[0].address, 33);
        assert_eq!(plan.finish().targets[1].address, 38);
        assert_eq!(plan.finish().targets[0].sccm, 20.);
        assert_eq!(
            plan.header(),
            "Time,elapsed-s,Step,Label,MFC1_pct,MFC1_sccm,MFC6_pct,MFC6_sccm"
        );
    }
    #[test]
    fn structural_errors_are_editable_but_not_executable() {
        for (text, reason) in [
            (TWO.replace("number, 2", "number, 6"), "声明 6 台"),
            (TWO.replace("MFC6,050.00\n", ""), "缺少 MFC6"),
            (TWO.replace("MFC6,000.00\n", ""), "缺少 MFC6"),
            (TWO.replace("MFC6,000.00", "MFC1,000.00"), "MFC1 重复"),
            (TWO.replace("MFC6,000.00", "MFC2,000.00"), "多出 MFC2"),
            (TWO.replace("MFC6,000.00", "MFC6,"), "MFC6 目标留空"),
            (
                TWO.replace("MFC6,000.00", "MFC6,120.00"),
                "目标 120.00% 超过本次上限 100%",
            ),
            (TWO.replace("Time(s),60", "Time(s),0"), "正整数秒"),
            (TWO.replace("Time(s),60", "Time(s),1.5"), "正整数秒"),
            (
                TWO.split("end,").next().unwrap().to_string(),
                "缺少 end, Finish",
            ),
            (
                TWO.replace("end, Finish", "end, skipped"),
                "缺少 end, Finish",
            ),
        ] {
            let msg = Draft::parse(&text)
                .unwrap()
                .compile(&meters(), 0)
                .unwrap_err();
            assert!(msg.contains(reason), "{msg:?} lacks {reason}");
        }
        let d = Draft::parse(TWO).unwrap();
        let mut duplicate = meters();
        duplicate[1].address = 33;
        assert!(d.compile(&duplicate, 0).unwrap_err().contains("冲突"));
        assert!(
            d.compile(&meters()[..1], 0)
                .unwrap_err()
                .contains("未配置 MFC6")
        );
        assert!(d.compile(&meters(), u64::MAX).is_err());
    }
    #[test]
    fn decimal_endpoints_do_not_round_a_larger_input_into_range() {
        let mut m = Meter::new(6, 38);
        m.limit = 150.;
        for (n, sccm) in [("150.00000", false), ("300", true)] {
            assert_eq!(m.parse_target(n, sccm).unwrap().code, 65535);
            assert!(
                m.parse_target(
                    &format!(
                        "{n}{}000000000000000001",
                        if n.contains('.') { "" } else { "." }
                    ),
                    sccm
                )
                .is_err()
            );
        }
        for n in ["", "-1", "1e2", "NaN", "150.01", "inf", "–"] {
            assert!(m.parse_target(n, false).is_err());
        }
        m.limit = 123.125;
        assert!(m.parse_target("00123.12500", false).is_ok());
        assert!(m.parse_target("123.12500000000000001", false).is_err());
    }
}
