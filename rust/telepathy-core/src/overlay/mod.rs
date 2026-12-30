#[cfg(windows)]
extern crate windows as other_windows;
/// flutter_rust_bridge:ignore
#[cfg(any(windows, test))]
mod color;
/// flutter_rust_bridge:ignore
mod error;
/// flutter_rust_bridge:ignore
#[cfg(windows)]
mod windows;

#[cfg(windows)]
use std::mem;
use std::sync::atomic::Ordering::Relaxed;
#[cfg(windows)]
use std::time::Duration;

#[cfg(windows)]
use crate::engine::spawn_task;
#[cfg(windows)]
use kanal::Sender;
use lazy_static::lazy_static;
#[cfg(windows)]
use other_windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
#[cfg(windows)]
use other_windows::Win32::Graphics::Gdi::{
    GetMonitorInfoA, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
#[cfg(windows)]
use other_windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MoveWindow, SW_HIDE, SW_SHOW, SendMessageA, ShowWindow,
    TranslateMessage, WM_CLOSE,
};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize};
use std::sync::{Arc, Mutex, PoisonError};
#[cfg(windows)]
use tokio::select;
use tokio::sync::Notify;
#[cfg(windows)]
use tokio::time::{MissedTickBehavior, interval};
#[cfg(windows)]
use tracing::error;

lazy_static! {
    pub(crate) static ref LATENCY: Arc<AtomicUsize> = Default::default();
    pub(crate) static ref LOSS: Arc<AtomicUsize> = Default::default();
    pub(crate) static ref CONNECTED: Arc<AtomicBool> = Default::default();
    static ref FONT_HEIGHT: Arc<AtomicI32> = Default::default();
    static ref BACKGROUND_COLOR: Arc<AtomicU32> = Default::default();
    static ref FONT_COLOR: Arc<AtomicU32> = Default::default();
}

#[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(opaque))]
#[derive(Clone, Default)]
pub struct Overlay {
    /// the HWND of the overlay window
    #[cfg(windows)]
    _window: Arc<AtomicUsize>,

    enabled: Arc<AtomicBool>,

    /// Held by `disable`, and by `enable` once its window has opened, so that each sees what
    /// the other did to both `enabled` and the window.
    switching: Arc<Mutex<()>>,

    visible: Arc<AtomicBool>,

    x: Arc<AtomicI32>,

    y: Arc<AtomicI32>,

    /// the overlay window's width in pixels
    width: Arc<AtomicI32>,

    /// the overlay window's height in pixels
    height: Arc<AtomicI32>,

    window_changed: Arc<Notify>,

    redraw_overlay: Arc<Notify>,
}

impl Overlay {
    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    pub async fn new(
        enabled: bool,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        font_height: i32,
        background_color: u32,
        font_color: u32,
    ) -> Overlay {
        FONT_HEIGHT.store(font_height, Relaxed);
        BACKGROUND_COLOR.store(background_color, Relaxed);
        FONT_COLOR.store(font_color, Relaxed);

        let (rx, tx) = kanal::bounded_async(1);

        if enabled {
            let sync_rx = rx.to_sync();
            Self::start_overlay(sync_rx, width, height, x, y);
        } else {
            // set the _window to 0 if the overlay is disabled
            drop(rx);
        }

        let this = Self {
            _window: Arc::new(AtomicUsize::new(tx.recv().await.unwrap_or(0))),
            enabled: Arc::new(AtomicBool::new(enabled)),
            switching: Default::default(),
            visible: Default::default(),
            x: Arc::new(AtomicI32::new(x)),
            y: Arc::new(AtomicI32::new(y)),
            width: Arc::new(AtomicI32::new(width)),
            height: Arc::new(AtomicI32::new(height)),
            window_changed: Arc::new(Default::default()),
            redraw_overlay: Arc::new(Default::default()),
        };

        let other_this = this.clone();
        spawn_task(async move {
            other_this.controller().await;
        });

        this
    }

    /// non-windows platforms don't have an overlay
    #[cfg(not(windows))]
    #[allow(clippy::too_many_arguments)]
    pub async fn new(
        _enabled: bool,
        _x: i32,
        _y: i32,
        _width: i32,
        _height: i32,
        _font_height: i32,
        _background_color: u32,
        _font_color: u32,
    ) -> Overlay {
        Self {
            enabled: Arc::new(Default::default()),
            switching: Default::default(),
            visible: Arc::new(Default::default()),
            x: Arc::new(Default::default()),
            y: Arc::new(Default::default()),
            width: Arc::new(Default::default()),
            height: Arc::new(Default::default()),
            window_changed: Arc::new(Default::default()),
            redraw_overlay: Arc::new(Default::default()),
        }
    }

    #[cfg(windows)]
    fn start_overlay(rx: Sender<usize>, width: i32, height: i32, x: i32, y: i32) {
        std::thread::spawn(move || unsafe {
            match windows::build_window(width, height, x, y) {
                Ok(hwnd) => {
                    if rx.send(hwnd.0 as usize).is_ok() {
                        let mut msg = mem::zeroed();

                        while GetMessageW(&mut msg, None, 0, 0).into() {
                            _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    } else {
                        error!("Failed to send window handle");
                    }
                }
                Err(error) => {
                    error!("Failed to create overlay window: {}", error);
                }
            }
        });
    }

    #[cfg(windows)]
    async fn controller(&self) {
        // redraw the window every second if visible & enabled
        let mut redraw = interval(Duration::from_secs(1));
        let mut ratelimit = interval(Duration::from_millis(10));
        // Made up for, the ticks missed in a pause would switch off the limit and queue up
        // redraws ahead of a move.
        for interval in [&mut redraw, &mut ratelimit] {
            interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        }

        loop {
            let changed = select! {
                _ = self.window_changed.notified() => true,
                _ = self.redraw_overlay.notified() => false,
                _ = redraw.tick() => false,
            };

            if !self.enabled.load(Relaxed) || !self.visible.load(Relaxed) {
                continue;
            }

            if changed {
                self._move_overlay();
            } else {
                self.redraw();
            }

            ratelimit.tick().await;
        }
    }

    pub fn show(&self) {
        let visible = self.visible.swap(true, Relaxed);

        if visible || !self.enabled.load(Relaxed) {
            return;
        }

        self._show();
        self.redraw_overlay.notify_one();
        self.window_changed.notify_one();
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(ignore))]
    #[cfg(windows)]
    fn _show(&self) {
        let hwnd = HWND(self._window.load(Relaxed) as *mut _);

        unsafe {
            _ = ShowWindow(hwnd, SW_SHOW);
        }
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(ignore))]
    #[cfg(not(windows))]
    fn _show(&self) {}

    pub fn hide(&self) {
        let visible = self.visible.swap(false, Relaxed);

        if !visible || !self.enabled.load(Relaxed) {
            return;
        }

        self._hide();
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(ignore))]
    #[cfg(windows)]
    fn _hide(&self) {
        let hwnd = HWND(self._window.load(Relaxed) as *mut _);

        unsafe {
            _ = ShowWindow(hwnd, SW_HIDE);
        }
    }

    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(ignore))]
    #[cfg(not(windows))]
    fn _hide(&self) {}

    pub fn move_overlay(&self, x: i32, y: i32, width: i32, height: i32) {
        let old_x = self.x.swap(x, Relaxed);
        let old_y = self.y.swap(y, Relaxed);
        let old_width = self.width.swap(width, Relaxed);
        let old_height = self.height.swap(height, Relaxed);

        if old_width != width || old_x != x || old_y != y || old_height != height {
            self.window_changed.notify_one();
        }
    }

    #[cfg(windows)]
    fn _move_overlay(&self) {
        let hwnd = HWND(self._window.load(Relaxed) as *mut _);

        unsafe {
            _ = MoveWindow(
                hwnd,
                self.x.load(Relaxed),
                self.y.load(Relaxed),
                self.width.load(Relaxed),
                self.height.load(Relaxed),
                true,
            );
        }
    }

    pub fn set_font_height(&self, height: i32) {
        let old_height = FONT_HEIGHT.swap(height, Relaxed);

        if old_height != height {
            self.redraw_overlay.notify_one();
        }
    }

    pub fn set_background_color(&self, background_color: u32) {
        let old_color = BACKGROUND_COLOR.swap(background_color, Relaxed);

        if old_color != background_color {
            self.redraw_overlay.notify_one();
        }
    }

    pub fn set_font_color(&self, font_color: u32) {
        let old_color = FONT_COLOR.swap(font_color, Relaxed);

        if old_color != font_color {
            self.redraw_overlay.notify_one();
        }
    }

    #[cfg(windows)]
    fn redraw(&self) {
        let hwnd = HWND(self._window.load(Relaxed) as *mut _);

        unsafe {
            _ = InvalidateRect(Some(hwnd), None, true);
        }
    }

    pub async fn enable(&self) {
        let enabled = self.enabled.swap(true, Relaxed);

        if !enabled {
            self._enable().await;
            // A call that began while the overlay was disabled has asked to show it.
            if self.visible.load(Relaxed) {
                self._show();
                self.redraw_overlay.notify_one();
            }
        }
    }

    #[cfg(windows)]
    async fn _enable(&self) {
        let (rx, tx) = kanal::bounded_async(1);
        let sync_rx = rx.to_sync();

        Self::start_overlay(
            sync_rx,
            self.width.load(Relaxed),
            self.height.load(Relaxed),
            self.x.load(Relaxed),
            self.y.load(Relaxed),
        );

        let window = tx.recv().await.unwrap_or(0);
        let _switching = self
            .switching
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // While it opened, `disable` had no window to close, and another `enable` can have
        // opened one since.
        if self.enabled.load(Relaxed) && self._window.load(Relaxed) == 0 {
            self._window.store(window, Relaxed);
        } else {
            Self::close(window);
        }
    }

    #[cfg(not(windows))]
    async fn _enable(&self) {}

    pub fn disable(&self) {
        let _switching = self
            .switching
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let disabled = self.enabled.swap(false, Relaxed);

        if !disabled {
            return;
        }

        self._disable();
        self.visible.store(false, Relaxed);
    }

    #[cfg(windows)]
    fn _disable(&self) {
        Self::close(self._window.swap(0, Relaxed));
    }

    #[cfg(windows)]
    fn close(window: usize) {
        unsafe {
            SendMessageA(HWND(window as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    #[cfg(not(windows))]
    fn _disable(&self) {}

    /// access the screen resolution for overlay positioning in the front end
    #[cfg(windows)]
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn screen_resolution(&self) -> (i32, i32) {
        let hwnd = HWND(self._window.load(Relaxed) as *mut _);

        unsafe {
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);

            let mut monitor_info: MONITORINFO = mem::zeroed::<MONITORINFO>();
            monitor_info.cbSize = mem::size_of::<MONITORINFO>() as u32;

            _ = GetMonitorInfoA(monitor, &mut monitor_info);

            let width = monitor_info.rcMonitor.right - monitor_info.rcMonitor.left;
            let height = monitor_info.rcMonitor.bottom - monitor_info.rcMonitor.top;

            (width, height)
        }
    }

    /// non-windows platforms don't have an overlay
    #[cfg(not(windows))]
    #[cfg_attr(feature = "flutter", flutter_rust_bridge::frb(sync))]
    pub fn screen_resolution(&self) -> (i32, i32) {
        (0, 0)
    }
}

#[cfg(test)]
mod tests;
