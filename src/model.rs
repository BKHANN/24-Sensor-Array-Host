//! UI-side state machine. Only acknowledged events can start a recording
//! or advance the on-disk row count. No serial or file I/O belongs here.
use crate::palette::Palette;
use crate::settings::Interval;
use capture::{Command, Event, format_values};
use egui::Color32;
use history::History;
use std::path::PathBuf;

pub const RETAINED_POINTS: usize = 500_000;
// Keep an unexpectedly wide frame from exhausting a small machine. This
// affects only the rolling view. The recorder retains every row and column.
const TOTAL_SLOTS: usize = RETAINED_POINTS * 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Refresh,
    Open,
    Close,
    Start,
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Link {
    #[default]
    Disconnected,
    Ready,
    Recording,
}

pub(crate) struct Channels {
    pub(crate) history: History,
    pub(crate) selected: Vec<(usize, Color32)>,
    palette: Palette,
    colors: Vec<Option<Color32>>,
}

impl Channels {
    fn retention(channels: usize) -> usize {
        RETAINED_POINTS.min(TOTAL_SLOTS / channels.max(1)).max(1)
    }

    pub(crate) fn new(n: usize) -> Self {
        let capacity = Self::retention(n);
        Self {
            history: History::new(n, capacity),
            selected: Vec::with_capacity(n),
            palette: Palette::new(),
            colors: vec![None; n],
        }
    }

    pub(crate) fn capacity(&self) -> usize {
        Self::retention(self.history.channels())
    }

    pub(crate) fn color(&self, channel: usize) -> Option<Color32> {
        self.colors.get(channel).copied().flatten()
    }

    fn show(&mut self, channel: usize) {
        if self.colors[channel].is_none() {
            let color = self.palette.take();
            self.colors[channel] = Some(color);
            self.selected.push((channel, color));
        }
    }

    pub(crate) fn toggle(&mut self, channel: usize) -> bool {
        if channel >= self.history.channels() {
            return false;
        }
        if let Some(c) = self.colors[channel].take() {
            self.selected.retain(|(n, _)| *n != channel);
            self.palette.release(c);
        } else {
            self.show(channel);
        }
        true
    }

    pub(crate) fn show_all(&mut self) {
        for i in 0..self.history.channels() {
            self.show(i);
        }
    }

    pub(crate) fn hide_all(&mut self) {
        for (channel, c) in self.selected.drain(..) {
            self.colors[channel] = None;
            self.palette.release(c);
        }
    }
}

pub(crate) struct Model {
    pub(crate) link: Link,
    pub(crate) pending: Option<Action>,
    pub(crate) ports: Vec<String>,
    pub(crate) port: String,
    pub(crate) baud: u32,
    pub(crate) name: String,
    pub(crate) interval: Interval,
    pub(crate) directory: PathBuf,
    pub(crate) file: Option<PathBuf>,
    pub(crate) saved: u64,
    pub(crate) channels: Channels,
    pub(crate) status: String,
    pub(crate) warning: bool,
    pub(crate) errors: String,
}

impl Model {
    pub(crate) fn new(directory: PathBuf, interval: Interval) -> Self {
        Self {
            link: Link::Disconnected,
            pending: None,
            ports: vec![],
            port: String::new(),
            baud: 115200,
            name: "data".into(),
            interval,
            directory,
            file: None,
            saved: 0,
            channels: Channels::new(0),
            status: String::new(),
            warning: false,
            errors: String::new(),
        }
    }

    pub(crate) fn can(&self, action: Action) -> bool {
        if self.pending.is_some() {
            return false;
        }
        match action {
            Action::Refresh => self.link == Link::Disconnected,
            Action::Open => self.link == Link::Disconnected && !self.port.is_empty(),
            Action::Close => self.link != Link::Disconnected,
            Action::Start => self.link == Link::Ready,
            Action::Stop => self.link == Link::Recording,
        }
    }

    pub(crate) fn command(&self, action: Action) -> Option<Command> {
        if !self.can(action) {
            return None;
        }
        Some(match action {
            Action::Refresh => Command::Refresh,
            Action::Open => Command::Open {
                port: self.port.clone(),
                baud: self.baud,
            },
            Action::Close => Command::Close,
            Action::Start => Command::Start {
                directory: self.directory.clone(),
                name: self.name.clone(),
            },
            Action::Stop => Command::Stop,
        })
    }

    pub(crate) fn summary(&self) -> &'static str {
        match self.pending {
            Some(Action::Refresh) => "正在刷新串口",
            Some(Action::Open) => "正在打开串口",
            Some(Action::Start) => "正在启动采集",
            Some(Action::Stop) => "正在保存并停止",
            Some(Action::Close) => "正在关闭串口",
            None => match self.link {
                Link::Recording => "采集中",
                Link::Ready => "串口已打开",
                Link::Disconnected if self.ports.is_empty() => "未发现串口",
                Link::Disconnected => "串口未打开",
            },
        }
    }

    pub(crate) fn buffered(&self) -> u64 {
        self.channels.history.end().saturating_sub(self.saved)
    }

    pub(crate) fn fail(&mut self, message: &str) {
        if self.errors.len() > 4096 {
            self.errors.clear();
        }
        if !self.errors.is_empty() {
            self.errors.push('\n');
        }
        self.errors.push_str(message);
    }

    fn append(&mut self, message: &str) {
        if self.status.len() > 8192 {
            self.status.clear();
        }
        if !self.status.is_empty() {
            self.status.push('\n');
        }
        self.status.push_str(message);
    }

    pub(crate) fn receive(&mut self, event: Event) {
        match event {
            Event::Ports(ports) => {
                self.pending = None;
                self.ports = ports;
                if !self.ports.contains(&self.port) {
                    self.port = self.ports.first().cloned().unwrap_or_default();
                }
            }
            Event::Opened { port, baud } => {
                self.pending = None;
                self.link = Link::Ready;
                self.port = port;
                self.baud = baud;
                self.warning = false;
                self.append("串口已打开");
            }
            Event::Started(path) => {
                self.pending = None;
                self.link = Link::Recording;
                self.file = Some(path);
                self.saved = 0;
                self.channels = Channels::new(0);
                self.warning = false;
                self.status = "等待首帧数据".into();
            }
            Event::Sample { values, warning } => {
                if self.channels.history.channels() == 0 {
                    let skipped = self.channels.history.end();
                    self.channels = Channels::new(values.len());
                    self.channels.history.skip(skipped);
                }
                debug_assert_eq!(self.channels.history.channels(), values.len());
                self.channels.history.push(&values);
                self.warning = warning.is_some();
                self.status = warning.unwrap_or_default();
                self.append(&format_values(&values));
            }
            Event::DisplayGap { rows } => {
                self.channels.history.skip(rows);
                self.fail(&format!(
                    "窗口积压，跳过 {rows} 行显示。CSV 仍按原始采集顺序保存。"
                ));
            }
            Event::Warning(message) => {
                self.status = message;
                self.warning = true;
            }
            Event::Saved { path, rows } => {
                if self.file.as_ref() == Some(&path) {
                    self.saved = self.saved.max(rows);
                }
            }
            Event::Stopped => {
                if self.pending != Some(Action::Close) {
                    self.pending = None;
                }
                self.link = Link::Ready;
                if self.buffered() != 0 {
                    self.fail(&format!(
                        "原文件仍有 {} 行未确认写入，请检查保存结果。",
                        self.buffered()
                    ));
                } else if self.saved == 0 {
                    self.append("采集已停止，未收到有效数据");
                } else {
                    self.append(&format!("采集已停止，已保存 {} 行", self.saved));
                }
            }
            Event::Closed => {
                self.pending = None;
                self.link = Link::Disconnected;
                self.append("串口已关闭");
            }
            Event::Error(message) => {
                self.pending = None;
                self.fail(&message);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> Model {
        Model::new("output_data".into(), Interval::One)
    }

    #[test]
    fn gap_in_display_keeps_csv_counts_and_absolute_positions() {
        let mut m = model();
        m.receive(Event::Started("a.csv".into()));
        m.receive(Event::DisplayGap { rows: 101 });
        m.receive(Event::Sample {
            values: vec![2.],
            warning: None,
        });
        assert_eq!(m.channels.history.get(0, 101), Some(2.));
        m.receive(Event::DisplayGap { rows: 5 });
        m.receive(Event::Sample {
            values: vec![3.],
            warning: None,
        });
        assert_eq!(m.channels.history.start(), 107);
        assert_eq!(m.channels.history.get(0, 107), Some(3.));
        m.receive(Event::Saved {
            path: "a.csv".into(),
            rows: 108,
        });
        m.receive(Event::Stopped);
        assert_eq!(m.buffered(), 0);
        assert!(!m.errors.contains("未确认"));
    }

    #[test]
    fn all_channels_can_be_visible_and_colors_recycle_in_fifo_order() {
        let mut c = Channels::new(512);
        c.show_all();
        assert_eq!(c.selected.len(), 512);
        let a = c.color(0);
        let b = c.color(29);
        assert_ne!(a, b);
        assert!(c.toggle(29));
        assert!(c.toggle(0));
        assert!(c.toggle(0));
        assert_eq!(c.color(0), b);
        assert!(c.toggle(29));
        assert_eq!(c.color(29), a);
        assert!(!c.toggle(512));
        c.hide_all();
        assert!(c.selected.is_empty());
        c.show_all();
        assert_eq!(c.selected.len(), 512);
        assert!(c.colors.iter().all(Option::is_some));
    }

    #[test]
    fn only_ack_can_enable_start() {
        let mut m = model();
        assert!(!m.can(Action::Open));
        m.receive(Event::Ports(vec!["COM2".into()]));
        assert_eq!(
            m.command(Action::Open),
            Some(Command::Open {
                port: "COM2".into(),
                baud: 115200
            })
        );
        m.pending = Some(Action::Open);
        assert!(!m.can(Action::Open));
        m.receive(Event::Error("busy".into()));
        assert_eq!(m.link, Link::Disconnected);
        assert!(!m.can(Action::Start));
        m.receive(Event::Opened {
            port: "COM2".into(),
            baud: 115200,
        });
        assert!(m.can(Action::Start));
        assert!(!m.can(Action::Open));
    }

    #[test]
    fn stop_keeps_plot_but_new_session_resets_header_and_colors() {
        let mut m = model();
        m.receive(Event::Started("a.csv".into()));
        m.receive(Event::Sample {
            values: vec![1., 2.],
            warning: None,
        });
        assert!(m.channels.toggle(0));
        m.receive(Event::Sample {
            values: vec![0., 0.],
            warning: Some("超时".into()),
        });
        assert_eq!(m.status, "超时\n0.0,0.0");
        assert_eq!(m.buffered(), 2);
        m.receive(Event::Saved {
            path: "a.csv".into(),
            rows: 2,
        });
        m.receive(Event::Stopped);
        assert_eq!(m.channels.history.end(), 2);
        assert_eq!(m.buffered(), 0);
        assert!(m.errors.is_empty());
        m.receive(Event::Started("b.csv".into()));
        assert!(m.channels.selected.is_empty());
        assert_eq!(m.channels.history.end(), 0);
        m.receive(Event::Sample {
            values: vec![8.],
            warning: None,
        });
        assert_eq!(m.channels.history.channels(), 1);
        m.receive(Event::Saved {
            path: "a.csv".into(),
            rows: 2,
        });
        assert_eq!(m.saved, 0);
        m.receive(Event::Stopped);
        assert!(m.errors.contains("未确认"));
        assert!(!m.status.contains("已保存"));
    }
}
