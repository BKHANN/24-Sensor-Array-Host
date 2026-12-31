//! CPU window for computers without a usable OpenGL driver. The same view,
//! input handling, command queue and chart geometry are used in both modes.
mod lines;
mod spans;
use crate::{Desktop, Options, viewport};
use egui::{Context, FullOutput, Mesh, Rect, Shape, ViewportCommand, ViewportId};
use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use egui_winit::accesskit_winit;
use std::{error::Error, num::NonZeroU32, sync::Arc, time::Instant};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy, OwnedDisplayHandle},
    window::{Window, WindowId},
};

/// Filled column spans are already aligned to the physical pixel grid. Avoid
/// rasterizing them as alpha-blended triangles into a second full-screen
/// surface. Leave overlays and drag selection to the generic painter.
pub(crate) struct Renderer {
    gui: EguiSoftwareRender,
    spans: spans::Spans,
    lines: lines::Coverage,
    bgra: bool,
    base: Vec<[u8; 4]>,
    last: Vec<egui::ClippedPrimitive>,
    last_layers: Vec<lines::Layer>,
    includes_layers: bool,
    size: (usize, usize, f32),
}

pub(crate) struct Scene {
    jobs: Vec<egui::ClippedPrimitive>,
    overlay: Vec<egui::ClippedPrimitive>,
    textures: egui::TexturesDelta,
    scale: f32,
    columns: Option<Arc<Mesh>>,
    layers: Vec<lines::Layer>,
}

impl Scene {
    pub(crate) fn prepare(ctx: &Context, mut out: FullOutput, plot: Option<Rect>) -> Self {
        let mut overlay = Vec::new();
        let columns = plot.and_then(|plot| {
            let index = out.shapes.iter().position(|s| {
                let Shape::Mesh(mesh) = &s.shape else {
                    return false;
                };
                s.clip_rect == plot
                    && mesh.texture_id == egui::TextureId::default()
                    && mesh.vertices.len().is_multiple_of(4)
            })?;
            overlay = ctx.tessellate(out.shapes.split_off(index + 1), out.pixels_per_point);
            match out.shapes.pop()?.shape {
                Shape::Mesh(mesh) => Some(mesh),
                _ => None,
            }
        });
        let layers = if plot.is_none() {
            lines::split(ctx, &mut out.shapes, out.pixels_per_point)
        } else {
            vec![]
        };
        Self {
            layers,
            columns,
            overlay,
            scale: out.pixels_per_point,
            jobs: ctx.tessellate(out.shapes, out.pixels_per_point),
            textures: out.textures_delta,
        }
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> (usize, bool) {
        let n = self
            .jobs
            .iter()
            .chain(&self.overlay)
            .map(|p| match &p.primitive {
                egui::epaint::Primitive::Mesh(m) => m.vertices.len(),
                _ => 0,
            })
            .sum::<usize>()
            + self.columns.as_ref().map_or(0, |m| m.vertices.len());
        (n, self.columns.is_some())
    }
}

fn unchanged(a: &[egui::ClippedPrimitive], b: &[egui::ClippedPrimitive]) -> bool {
    use egui::epaint::Primitive;
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.clip_rect == b.clip_rect
                && matches!(
                    (&a.primitive,&b.primitive),(Primitive::Mesh(x),Primitive::Mesh(y)) if x==y
                )
        })
}

fn unchanged_layers(a: &[lines::Layer], b: &[lines::Layer]) -> bool {
    use lines::Layer::*;
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| match (a, b) {
            (Series(p, r), Series(q, s)) => r == s && p == q,
            (Widgets(x), Widgets(y)) => unchanged(x, y),
            _ => false,
        })
}

impl Renderer {
    pub(crate) fn new(order: ColorFieldOrder) -> Self {
        Self {
            gui: EguiSoftwareRender::new(order).with_caching(false),
            spans: spans::Spans::default(),
            lines: lines::Coverage::default(),
            base: Vec::new(),
            last: Vec::new(),
            last_layers: Vec::new(),
            includes_layers: false,
            size: (0, 0, 0.),
            bgra: matches!(order, ColorFieldOrder::Bgra),
        }
    }

    pub(crate) fn paint(&mut self, screen: &mut [[u8; 4]], w: usize, h: usize, scene: Scene) {
        // Reuse the background and controls while the axes and series move.
        // Compare mesh contents, clip rects, scale and texture revisions; never
        // key the cache just by the current length or a lossy hash.
        let size = (w, h, scene.scale);
        let mut textures = scene.textures;
        let free = std::mem::take(&mut textures.free);
        // New glyphs are appended as partial updates to the font atlas. They
        // do not change glyphs referenced by an otherwise identical mesh.
        let invalidate = textures
            .set
            .iter()
            .any(|(id, delta)| *id != egui::TextureId::default() || delta.is_whole());
        let redraw = size != self.size || invalidate || !unchanged(&scene.jobs, &self.last);
        // A pointer moving over a stationary chart can produce identical
        // layers. After two identical frames, reuse the composited pixels in
        // the existing base buffer. A changed layer forces a fresh base.
        let stable = !redraw
            && !scene.layers.is_empty()
            && textures.set.is_empty()
            && free.is_empty()
            && scene.columns.is_none()
            && scene.overlay.is_empty()
            && unchanged_layers(&scene.layers, &self.last_layers);
        if stable && self.includes_layers {
            screen.copy_from_slice(&self.base);
            return;
        }
        if redraw || self.includes_layers {
            self.base.resize(w * h, [0; 4]);
            self.base.fill([0; 4]);
            let mut target = BufferMutRef::new(&mut self.base, w, h);
            self.gui
                .render(&mut target, &scene.jobs, &textures, scene.scale);
            textures.set.clear();
            self.last = scene.jobs;
            self.size = size;
        }
        screen.copy_from_slice(&self.base);
        if let Some(mesh) = scene.columns {
            self.spans
                .paint(screen, [w, h], scene.scale, &mesh, self.bgra);
        }
        if !scene.overlay.is_empty() || !textures.set.is_empty() {
            self.gui.render(
                &mut BufferMutRef::new(screen, w, h),
                &scene.overlay,
                &textures,
                scene.scale,
            );
            textures.set.clear();
        }
        for layer in &scene.layers {
            match layer {
                lines::Layer::Series(path, clip) => {
                    self.lines.paint(screen, size, path, *clip, self.bgra)
                }
                lines::Layer::Widgets(batch) => self.gui.render(
                    &mut BufferMutRef::new(screen, w, h),
                    batch,
                    &textures,
                    scene.scale,
                ),
            }
        }
        if stable {
            self.base.copy_from_slice(screen);
        }
        self.last_layers = scene.layers;
        self.includes_layers = stable;
        if !free.is_empty() {
            textures.free = free;
            self.gui.render(
                &mut BufferMutRef::new(screen, w, h),
                &[],
                &textures,
                scene.scale,
            );
        }
    }
}

#[test]
fn repeated_dense_frames_refresh_after_a_path_change_or_removal() {
    let mut renderer = Renderer::new(ColorFieldOrder::Rgba);
    let mut pixels = vec![[0; 4]; 128 * 36];
    let mut render = |height: Option<f32>| {
        let layers = height
            .into_iter()
            .map(|y| {
                let path = egui::epaint::PathShape::line(
                    (0..128).map(|x| egui::pos2(x as f32, y)).collect(),
                    egui::Stroke::new(1.5_f32, egui::Color32::RED),
                );
                lines::Layer::Series(
                    path,
                    Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(128., 36.)),
                )
            })
            .collect();
        let frame = Scene {
            jobs: vec![],
            overlay: vec![],
            textures: Default::default(),
            scale: 1.,
            columns: None,
            layers,
        };
        pixels.fill([43; 4]);
        renderer.paint(&mut pixels, 128, 36, frame);
        pixels.clone()
    };
    let a = render(Some(7.));
    assert!(a == render(Some(7.)));
    assert!(a == render(Some(7.)));
    let b = render(Some(12.));
    assert!(b != a);
    assert!(b == render(Some(12.)));
    assert!(render(None).iter().all(|p| *p == [0; 4]));
}

struct Native {
    surface: softbuffer::Surface<OwnedDisplayHandle, Arc<Window>>,
    input: egui_winit::State,
    frame: Desktop,
    painter: Renderer,
    pending_textures: egui::TexturesDelta,
    window: Arc<Window>,
}

impl Native {
    fn open(
        el: &ActiveEventLoop,
        proxy: EventLoopProxy<Wake>,
        ctx: &Context,
        options: &Options,
    ) -> Result<Self, Box<dyn Error>> {
        // AccessKit must attach before the native window is shown for the first time.
        let viewport = viewport(options).with_visible(false);
        let window = Arc::new(egui_winit::create_window(ctx, el, &viewport)?);
        let display = softbuffer::Context::new(el.owned_display_handle())?;
        let surface = softbuffer::Surface::new(&display, window.clone())?;
        let mut input = egui_winit::State::new(
            ctx.clone(),
            ViewportId::ROOT,
            el,
            Some(window.scale_factor() as f32),
            window.theme(),
            None,
        );
        input.init_accesskit(el, &window, proxy);
        let painter = Renderer::new(ColorFieldOrder::Bgra);
        let frame = Desktop::new(ctx, options);
        window.set_visible(true);
        Ok(Self {
            surface,
            input,
            frame,
            painter,
            pending_textures: egui::TexturesDelta::default(),
            window,
        })
    }

    fn draw(&mut self, ctx: &Context, mut close: bool) -> Result<bool, Box<dyn Error>> {
        let size = self.window.inner_size();
        // Continue draining the coordinator even when the OS hides the
        // surface. A close request must still run the normal exit dialog.
        let mut input = self.input.take_egui_input(&self.window);
        let vp = input.viewports.entry(ViewportId::ROOT).or_default();
        egui_winit::update_viewport_info(vp, ctx, &self.window, true);
        let hidden = vp.minimized == Some(true) || size.width == 0 || size.height == 0;
        if hidden {
            input.screen_rect = Some(ctx.content_rect());
        }
        if close {
            input
                .viewports
                .entry(ViewportId::ROOT)
                .or_default()
                .events
                .push(egui::ViewportEvent::Close);
        }
        let mut out = ctx.run(input, |ctx| self.frame.frame(ctx));
        self.input
            .handle_platform_output(&self.window, std::mem::take(&mut out.platform_output));
        if let Some(root) = out.viewport_output.get(&ViewportId::ROOT) {
            for command in &root.commands {
                match command {
                    ViewportCommand::Close => close = true,
                    ViewportCommand::CancelClose => {
                        close = false;
                        if hidden {
                            self.window.set_minimized(false);
                        }
                    }
                    ViewportCommand::RequestUserAttention(kind) => {
                        use winit::window::UserAttentionType;
                        self.window.request_user_attention(match kind {
                            egui::UserAttentionType::Reset => None,
                            egui::UserAttentionType::Critical => Some(UserAttentionType::Critical),
                            egui::UserAttentionType::Informational => {
                                Some(UserAttentionType::Informational)
                            }
                        });
                    }
                    _ => {}
                }
            }
        }
        self.pending_textures
            .append(std::mem::take(&mut out.textures_delta));
        if hidden {
            return Ok(close);
        }
        out.textures_delta = std::mem::take(&mut self.pending_textures);
        let w = NonZeroU32::new(size.width).unwrap();
        let h = NonZeroU32::new(size.height).unwrap();
        let scene = Scene::prepare(ctx, out, self.frame.app.fast_plot());
        self.surface.resize(w, h)?;
        let mut data = self.surface.buffer_mut()?;
        self.painter.paint(
            bytemuck::cast_slice_mut(&mut data),
            w.get() as usize,
            h.get() as usize,
            scene,
        );
        self.window.pre_present_notify();
        data.present()?;
        Ok(close)
    }
}

enum Wake {
    Paint(Instant),
    Accessibility(accesskit_winit::Event),
}
impl From<accesskit_winit::Event> for Wake {
    fn from(event: accesskit_winit::Event) -> Self {
        Self::Accessibility(event)
    }
}

struct Host<'a> {
    proxy: EventLoopProxy<Wake>,
    ctx: Context,
    options: &'a Options,
    app: Option<Native>,
    due: Option<Instant>,
    close: bool,
    error: Option<Box<dyn Error>>,
}

impl Host<'_> {
    fn schedule(&mut self, at: Instant) {
        self.due = Some(self.due.map_or(at, |previous| previous.min(at)));
    }
}

impl ApplicationHandler<Wake> for Host<'_> {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.app.is_none() {
            match Native::open(el, self.proxy.clone(), &self.ctx, self.options) {
                Ok(native) => self.app = Some(native),
                Err(error) => {
                    self.error = Some(error);
                    el.exit();
                    return;
                }
            }
        }
        self.schedule(Instant::now());
    }

    fn user_event(&mut self, _el: &ActiveEventLoop, event: Wake) {
        use accesskit_winit::WindowEvent as Access;
        match event {
            Wake::Paint(deadline) => self.schedule(deadline),
            Wake::Accessibility(event) => {
                let Some(app) = &mut self.app else { return };
                if event.window_id != app.window.id() {
                    return;
                }
                match event.window_event {
                    Access::InitialTreeRequested => self.ctx.enable_accesskit(),
                    Access::ActionRequested(action) => {
                        app.input.on_accesskit_action_request(action)
                    }
                    Access::AccessibilityDeactivated => self.ctx.disable_accesskit(),
                }
                self.schedule(Instant::now());
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(app) = self.app.as_mut() else {
            return;
        };
        if matches!(event, WindowEvent::Destroyed) {
            el.exit();
            return;
        }
        if matches!(event, WindowEvent::CloseRequested) {
            self.close = true;
        }
        let response = app.input.on_window_event(&app.window, &event);
        if self.close
            || response.repaint
            || matches!(
                event,
                WindowEvent::RedrawRequested
                    | WindowEvent::Resized(_)
                    | WindowEvent::Occluded(false)
            )
        {
            self.schedule(Instant::now());
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if el.exiting() {
            return;
        }
        // Explicitly paint the first frame and worker wakes, even in sessions
        // where the window manager does not deliver an initial WM_PAINT.
        if let Some(app) = self.app.as_mut()
            && self.due.is_some_and(|at| at <= Instant::now())
        {
            self.due = None;
            match app.draw(&self.ctx, std::mem::take(&mut self.close)) {
                Ok(true) => el.exit(),
                Ok(false) => {}
                Err(e) => {
                    self.error = Some(e);
                    el.exit();
                }
            }
        }
        el.set_control_flow(self.due.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn exiting(&mut self, _el: &ActiveEventLoop) {
        if let Some(mut app) = self.app.take() {
            app.frame.app.finish();
        }
    }
}

pub(super) fn run(options: &Options) -> Result<(), Box<dyn Error>> {
    let event_loop = EventLoop::<Wake>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    let ctx = Context::default();
    ctx.set_request_repaint_callback(move |info| {
        if let Some(time) = Instant::now().checked_add(info.delay) {
            let _ = proxy.send_event(Wake::Paint(time));
        }
    });
    let mut app = Host {
        proxy: event_loop.create_proxy(),
        ctx,
        options,
        app: None,
        due: None,
        close: false,
        error: None,
    };
    event_loop.run_app(&mut app)?;
    if let Some(error) = app.error {
        return Err(error);
    }
    Ok(())
}
