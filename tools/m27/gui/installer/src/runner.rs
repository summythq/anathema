//! One frame of the installer, whatever shows it: collect the input, run the UI, draw, and tell the debug port.
//! The console, the desktop window, the headless mode and the tests all go through here.

use crate::app::App;
use crate::backend::Backend;
use crate::debug::DebugShared;
use crate::render::Canvas;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Lets backend threads (and the debug port) wake the loop that draws.
pub struct Wake {
    flag: Mutex<bool>,
    cv: Condvar,
    /// an eventfd the console loop polls together with its input devices; -1 when there is none
    fd: AtomicI32,
}

impl Wake {
    pub fn new() -> Arc<Wake> {
        Arc::new(Wake { flag: Mutex::new(false), cv: Condvar::new(), fd: AtomicI32::new(-1) })
    }
    pub fn notify(&self) {
        *self.flag.lock().unwrap() = true;
        self.cv.notify_all();
        let fd = self.fd.load(Ordering::Relaxed);
        if fd >= 0 {
            let one = 1u64.to_ne_bytes();
            unsafe { libc::write(fd, one.as_ptr().cast(), 8) };
        }
    }
    /// Sleeps until woken or `timeout` has passed.
    pub fn wait(&self, timeout: Duration) {
        let mut f = self.flag.lock().unwrap();
        if !*f {
            f = self.cv.wait_timeout(f, timeout).unwrap().0;
        }
        *f = false;
    }
    pub fn set_fd(&self, fd: i32) {
        self.fd.store(fd, Ordering::Relaxed);
    }
    /// Was it woken since the last look? Clears it.
    pub fn take(&self) -> bool {
        std::mem::take(&mut *self.flag.lock().unwrap())
    }
}

pub struct FrameOut {
    /// draw again after this long at the latest, even if nothing happens
    pub repaint_after: Duration,
    #[allow(dead_code)]
    pub cursor: egui::CursorIcon,
}

fn words(shape: &egui::Shape, into: &mut Vec<String>) {
    match shape {
        egui::Shape::Text(t) => into.push(t.galley.text().to_string()),
        egui::Shape::Vec(v) => v.iter().for_each(|s| words(s, into)),
        _ => {}
    }
}

pub struct Runner {
    pub app: App,
    pub ctx: egui::Context,
    pub canvas: Canvas,
    pub ppp: f32,
    pub debug: Option<Arc<DebugShared>>,
    start: Instant,
    /// added to the clock: the screenshot maker jumps ahead so animations are at rest in every picture
    pub time_skip: f64,
    pub frames: u64,
    /// every line of text the last frame drew: tests read a page's words, not only its controls
    pub painted: Vec<String>,
}

impl Runner {
    pub fn new(backend: Backend, width: usize, height: usize) -> Runner {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx);
        Runner { app: App::new(backend), ctx, canvas: Canvas::new(width, height), ppp: crate::theme::scale_for(width as u32, height as u32), debug: None, start: Instant::now(), time_skip: 0.0, frames: 0, painted: Vec::new() }
    }

    pub fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64() + self.time_skip
    }

    pub fn frame(&mut self, mut events: Vec<egui::Event>, modifiers: egui::Modifiers) -> FrameOut {
        if let Some(d) = &self.debug {
            events.extend(d.take_input(self.ppp));
        }
        let size = egui::vec2(self.canvas.width as f32 / self.ppp, self.canvas.height as f32 / self.ppp);
        let mut vp = egui::ViewportInfo::default();
        vp.native_pixels_per_point = Some(self.ppp);
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            time: Some(self.now()),
            focused: true,
            modifiers,
            events,
            viewports: std::iter::once((egui::ViewportId::ROOT, vp)).collect(),
            ..Default::default()
        };
        self.app.filter_input(&mut raw);
        let app = &mut self.app;
        let out = self.canvas.frame(&self.ctx, raw, |ctx| app.ui(ctx));
        self.frames += 1;
        self.painted.clear();
        for s in &out.shapes {
            words(&s.shape, &mut self.painted);
        }
        let repaint_after = out.viewport_output.get(&egui::ViewportId::ROOT).map(|v| v.repaint_delay).unwrap_or(Duration::from_secs(1));
        if let Some(d) = &self.debug {
            d.after_frame(&self.app, &self.canvas, self.ppp);
        }
        FrameOut { repaint_after, cursor: out.platform_output.cursor_icon }
    }
}
