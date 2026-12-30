use crate::{
    demo,
    model::{Action, Link, Model},
    settings::{Interval, Preferences},
    theme::{self, Artwork},
};
use capture::{Command, Event, Worker};
use chart::Chart;
use egui::{Context, ViewportCommand};
use std::{
    path::Path,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Device,
    Demo,
    Stress(usize),
}

pub(crate) struct App {
    pub(crate) mode: Mode,
    pub(crate) model: Model,
    pub(crate) art: Artwork,
    pub(crate) chart: Chart,
    worker: Worker,
    preferences: Preferences,
    closing: bool,
}

impl App {
    pub(crate) fn new(ctx: &Context, mode: Mode, root: &Path) -> Self {
        theme::install(ctx);
        let art = Artwork::load(ctx);
        let redraw = ctx.clone();
        let (interval, preferences) = Preferences::open(root, move || redraw.request_repaint());
        let redraw = ctx.clone();
        let wake = move || redraw.request_repaint();
        let worker = match mode {
            Mode::Device => Worker::spawn(wake),
            Mode::Demo | Mode::Stress(_) => Worker::spawn_with_transport(wake, demo::Simulator),
        };
        let directory = root.join(if mode == Mode::Device {
            "output_data"
        } else {
            "demo_data"
        });
        let mut model = Model::new(directory, interval);
        if let Mode::Stress(channels) = mode {
            demo::seed(&mut model, channels);
        }
        if let Err(e) = worker.try_send(Command::SetSaveInterval(interval.duration())) {
            model.fail(&e);
        }
        let mut app = Self {
            mode,
            model,
            art,
            chart: Chart::default(),
            worker,
            preferences,
            closing: false,
        };
        app.request(Action::Refresh);
        app
    }

    pub(crate) fn request(&mut self, action: Action) {
        let Some(cmd) = self.model.command(action) else {
            return;
        };
        match self.worker.try_send(cmd) {
            Ok(()) => self.model.pending = Some(action),
            Err(e) => self.model.fail(&e),
        }
    }

    pub(crate) fn set_interval(&mut self, interval: Interval) {
        if interval == self.model.interval {
            return;
        }
        match self
            .worker
            .try_send(Command::SetSaveInterval(interval.duration()))
        {
            Err(e) => self.model.fail(&e),
            Ok(()) => {
                self.model.interval = interval;
                if !self.preferences.change(interval) {
                    self.model.fail("无法记住设置，重启后需重新选择");
                }
            }
        }
    }

    fn pump(&mut self, ctx: Option<&Context>) {
        let start = Instant::now();
        while let Some(event) = self.worker.try_recv() {
            if matches!(event, Event::Started(_)) {
                self.chart.reset();
            }
            self.model.receive(event);
            if let Some(ctx) = ctx
                && start.elapsed() > Duration::from_millis(2)
            {
                // Limit catch-up work after the window has been minimized.
                ctx.request_repaint();
                break;
            }
        }
        for e in self.preferences.errors.try_iter() {
            self.model.fail(&e);
        }
    }

    pub(crate) fn draw(&mut self, ctx: &Context) {
        self.pump(Some(ctx));
        // Keep the GPU window alive until the last batch is acknowledged.
        // On a file error, leave it open so the operator can read the path.
        if ctx.input(|i| i.viewport().close_requested())
            && (self.model.link == Link::Recording || self.model.pending.is_some())
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.closing = true;
        }
        if self.closing && self.model.pending.is_none() {
            if self.model.link == Link::Recording {
                self.request(Action::Close);
            } else {
                self.closing = false;
                if self.model.errors.is_empty() {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
        self.interface(ctx);
    }

    pub(crate) fn finish(&mut self) {
        self.worker.shutdown();
        self.pump(None);
    }
}
