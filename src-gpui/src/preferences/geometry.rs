use super::*;
use config::WindowDisplay;

pub(crate) const MIN_SIZE: Size<Pixels> = size(px(780.), px(520.));

#[derive(Clone, Copy)]
pub(super) struct Screen {
    id: DisplayId,
    saved: Option<WindowDisplay>,
    work: Bounds<Pixels>,
}

impl Screen {
    fn new(display: &dyn PlatformDisplay) -> Self {
        let origin = display.bounds().origin;
        let work = display.visible_bounds();
        Self {
            id: display.id(),
            saved: display.uuid().ok().map(|uuid| WindowDisplay {
                uuid: *uuid.as_bytes(),
                x: origin.x.into(),
                y: origin.y.into(),
                width: work.size.width.into(),
                height: work.size.height.into(),
            }),
            work,
        }
    }
}

pub(super) fn capture(w: &Window, cx: &App, cached: &mut Option<Screen>) -> Option<Geometry> {
    if w.is_fullscreen() {
        return None;
    }
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::{
            Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow},
            UI::WindowsAndMessaging::IsIconic,
        };
        let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(w).ok()?.as_raw()
        else {
            return None;
        };
        let hwnd = handle.hwnd.get() as _;
        // HWND принадлежит живому окну. При разных DPI логические координаты
        // мониторов могут пересекаться, а событие смены экрана GPUI запаздывает.
        if unsafe { IsIconic(hwnd) } != 0 || w.bounds().origin.y * w.scale_factor() < px(-30000.) {
            return None;
        }
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let id = DisplayId::new(monitor as u64);
        // Не перечисляем все мониторы на каждом WM_MOVE при перетаскивании.
        if cached.is_none_or(|s| s.id != id) {
            *cached = cx.find_display(id).map(|d| Screen::new(d.as_ref()));
        }
    }
    #[cfg(not(windows))]
    {
        *cached = w.display(cx).map(|d| Screen::new(d.as_ref()));
    }
    let state = w.window_bounds();
    let b = state.get_bounds();
    if b.size.width < MIN_SIZE.width || b.size.height < MIN_SIZE.height {
        return None;
    }
    Some(Geometry {
        x: b.origin.x.into(),
        y: b.origin.y.into(),
        width: b.size.width.into(),
        height: b.size.height.into(),
        maximized: matches!(state, WindowBounds::Maximized(_)),
        display: cached.and_then(|s| s.saved),
    })
}

// Старые профили Tauri хранят физические пиксели.
fn legacy(config: &AppConfig, _cx: &App) -> Geometry {
    #[cfg(windows)]
    let (scale, display) = {
        use windows_sys::Win32::{
            Foundation::RECT,
            Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect},
            UI::HiDpi::{GetDpiForMonitor, GetDpiForSystem, MDT_EFFECTIVE_DPI},
        };
        let rect = RECT {
            left: config.x,
            top: config.y,
            right: config.x.saturating_add_unsigned(config.width),
            bottom: config.y.saturating_add_unsigned(config.height),
        };
        let monitor = unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) };
        let (mut x, mut y) = (0, 0);
        if !monitor.is_null()
            && unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) } == 0
            && x > 0
        {
            let display = _cx.find_display(DisplayId::new(monitor as u64));
            (
                x as f32 / 96.,
                display.and_then(|d| Screen::new(d.as_ref()).saved),
            )
        } else {
            (unsafe { GetDpiForSystem() }.max(96) as f32 / 96., None)
        }
    };
    #[cfg(not(windows))]
    let (scale, display) = (1., None);
    Geometry {
        x: config.x as f32 / scale,
        y: config.y as f32 / scale,
        width: config.width as f32 / scale,
        height: config.height as f32 / scale,
        maximized: config.maximized,
        display,
    }
}

pub(super) fn bounds(
    saved: Option<Geometry>,
    config: Option<&AppConfig>,
    cx: &App,
) -> (WindowBounds, Option<DisplayId>) {
    #[cfg(all(debug_assertions, feature = "hot-reload"))]
    let saved = saved.or_else(|| {
        let bytes = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/target/hmr-window.json"
        ))
        .ok()?;
        serde_json::from_slice::<Geometry>(&bytes)
            .ok()
            .filter(|g| px(g.width) >= MIN_SIZE.width && px(g.height) >= MIN_SIZE.height)
    });
    let saved = saved.or_else(|| {
        let config = config?;
        paths::config_path()?.is_file().then(|| legacy(config, cx))
    });
    let screens: Vec<_> = cx
        .displays()
        .iter()
        .map(|d| Screen::new(d.as_ref()))
        .collect();
    let primary = cx.primary_display().map(|d| Screen::new(d.as_ref()));
    restore(saved, &screens, primary)
}

fn restore(
    saved: Option<Geometry>,
    screens: &[Screen],
    primary: Option<Screen>,
) -> (WindowBounds, Option<DisplayId>) {
    let mut bounds = saved.map_or_else(
        || Bounds::new(point(px(0.), px(0.)), size(px(1120.), px(760.))),
        |g| {
            Bounds::new(
                point(px(g.x), px(g.y)),
                size(px(g.width), px(g.height)).max(&MIN_SIZE),
            )
        },
    );
    let previous = saved.and_then(|g| g.display);
    let selected = match previous {
        Some(old) => {
            let found = screens
                .iter()
                .find(|s| s.saved.is_some_and(|d| d.uuid == old.uuid));
            if let Some(new) = found.and_then(|s| s.saved) {
                bounds.origin += point(px(new.x - old.x), px(new.y - old.y));
            }
            found.copied()
        }
        None if saved.is_some() => {
            // До появления UUID выбираем монитор с наибольшей видимой частью окна.
            screens
                .iter()
                .filter(|s| s.work.intersects(&bounds))
                .max_by_key(|s| {
                    let overlap = s.work.intersect(&bounds).size;
                    (overlap.width.as_f32() * overlap.height.as_f32()).round() as u64
                })
                .copied()
        }
        None => None,
    };
    let screen = selected.or(primary).or_else(|| screens.first().copied());
    if let Some(screen) = screen {
        let work = screen.work;
        // Если рабочая область не уменьшилась, сохраняем и окно на двух экранах.
        if selected.is_none() || previous.is_none_or(|d| px(d.width) > work.size.width) {
            bounds.size.width = bounds.size.width.min(work.size.width);
        }
        if selected.is_none() || previous.is_none_or(|d| px(d.height) > work.size.height) {
            bounds.size.height = bounds.size.height.min(work.size.height);
        }
        if selected.is_none() || !work.intersects(&bounds) {
            bounds.origin = work.center() - (bounds.size / 2.).into();
        } else {
            // Оставляем доступной часть заголовка вместе с областью перетаскивания.
            // Сначала вычитаем размеры, чтобы округление на дробном DPI
            // не поменяло местами границы clamp при нулевом запасе.
            let grip = px(220.).min(bounds.size.width).min(work.size.width);
            let title = shell::TITLE_BAR_HEIGHT.min(bounds.size.height);
            let visible = px(28.).min(title).min(work.size.height);
            bounds.origin.x = bounds.origin.x.clamp(
                work.left() - (bounds.size.width - grip),
                work.left() + (work.size.width - grip),
            );
            bounds.origin.y = bounds.origin.y.clamp(
                work.top() - (title - visible),
                work.top() + (work.size.height - visible),
            );
        }
    }
    let state = if saved.is_some_and(|g| g.maximized) {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    (state, screen.map(|s| s.id))
}

#[cfg(test)]
mod tests {
    use super::{Geometry, Screen, WindowDisplay, restore, shell};
    use gpui::{Bounds, DisplayId, WindowBounds, point, px, size};

    fn screen(id: u8, x: f32, width: f32) -> Screen {
        Screen {
            id: DisplayId::new(id.into()),
            saved: Some(WindowDisplay {
                uuid: [id; 16],
                x,
                y: 0.,
                width,
                height: 1000.,
            }),
            work: Bounds::new(point(px(x), px(0.)), size(px(width), px(1000.))),
        }
    }

    fn window(x: f32, screen: Screen) -> Geometry {
        Geometry {
            x,
            y: 80.,
            width: 900.,
            height: 700.,
            maximized: false,
            display: screen.saved,
        }
    }

    #[test]
    fn fractional_dpi_with_full_work_width() {
        let screen = screen(2, 1920. / 1.5, 2560. / 1.5);
        let mut g = window(1280., screen);
        g.width = 2560. / 1.5;
        let (state, _) = restore(Some(g), &[screen], Some(screen));
        assert_eq!(state.get_bounds().origin.x, screen.work.left());
        assert_eq!(state.get_bounds().size.width, screen.work.size.width);
    }

    #[test]
    fn prefers_uuid_when_logical_screens_overlap_and_tracks_new_origin() {
        let primary = screen(1, 0., 1920.);
        let secondary = screen(2, 1280., 1600.);
        let mut g = window(1320., secondary);
        g.maximized = true;
        for target in [secondary, screen(2, -1600., 1600.)] {
            let (state, id) = restore(Some(g), &[primary, target], Some(primary));
            assert_eq!(id, Some(target.id));
            assert!(matches!(state, WindowBounds::Maximized(_)));
            assert_eq!(state.get_bounds().left(), target.work.left() + px(40.));
            assert_eq!(state.get_bounds().size, size(px(900.), px(700.)));
        }
    }

    #[test]
    fn missing_monitor_centers_on_primary_and_reduces_oversized_window() {
        let primary = screen(1, 0., 1280.);
        let mut g = window(100., screen(2, 0., 1920.));
        g.width = 1600.;
        let (state, id) = restore(Some(g), &[primary], Some(primary));
        assert_eq!(id, Some(primary.id));
        assert_eq!(state.get_bounds().center(), primary.work.center());
        assert_eq!(state.get_bounds().size, size(px(1280.), px(700.)));
    }

    #[test]
    fn preserves_visible_titlebar_even_if_center_is_off_screen() {
        let primary = screen(1, 0., 1920.);
        for x in [-600., 1620.] {
            let mut g = window(x, primary);
            g.y = -4.;
            for display in [primary.saved, None] {
                g.display = display;
                let (state, _) = restore(Some(g), &[primary], Some(primary));
                assert_eq!(state.get_bounds().origin, point(px(x), px(-4.)));
            }
        }
    }

    #[test]
    fn keeps_spanning_window_and_brings_hidden_titlebar_back() {
        let primary = screen(1, 0., 1920.);
        let mut g = window(40., primary);
        g.width = 2300.;
        g.y = -300.;
        let (state, _) = restore(Some(g), &[primary, screen(2, 1920., 1600.)], Some(primary));
        let bounds = state.get_bounds();
        assert_eq!(bounds.size.width, px(2300.));
        assert!(bounds.top() + shell::TITLE_BAR_HEIGHT >= px(28.));
    }
}
