#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(test)]
mod acceptance;
mod app;
mod demo;
mod gui;
mod model;
mod palette;
mod self_check;
mod settings;
mod software;
mod studio;
mod theme;

use app::{App, Mode};
use egui::{Context, ViewportBuilder, ViewportCommand};
use std::{
    env, fs, io,
    path::PathBuf,
    process::{Command, ExitCode},
    sync::atomic::{AtomicBool, Ordering},
};

const TITLE: &str = "Serial24";

#[derive(Default)]
struct Options {
    mode: Mode,
    root: PathBuf,
    software: bool,
    smoke: bool,
    check_experiment: bool,
}

impl Options {
    fn trace(&self, step: &str) {
        if self.smoke {
            let _ = fs::create_dir_all(&self.root);
            let tag = if self.software { "software" } else { "glow" };
            let _ = fs::write(
                self.root.join(format!("stage-{tag}.txt")),
                format!("{} {step}\n", std::process::id()),
            );
        }
    }
    fn parse() -> io::Result<Self> {
        let mut options = Self {
            root: settings::portable_root()?,
            // Non-interactive OpenSSH sessions may have a GL driver but no
            // working swap chain. Keep the interactive desktop on GL.
            software: cfg!(windows) && env::var_os("SSH_CONNECTION").is_some(),
            ..Self::default()
        };
        let mut args = env::args_os().skip(1);
        while let Some(arg) = args.next() {
            if arg == "--software" {
                options.software = true;
            } else if arg == "--gpu" {
                options.software = false;
            } else if arg == "--demo" {
                options.mode = Mode::Demo;
            } else if arg == "--stress" {
                options.mode = Mode::Stress(24);
            } else if let Some(value) = arg.to_str().and_then(|s| s.strip_prefix("--stress=")) {
                let n = value
                    .parse::<usize>()
                    .ok()
                    .filter(|&count| (1..=8192).contains(&count))
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "--stress=N needs a number within one 16 KiB serial frame (1..8192)",
                        )
                    })?;
                options.mode = Mode::Stress(n);
            } else if arg == "--smoke-experiment" {
                options.check_experiment = true;
            } else if arg == "--smoke-ui" {
                options.smoke = true;
            } else if arg == "--data-dir" {
                options.root = PathBuf::from(args.next().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "--data-dir needs a folder")
                })?);
            } else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Unknown argument: {}", arg.to_string_lossy()),
                ));
            }
        }
        if options.smoke && options.mode == Mode::Device {
            options.mode = Mode::Demo;
        }
        if options.root.is_relative() {
            options.root = env::current_dir()?.join(options.root);
        }
        Ok(options)
    }
}

enum Screen {
    Studio(Box<studio::Studio>),
    Stress(Box<App>),
}
impl Screen {
    fn draw(&mut self, ctx: &Context) {
        match self {
            Self::Studio(app) => app.draw(ctx),
            Self::Stress(app) => app.draw(ctx),
        }
    }
    fn finish(&mut self) {
        match self {
            Self::Studio(app) => app.finish(),
            Self::Stress(app) => app.finish(),
        }
    }
    fn stats(&self) -> (Option<egui::Rect>, usize, usize) {
        match self {
            Self::Studio(app) => app.stats(),
            Self::Stress(app) => (
                app.chart.plot_rect(),
                app.model.channels.selected.len(),
                app.model.channels.history.len(),
            ),
        }
    }
    fn fast_plot(&self) -> Option<egui::Rect> {
        match self {
            Self::Studio(_) => None,
            Self::Stress(a) => a.chart.plot_rect(),
        }
    }
}
struct Desktop {
    app: Screen,
    frames: u32,
    smoke: Option<PathBuf>,
    backend: &'static str,
}

impl Desktop {
    fn new(ctx: &Context, options: &Options) -> Self {
        options.trace("window created");
        let backend = if options.software { "software" } else { "glow" };
        let desktop = Self {
            app: if matches!(options.mode, Mode::Stress(_)) {
                Screen::Stress(Box::new(App::new(ctx, options.mode, &options.root)))
            } else {
                Screen::Studio(Box::new(studio::Studio::new(
                    ctx,
                    &options.root,
                    options.mode == Mode::Demo,
                )))
            },
            frames: 0,
            smoke: options
                .smoke
                .then(|| options.root.join(format!("native-{backend}.txt"))),
            backend,
        };
        options.trace("model created");
        desktop
    }

    fn frame(&mut self, ctx: &Context) {
        self.app.draw(ctx);
        if let Some(path) = &self.smoke {
            self.frames += 1;
            if self.frames == 1 || self.frames >= 6 {
                let (plot, visible, points) = self.app.stats();
                let valid = plot.is_some_and(|r| r.is_positive());
                let log = format!(
                    "backend={} frames={} dpi={} plot={plot:?} visible={} points={} valid={valid}\n",
                    self.backend,
                    self.frames,
                    ctx.pixels_per_point(),
                    visible,
                    points
                );
                fs::create_dir_all(path.parent().unwrap())
                    .and_then(|_| fs::write(path, log))
                    .expect("write UI smoke result");
            }
            if self.frames >= 6 {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else {
                ctx.request_repaint();
            }
        }
    }
}

impl eframe::App for Desktop {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        self.frame(ctx);
    }
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.app.finish();
    }
}

fn viewport(options: &Options) -> ViewportBuilder {
    if !matches!(options.mode, Mode::Stress(_)) {
        return studio::viewport(&options.root, options.mode == Mode::Demo);
    }
    theme::viewport()
        .with_title(TITLE)
        .with_inner_size([1036., 502.])
        .with_min_inner_size([1036., 476.])
        .with_max_inner_size([3400., 4700.])
}

fn run(options: &Options) -> Result<(), Box<dyn std::error::Error>> {
    if options.check_experiment {
        return self_check::run(&options.root).map_err(Into::into);
    }
    options.trace("starting window system");
    if options.software {
        software::run(options)?;
    } else {
        let native = eframe::NativeOptions {
            viewport: viewport(options),
            centered: false,
            persist_window: false,
            ..Default::default()
        };
        let created = AtomicBool::new(false);
        let result = eframe::run_native(
            TITLE,
            native,
            Box::new(|cc| {
                created.store(true, Ordering::Relaxed);
                Ok(Box::new(Desktop::new(&cc.egui_ctx, options)))
            }),
        );
        if let Err(err) = result {
            if created.load(Ordering::Relaxed) {
                return Err(err.into());
            }
            // A failed winit event loop cannot be constructed twice in one
            // process. Retry once in CPU mode only before a session can exist.
            eprintln!("OpenGL unavailable: {err}. Trying software output.");
            options.trace(&format!("OpenGL unavailable: {err}"));
            let result = Command::new(env::current_exe()?)
                .args(env::args_os().skip(1))
                .arg("--software")
                .spawn()?;
            if options.smoke && !result.wait_with_output()?.status.success() {
                return Err(err.into());
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let options = match Options::parse() {
        Ok(options) => options,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = run(&options) {
        eprintln!("Serial24: {e}");
        let _ = fs::write(
            options.root.join("serial24-startup-error.log"),
            format!("{e}\n"),
        );
        ExitCode::FAILURE
    } else {
        options.trace("clean exit");
        ExitCode::SUCCESS
    }
}
