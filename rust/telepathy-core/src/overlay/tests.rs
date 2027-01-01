use super::*;
use futures_util::FutureExt;

/// Takes the pending requests to move and to redraw the window.
fn requests(overlay: &Overlay) -> (bool, bool) {
    (
        overlay.window_changed.notified().now_or_never().is_some(),
        overlay.redraw_overlay.notified().now_or_never().is_some(),
    )
}

/// The core shows the overlay when a call starts, and the user can enable it later.
#[tokio::test]
async fn enabling_the_overlay_during_a_call_draws_it() {
    let overlay = Overlay::default();
    overlay.show();
    assert_eq!(requests(&overlay), (false, false), "it is disabled");

    overlay.enable().await;

    assert_eq!(requests(&overlay), (false, true));
    overlay.hide();
    overlay.disable();
    overlay.enable().await;
    assert_eq!(requests(&overlay), (false, false), "no call is running");
}

#[tokio::test]
async fn only_a_change_of_an_enabled_overlay_asks_for_the_window() {
    let overlay = Overlay::default();
    overlay.enable().await;
    overlay.show();
    assert_eq!(requests(&overlay), (true, true));
    overlay.show();
    assert_eq!(requests(&overlay), (false, false), "it is shown already");
    overlay.hide();
    overlay.show();
    assert_eq!(requests(&overlay), (true, true), "the next call shows it");

    // The user disables it during the call and enables it after the call.
    overlay.disable();
    overlay.hide();
    overlay.enable().await;
    assert_eq!(requests(&overlay), (false, false));
    overlay.show();
    assert_eq!(requests(&overlay), (true, true));
    overlay.enable().await;
    assert_eq!(requests(&overlay), (false, false), "it is enabled already");
}

#[tokio::test]
async fn a_disabled_overlay_forgets_that_it_was_shown() {
    let overlay = Overlay::default();
    overlay.enable().await;
    overlay.disable();
    overlay.show();
    assert_eq!(requests(&overlay), (false, false), "it has no window");
    overlay.hide();
    overlay.enable().await;
    overlay.show();
    requests(&overlay);

    overlay.disable();
    overlay.show();
    assert_eq!(requests(&overlay), (false, false));

    overlay.disable();
    overlay.hide();
    overlay.enable().await;
    overlay.show();
    requests(&overlay);
    overlay.disable();
    overlay.enable().await;
    assert_eq!(requests(&overlay), (false, false));
}

/// The app opens the overlay with the stored settings on every platform.
#[cfg(not(windows))]
#[tokio::test]
async fn a_platform_without_an_overlay_starts_with_it_disabled() {
    let overlay = Overlay::new(true, 10, 20, 600, 38, 36, 0x8000_0000, 0xFFFF_FFFF).await;

    overlay.show();
    assert_eq!(requests(&overlay), (false, false), "it has no window");
    overlay.move_overlay(0, 0, 0, 0);
    assert_eq!(requests(&overlay), (false, false), "it has no place yet");
    overlay.move_overlay(10, 20, 600, 38);
    assert_eq!(requests(&overlay), (true, false));
    overlay.enable().await;
    assert_eq!(requests(&overlay), (false, true));
}

#[cfg(not(windows))]
#[test]
fn a_platform_without_an_overlay_has_no_screen_to_place_it_on() {
    assert_eq!(Overlay::default().screen_resolution(), (0, 0));
}

#[tokio::test]
async fn moving_asks_for_a_move_only_when_something_changed() {
    let overlay = Overlay::default();
    for (x, y, width, height) in [
        (40, 0, 0, 0),
        (40, -20, 0, 0),
        (40, -20, 600, 0),
        (40, -20, 600, 38),
    ] {
        overlay.move_overlay(x, y, width, height);
        assert_eq!(requests(&overlay), (true, false));
        overlay.move_overlay(x, y, width, height);
        assert_eq!(requests(&overlay), (false, false));
    }
}

#[tokio::test]
async fn a_new_style_asks_for_a_redraw_and_the_same_style_does_not() {
    let overlay = Overlay::default();
    let styles: [fn(&Overlay); 3] = [
        |overlay| overlay.set_font_height(41),
        |overlay| overlay.set_background_color(0x8011_2233),
        |overlay| overlay.set_font_color(0xFFAA_BBCC),
    ];
    for set_style in styles {
        set_style(&overlay);
        assert_eq!(requests(&overlay), (false, true));
        set_style(&overlay);
        assert_eq!(requests(&overlay), (false, false));
    }
}

#[cfg(windows)]
#[tokio::test]
async fn the_window_of_an_overlay_enabled_during_a_call_is_visible() {
    use other_windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;
    let overlay = Overlay::new(false, 10, 10, 600, 38, 36, 0x8000_0000, 0xFFFF_FFFF).await;
    let is_visible = || {
        let window = HWND(overlay._window.load(Relaxed) as *mut _);
        unsafe { IsWindowVisible(window) }.as_bool()
    };
    overlay.show();

    overlay.enable().await;

    assert!(is_visible());
    overlay.hide();
    assert!(!is_visible());
    overlay.disable();
}

/// The windows this process has open for overlays.
#[cfg(windows)]
fn open_windows() -> Vec<usize> {
    use other_windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId};
    use other_windows::core::w;
    let mut windows = Vec::new();
    let mut last = None;
    while let Ok(window) = unsafe { FindWindowExW(None, last, w!("telepathy_overlay"), None) } {
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
        if process == std::process::id() {
            windows.push(window.0 as usize);
        }
        last = Some(window);
    }
    windows
}

/// Opening a window takes a while, and `disable` has nothing to close until it is open.
#[cfg(windows)]
#[tokio::test]
async fn switching_the_overlay_while_its_window_opens_leaves_no_second_window() {
    let overlay = Overlay::new(false, 10, 10, 600, 38, 36, 0x8000_0000, 0xFFFF_FFFF).await;
    for round in 0..10 {
        let mut opening = std::pin::pin!(overlay.enable());
        assert!(futures_util::poll!(&mut opening).is_pending());
        overlay.disable();
        opening.await;
        assert_eq!(open_windows(), [0; 0], "disabled in round {round}");

        let mut opening = std::pin::pin!(overlay.enable());
        assert!(futures_util::poll!(&mut opening).is_pending());
        overlay.disable();
        tokio::join!(opening, overlay.enable());
        assert_eq!(
            open_windows(),
            [overlay._window.load(Relaxed)],
            "enabled again in round {round}"
        );
        overlay.disable();
        assert_eq!(open_windows(), [0; 0], "closed in round {round}");
    }
}

/// Time stands still while the moves are made, as if they came all at once.
#[cfg(windows)]
#[tokio::test(start_paused = true)]
async fn moves_that_come_at_once_after_a_pause_are_merged() {
    use other_windows::Win32::Foundation::RECT;
    use other_windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
    let overlay = Overlay::new(true, 0, 10, 600, 38, 36, 0x8000_0000, 0xFFFF_FFFF).await;
    let window = HWND(overlay._window.load(Relaxed) as *mut _);
    let left = || {
        let mut place = RECT::default();
        unsafe { GetWindowRect(window, &mut place) }.unwrap();
        place.left
    };
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(5)).await;
    overlay.show();

    for x in 1..=50 {
        overlay.move_overlay(x, 10, 600, 38);
        for _ in 0..4 {
            tokio::task::yield_now().await;
        }
    }

    assert!(left() < 10, "{} moves were made at once", left());
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(left(), 50, "the last move counts");
    overlay.disable();
}

/// The latency and the loss change without anything asking for a redraw.
#[cfg(windows)]
#[tokio::test]
async fn a_visible_overlay_is_painted_again_and_again() {
    use other_windows::Win32::Foundation::LRESULT;
    use other_windows::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, GWLP_WNDPROC, GetWindowLongPtrW, SetWindowLongPtrW, WM_PAINT, WNDPROC,
    };
    static PAINTS: AtomicUsize = AtomicUsize::new(0);
    static PROCEDURE: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "system" fn count_paints(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == WM_PAINT {
            PAINTS.fetch_add(1, Relaxed);
        }
        // SAFETY: the number is the window's own procedure.
        unsafe {
            let procedure = mem::transmute::<usize, WNDPROC>(PROCEDURE.load(Relaxed));
            CallWindowProcW(procedure, window, message, wparam, lparam)
        }
    }
    let overlay = Overlay::new(true, 10, 10, 600, 38, 36, 0x8000_0000, 0xFFFF_FFFF).await;
    let window = HWND(overlay._window.load(Relaxed) as *mut _);
    unsafe {
        PROCEDURE.store(GetWindowLongPtrW(window, GWLP_WNDPROC) as usize, Relaxed);
        SetWindowLongPtrW(window, GWLP_WNDPROC, count_paints as *const () as isize);
    }

    overlay.show();

    tokio::time::timeout(Duration::from_secs(20), async {
        while PAINTS.load(Relaxed) < 5 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the overlay is painted once a second");
    overlay.disable();
}

#[cfg(windows)]
#[tokio::test]
async fn the_window_moves_with_the_overlay_and_closes_when_it_is_disabled() {
    use other_windows::Win32::Foundation::RECT;
    use other_windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, GetWindowRect, IsWindow, SM_CXSCREEN, SM_CYSCREEN,
    };
    let overlay = Overlay::new(true, 10, 10, 600, 38, 36, 0x8000_0000, 0xFFFF_FFFF).await;
    let window = HWND(overlay._window.load(Relaxed) as *mut _);
    let screen = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    assert_eq!(overlay.screen_resolution(), screen);
    overlay.show();

    overlay.move_overlay(30, 50, 500, 60);

    let mut place = RECT::default();
    tokio::time::timeout(Duration::from_secs(5), async {
        while (place.left, place.top, place.right, place.bottom) != (30, 50, 530, 110) {
            tokio::time::sleep(Duration::from_millis(10)).await;
            unsafe { GetWindowRect(window, &mut place) }.unwrap();
        }
    })
    .await
    .expect("the window moves");
    overlay.disable();
    assert!(!unsafe { IsWindow(Some(window)) }.as_bool());
    assert_eq!(
        overlay._window.load(Relaxed),
        0,
        "Windows can give the handle to a window of another program"
    );
    overlay.enable().await;
    let reopened = HWND(overlay._window.load(Relaxed) as *mut _);
    assert!(unsafe { IsWindow(Some(reopened)) }.as_bool());
    overlay.disable();
}
