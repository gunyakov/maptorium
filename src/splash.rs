//! The logo in a small window while the server starts, so a start from the menu
//! is seen. It closes once the server listens (the tray icon stays) or on a click.
//!
//! The window lives on its own thread; dropping [`Splash`] closes it. Without a
//! screen it is skipped with a warning: the server starts all the same.
//! The picture is `assets/splash.png`, a screenshot of `assets/splash.html` at
//! twice its size.

use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Icon, Window, WindowAttributes, WindowId, WindowLevel};

const PICTURE: &[u8] = include_bytes!("../assets/splash.png");
const WIDTH: u32 = 480;
const HEIGHT: u32 = 300;
/// A quick start still shows the window long enough to be noticed.
const AT_LEAST: Duration = Duration::from_millis(1500);
const FRAME: Duration = Duration::from_millis(33);

/// The running bar under the text, in the picture's logical pixels.
const BAR_TOP: u32 = 268;
const BAR_HEIGHT: u32 = 4;
const BAR_LEFT: u32 = 60;
const BAR_WIDTH: u32 = WIDTH - 2 * BAR_LEFT;
const BAR_RUNNER: u32 = 110;
const BAR_PERIOD: Duration = Duration::from_millis(1400);
const TRACK: u32 = 0xDF_E9_E2;
const RUNNER: u32 = 0x4C_AF_50;

/// Closes the window when dropped.
pub struct Splash {
    proxy: EventLoopProxy<()>,
}

impl Drop for Splash {
    fn drop(&mut self) {
        let _ = self.proxy.send_event(());
    }
}

pub fn show() -> Option<Splash> {
    let (handed, proxy) = mpsc::channel();
    let started = std::thread::Builder::new()
        .name("splash".into())
        .spawn(move || run(handed));
    if let Err(e) = started {
        log::warn!("no splash: {e}");
        return None;
    }
    match proxy.recv() {
        Ok(Ok(proxy)) => Some(Splash { proxy }),
        Ok(Err(e)) => {
            log::warn!("no splash: {e}");
            None
        }
        Err(_) => None,
    }
}

type Handed = mpsc::Sender<Result<EventLoopProxy<()>, String>>;

fn run(handed: Handed) {
    let event_loop = match event_loop() {
        Ok(event_loop) => event_loop,
        Err(e) => return drop(handed.send(Err(e))),
    };
    let _ = handed.send(Ok(event_loop.create_proxy()));
    let mut app = App {
        shown_at: Instant::now(),
        closing: false,
        view: None,
    };
    if let Err(e) = event_loop.run_app(&mut app) {
        log::warn!("splash: {e}");
    }
}

/// The main thread belongs to the tray, so this loop runs on another.
fn event_loop() -> Result<EventLoop<()>, String> {
    let mut builder = EventLoop::with_user_event();
    #[cfg(windows)]
    winit::platform::windows::EventLoopBuilderExtWindows::with_any_thread(&mut builder, true);
    #[cfg(target_os = "linux")]
    winit::platform::x11::EventLoopBuilderExtX11::with_any_thread(&mut builder, true);
    builder.build().map_err(|e| e.to_string())
}

struct App {
    shown_at: Instant,
    closing: bool,
    view: Option<View>,
}

struct View {
    window: Rc<Window>,
    surface: softbuffer::Surface<Rc<Window>, Rc<Window>>,
    /// The picture scaled to the window, 0RGB; made again when the size changes.
    picture: Picture,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.view.is_none() {
            match open(event_loop) {
                Ok(view) => self.view = Some(view),
                Err(e) => {
                    log::warn!("no splash: {e}");
                    event_loop.exit();
                }
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, (): ()) {
        self.closing = true;
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested | WindowEvent::MouseInput { .. } => event_loop.exit(),
            WindowEvent::RedrawRequested => {
                if let Some(view) = &mut self.view
                    && let Err(e) = view.draw(self.shown_at.elapsed())
                {
                    log::warn!("splash: {e}");
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.closing && self.shown_at.elapsed() >= AT_LEAST {
            return event_loop.exit();
        }
        if let Some(view) = &self.view {
            view.window.request_redraw();
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + FRAME));
    }
}

fn open(event_loop: &ActiveEventLoop) -> Result<View, String> {
    let mut attributes = WindowAttributes::default()
        .with_title("Maptorium")
        .with_inner_size(LogicalSize::new(WIDTH, HEIGHT))
        .with_resizable(false)
        .with_decorations(false)
        .with_window_level(WindowLevel::AlwaysOnTop)
        .with_window_icon(
            Icon::from_rgba(
                crate::tray::ICON_RGBA.to_vec(),
                crate::tray::ICON_SIZE,
                crate::tray::ICON_SIZE,
            )
            .ok(),
        );
    // Wayland places windows itself; elsewhere the middle of the main screen.
    if let Some(screen) = event_loop
        .primary_monitor()
        .or_else(|| event_loop.available_monitors().next())
    {
        let size: PhysicalSize<u32> =
            LogicalSize::new(WIDTH, HEIGHT).to_physical(screen.scale_factor());
        let corner = screen.position();
        attributes = attributes.with_position(PhysicalPosition::new(
            corner.x + (screen.size().width as i32 - size.width as i32) / 2,
            corner.y + (screen.size().height as i32 - size.height as i32) / 2,
        ));
    }
    let window = Rc::new(
        event_loop
            .create_window(attributes)
            .map_err(|e| e.to_string())?,
    );
    let context = softbuffer::Context::new(window.clone()).map_err(|e| e.to_string())?;
    let surface = softbuffer::Surface::new(&context, window.clone()).map_err(|e| e.to_string())?;
    Ok(View {
        window,
        surface,
        picture: Picture::default(),
    })
}

impl View {
    fn draw(&mut self, shown_for: Duration) -> Result<(), String> {
        let size = self.window.inner_size();
        let (Some(width), Some(height)) =
            (NonZeroU32::new(size.width), NonZeroU32::new(size.height))
        else {
            return Ok(());
        };
        if (self.picture.width, self.picture.height) != (size.width, size.height) {
            self.picture = Picture::scaled(size.width, size.height)?;
        }
        self.surface
            .resize(width, height)
            .map_err(|e| e.to_string())?;
        let mut buffer = self.surface.buffer_mut().map_err(|e| e.to_string())?;
        buffer.copy_from_slice(&self.picture.pixels);
        draw_bar(&mut buffer, size.width, size.height, shown_for);
        buffer.present().map_err(|e| e.to_string())
    }
}

#[derive(Default)]
struct Picture {
    width: u32,
    height: u32,
    pixels: Vec<u32>,
}

impl Picture {
    fn scaled(width: u32, height: u32) -> Result<Self, String> {
        let picture = image::load_from_memory(PICTURE)
            .map_err(|e| e.to_string())?
            .to_rgb8();
        let picture = image::imageops::resize(
            &picture,
            width,
            height,
            image::imageops::FilterType::Triangle,
        );
        let pixels = picture
            .pixels()
            .map(|p| u32::from_be_bytes([0, p[0], p[1], p[2]]))
            .collect();
        Ok(Self {
            width,
            height,
            pixels,
        })
    }
}

/// A track with a runner sliding along it, so the window is seen to be alive.
fn draw_bar(pixels: &mut [u32], width: u32, height: u32, shown_for: Duration) {
    let scale = |logical: u32, physical: u32, whole: u32| logical * physical / whole;
    let x = |logical| scale(logical, width, WIDTH);
    let y = |logical| scale(logical, height, HEIGHT);
    let phase = (shown_for.as_millis() % BAR_PERIOD.as_millis()) as u32;
    // The runner's front goes from the track's start to past its end.
    let front = phase * (BAR_WIDTH + BAR_RUNNER) / BAR_PERIOD.as_millis() as u32;
    let runner = x(BAR_LEFT + front.saturating_sub(BAR_RUNNER))..x(BAR_LEFT + front.min(BAR_WIDTH));
    for row in y(BAR_TOP)..y(BAR_TOP + BAR_HEIGHT) {
        for column in x(BAR_LEFT)..x(BAR_LEFT + BAR_WIDTH) {
            pixels[(row * width + column) as usize] = if runner.contains(&column) {
                RUNNER
            } else {
                TRACK
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_fits_the_window_at_any_scale() {
        for (width, height) in [(WIDTH, HEIGHT), (2 * WIDTH, 2 * HEIGHT), (720, 450)] {
            let picture = Picture::scaled(width, height).unwrap();
            assert_eq!(picture.pixels.len(), (width * height) as usize);
        }
    }

    #[test]
    fn the_runner_moves_along_the_track() {
        let runner_at = |ms| {
            let mut pixels = vec![0; (WIDTH * HEIGHT) as usize];
            draw_bar(&mut pixels, WIDTH, HEIGHT, Duration::from_millis(ms));
            let row = &pixels[(BAR_TOP * WIDTH) as usize..][..WIDTH as usize];
            let track = row.iter().filter(|&&p| p == TRACK).count() as u32;
            let first = row.iter().position(|&p| p == RUNNER).map(|i| i as u32);
            (track, first)
        };
        assert_eq!(runner_at(0), (BAR_WIDTH, None));
        let (track, early) = runner_at(200);
        assert!(track < BAR_WIDTH);
        assert_eq!(early, Some(BAR_LEFT));
        let (_, later) = runner_at(1000);
        assert!(later.unwrap() > BAR_LEFT);
        assert_eq!(runner_at(BAR_PERIOD.as_millis() as u64), runner_at(0));
    }
}
