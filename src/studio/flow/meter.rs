//! Live observations and explicitly confirmed device configuration.
//! Editing the host-side conversion factor never writes to an instrument.
use super::*;
use experiment::{Measurement, Service, ServiceData, ServiceResult};

#[derive(Default)]
pub(super) struct DevicePanel {
    index: usize,
    input: String,
    confirm: Option<(Meter, u32)>,
    status: String,
    range: String,
    message: String,
    failed: bool,
}

impl Row {
    fn summary(&self, scale: f64) -> String {
        match &self.measured {
            None => "尚未读取".into(),
            Some(Err(e)) => format!("{}    {e}", self.observed_at),
            Some(Ok(v)) => format!(
                "{}    实测 {:.2} %  ·  {:.2} sccm    入口压力 {:.2} kPa    阀门开度 {:.2} %    气路温度 {:.2} °C",
                self.observed_at,
                v.percent,
                v.sccm(scale),
                v.pressure_kpa,
                v.valve_percent,
                v.temperature_c
            ),
        }
    }

    pub(super) fn measured_cell(&self, ui: &mut Ui, s: Skin, width: f32, scale: f64) {
        let label = match &self.measured {
            None => s.sub("—"),
            Some(Ok(v)) => s
                .sub(format!("{:.2}", v.sccm(scale)))
                .monospace()
                .color(s.ink),
            Some(Err(_)) => s.sub("缺测").color(s.warn),
        };
        let response = ui.add_sized([width, 30.], Label::new(label).truncate());
        if response.hovered() {
            response.on_hover_text(self.summary(scale));
        }
    }
    pub(super) fn details(&self, ui: &mut Ui, s: Skin, scale: f64) {
        let text = self.summary(scale);
        let color = if matches!(self.measured, Some(Err(_))) {
            s.warn
        } else {
            s.muted
        };
        ui.label(s.sub(text).color(color));
    }
}

impl Studio {
    pub(in crate::studio) fn meter_readings(&mut self, sec: Option<u64>, values: Vec<Measurement>) {
        if sec.is_none() {
            self.gas.probing = false;
        }
        let time = sec.map_or_else(
            || chrono::Local::now().format("%H:%M:%S").to_string(),
            |k| format!("第 {k} 秒"),
        );
        for v in values {
            if let Some((_, row)) = self
                .config
                .meters
                .iter()
                .zip(&mut self.gas.rows)
                .find(|(m, _)| m.id == v.id && m.address == v.address)
            {
                row.measured = Some(v.value);
                row.observed_at.clone_from(&time);
            }
        }
    }

    fn request_probe(&mut self, meters: Vec<Meter>) {
        if self.send(Action::Probe(meters)) {
            self.gas.probing = true;
            self.gas.last_probe = Some(Instant::now());
        }
    }

    pub(super) fn meter_tools(&mut self, ui: &mut Ui, valid: bool) {
        let s = self.skin;
        let idle = !self.live.busy()
            && !self.gas.busy
            && valid
            && self.open[1].is_some()
            && self.dialog.is_none();
        let mut read = false;
        ui.horizontal_wrapped(|ui| {
            if !self.live.linked() {
                read = s
                    .button(
                        ui,
                        if self.gas.probing {
                            "读取中…"
                        } else {
                            "读取实测"
                        },
                        idle && !self.gas.probing,
                    )
                    .clicked();
                if ui
                    .add_enabled(
                        idle || self.gas.monitoring,
                        Checkbox::new(&mut self.gas.monitoring, "每秒监测"),
                    )
                    .on_hover_text(
                        "在本页轮询已配置的设备，离开页面时停止。联动实验始终读取脚本参与设备。",
                    )
                    .changed()
                {
                    self.gas.last_probe = None;
                }
            } else {
                ui.label(s.sub("每秒读取脚本参与设备"));
            }
            ui.checkbox(&mut self.gas.show_details, "实测详情");
            if !self.gas.monitoring
                && !self.live.linked()
                && self.gas.rows.iter().any(|r| r.measured.is_some())
            {
                ui.label(s.sub("显示上次读数"));
            }
            right(ui, |ui| {
                if s.button(ui, "状态与量程…", idle && !self.gas.probing)
                    .clicked()
                {
                    self.gas.monitoring = false;
                    self.gas.device = DevicePanel::default();
                    self.dialog = Some(Dialog::Meter);
                }
            });
        });
        if self.gas.monitoring && idle && self.dialog.is_none() {
            let wait = self.gas.last_probe.map_or(Duration::ZERO, |t| {
                Duration::from_secs(1).saturating_sub(t.elapsed())
            });
            if wait.is_zero() && !self.gas.probing {
                read = true;
            } else if !wait.is_zero() {
                ui.ctx().request_repaint_after(wait);
            }
        }
        if read {
            self.request_probe(self.meters());
            if self.gas.monitoring {
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            }
        }
    }

    fn service_request(&mut self, meter: Meter, op: Service) {
        if self.send(Action::Service(meter, op)) {
            self.gas.busy = true;
            self.gas.servicing = true;
            let d = &mut self.gas.device;
            d.failed = false;
            match op {
                Service::Status => d.status.clear(),
                Service::Range | Service::SetRange(_) => d.range.clear(),
            }
            d.message = match op {
                Service::SetRange(_) => "正在准备、写入并回读量程…",
                _ => "正在查询设备…",
            }
            .into();
        }
    }

    pub(in crate::studio) fn meter_result(&mut self, reply: ServiceResult) {
        self.gas.busy = false;
        self.gas.servicing = false;
        let Some((cfg, row)) = self
            .config
            .meters
            .iter_mut()
            .zip(&mut self.gas.rows)
            .find(|(m, _)| m.id == reply.id && m.address == reply.address)
        else {
            self.fail("流量计配置已变化，请重新核对量程");
            return;
        };
        let d = &mut self.gas.device;
        d.failed = reply.result.is_err();
        d.message = match reply.result {
            Err(e) => {
                if matches!(reply.op, Service::SetRange(_)) {
                    row.measured = None;
                    self.gas.problem = format!("MFC{} · {e}", cfg.id);
                }
                e
            }
            Ok(ServiceData::Status(words)) => {
                d.status = words.map(|w| format!("{w:04X}")).join("  ");
                "已读取状态原码".into()
            }
            Ok(ServiceData::Range(range)) => {
                d.range = format!("{}    ·    RIV  {}", range.value, range.raw);
                if let Service::SetRange(n) = reply.op {
                    cfg.full_scale = range.value;
                    row.measured = None;
                    row.reset_receipt();
                    if row.input() != Input::Missing {
                        row.update(&cfg.meter(row.limit));
                    }
                    d.input.clear();
                    self.gas.problem.clear();
                    format!("量程已回读核对，本地满量程已更新为 {n} sccm")
                } else if range.value != cfg.full_scale {
                    d.failed = true;
                    "设备量程与本地满量程不同，请核对 sccm 换算。未修改本地配置。".into()
                } else {
                    "已读取设备量程，本地配置保持不变".into()
                }
            }
        };
    }

    pub(in crate::studio) fn meter_dialog(&mut self, ui: &mut Ui, dialog: Dialog) {
        let s = self.skin;
        let available =
            !self.live.busy() && self.open[1].is_some() && !self.gas.probing && !self.gas.busy;
        if dialog == Dialog::ConfirmRange {
            let Some((meter, n)) = self.gas.device.confirm.clone() else {
                self.dialog = None;
                return;
            };
            let mut name = format!("MFC{}", meter.id);
            if !meter.name.trim().is_empty() && meter.name != name {
                name.push_str(" · ");
                name.push_str(&meter.name);
            }
            ui.label(
                s.text(
                    format!(
                        "{name}    地址 {}  (0x{:02X})",
                        meter.address, meter.address
                    ),
                    14.,
                )
                .strong(),
            );
            ui.label(format!(
                "本地满量程 {} sccm    →    设备新量程 {n} sccm",
                meter.full_scale
            ));
            ui.colored_label(
                s.warn,
                "此操作将改变设备量程及百分比对应的实际流量。请确认设备和气路允许修改。",
            );
            ui.label(s.sub("准备应答通过后写入 AIF，再用 RIV 回读。只有回读一致才同步本地量程。"));
            ui.add_space(8.);
            ui.horizontal(|ui| {
                if s.button(ui, "取消", true).clicked() {
                    self.gas.device.confirm = None;
                    self.dialog = Some(Dialog::Meter);
                }
                let same = self.meters().get(self.gas.device.index) == Some(&meter);
                if s.primary(ui, "确认写入设备", available && same).clicked() {
                    self.gas.device.confirm = None;
                    self.dialog = Some(Dialog::Meter);
                    self.service_request(meter, Service::SetRange(n));
                }
            });
            return;
        }
        let meters = self.meters();
        let d = &mut self.gas.device;
        let mut index = d.index;
        ui.add_enabled_ui(available, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (i, m) in meters.iter().enumerate() {
                    ui.selectable_value(&mut index, i, format!("MFC{}", m.id));
                }
            });
        });
        if index != d.index {
            *d = DevicePanel {
                index,
                ..Default::default()
            };
        }
        let Some(meter) = meters.get(index) else {
            self.dialog = None;
            return;
        };
        ui.label(format!(
            "{}    地址 {} (0x{:02X})    本地满量程 {} sccm",
            meter.name, meter.address, meter.address, meter.full_scale
        ));
        let mut op = None;
        let mut probe = false;
        ui.horizontal_wrapped(|ui| {
            probe = s.button(ui, "读取本机实测", available).clicked();
            if s.button(ui, "查询状态", available).clicked() {
                op = Some(Service::Status);
            }
            if s.button(ui, "查询量程", available).clicked() {
                op = Some(Service::Range);
            }
        });
        let row = &self.gas.rows[index];
        if row.measured.is_some() {
            row.details(ui, s, meter.full_scale);
        }
        if !d.status.is_empty() {
            ui.label(
                s.sub(format!("状态字（十六进制）    {}", d.status))
                    .monospace(),
            );
        }
        if !d.range.is_empty() {
            ui.label(format!("量程回读    {}", d.range));
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label("新设备量程");
            let field = ui.add_enabled(
                available,
                s.field(&mut d.input)
                    .desired_width(111.)
                    .hint_text("正整数"),
            );
            name_control(&field, || "新设备量程 sccm".into());
            ui.label("sccm");
            let n = d
                .input
                .parse::<u32>()
                .ok()
                .filter(|n| *n > 0 && d.input.bytes().all(|c| c.is_ascii_digit()));
            if s.button(ui, "写入量程…", available && n.is_some())
                .clicked()
                && let Some(n) = n
            {
                d.confirm = Some((meter.clone(), n));
                self.dialog = Some(Dialog::ConfirmRange);
            }
            if n.is_none() && !d.input.is_empty() {
                ui.colored_label(s.bad, "请填写有效的正整数");
            }
        });
        if !d.message.is_empty() {
            ui.colored_label(if d.failed { s.bad } else { s.ink }, &d.message);
        }
        if s.button(ui, "关闭", !self.gas.servicing).clicked() {
            self.dialog = None;
        }
        if let Some(op) = op {
            self.service_request(meter.clone(), op);
        }
        if probe {
            self.request_probe(vec![meter.clone()]);
        }
    }
}
