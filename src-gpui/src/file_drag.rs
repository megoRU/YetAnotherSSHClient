use super::*;
use std::{path::Path, sync::Arc};

const MAX_ROWS: usize = 8;
const ICON_SIDE: Pixels = px(20.);

pub fn install(window: &mut Window, owner: WeakEntity<Client>) {
    window.set_external_file_drag_preview(move |paths, window, cx| {
        let side = window.pixel_snap(ICON_SIDE);
        let pixels = (f32::from(side) * window.scale_factor()).round().max(1.) as u32;
        cx.new(|cx| FileDragPreview::new(paths, owner.clone(), pixels, cx))
            .into()
    });
}

struct PreviewItem {
    name: SharedString,
    directory: bool,
    icon: Option<Arc<RenderImage>>,
}

struct FileDragPreview {
    owner: WeakEntity<Client>,
    items: Vec<PreviewItem>,
    remaining: usize,
    _metadata: Task<()>,
}

impl FileDragPreview {
    fn new(
        paths: &ExternalPaths,
        owner: WeakEntity<Client>,
        icon_pixels: u32,
        cx: &mut Context<Self>,
    ) -> Self {
        let visible = paths.paths().iter().take(MAX_ROWS);
        let items = visible
            .clone()
            .map(|path| PreviewItem {
                name: path
                    .file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned()
                    .into(),
                directory: false,
                icon: None,
            })
            .collect();
        let paths_to_read: Vec<_> = visible.cloned().collect();
        let metadata = cx.background_spawn(async move {
            paths_to_read
                .iter()
                .map(|path| (path.is_dir(), system_icon(path, icon_pixels)))
                .collect::<Vec<_>>()
        });
        let task = cx.spawn(async move |preview, cx| {
            let metadata = metadata.await;
            let _ = preview.update(cx, |preview, cx| {
                for (item, (directory, icon)) in preview.items.iter_mut().zip(metadata) {
                    item.directory = directory;
                    item.icon = icon;
                }
                cx.notify();
            });
        });
        Self {
            owner,
            items,
            remaining: paths.paths().len().saturating_sub(MAX_ROWS),
            _metadata: task,
        }
    }
}

impl Render for FileDragPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(owner) = self.owner.upgrade() else {
            return div();
        };
        let client = owner.read(cx);
        let palette = client.ui.palette();
        let enabled = client.accepts_external_file_drop();
        let side = window.pixel_snap(ICON_SIDE);
        column()
            .w(px(280.))
            .px(px(8.))
            .py(px(5.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(if enabled { palette.accent } else { 0xef4444 }))
            .bg(rgb(palette.background))
            .text_color(rgb(palette.text))
            .font_family(client.config.ui_font_name.clone())
            .text_size(px(client.font()))
            .shadow_lg()
            .children(self.items.iter().enumerate().map(|(index, item)| {
                row()
                    .h(px(27.))
                    .gap(px(8.))
                    .child(
                        div()
                            .relative()
                            .size(side)
                            .flex_none()
                            .child(match &item.icon {
                                Some(image) => img(image.clone()).size(side).into_any_element(),
                                None if item.directory => icon("folder", 20.)
                                    .text_color(rgb(0xf59e0b))
                                    .into_any_element(),
                                None => icon("file", 20.).into_any_element(),
                            })
                            .when(index == 0 && !enabled, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .right(px(-5.))
                                        .bottom(px(-3.))
                                        .rounded_full()
                                        .bg(rgb(palette.background))
                                        .child(icon("ban", 12.).text_color(rgb(0xef4444))),
                                )
                            }),
                    )
                    .child(div().min_w_0().flex_1().truncate().child(item.name.clone()))
            }))
            .when(self.remaining > 0, |d| {
                d.child(
                    div()
                        .h(px(22.))
                        .text_color(rgb(palette.muted))
                        .child(format!("+{}", self.remaining)),
                )
            })
    }
}

#[cfg(not(windows))]
fn system_icon(_: &Path, _: u32) -> Option<Arc<RenderImage>> {
    None
}

#[cfg(windows)]
fn system_icon(path: &Path, pixels_per_side: u32) -> Option<Arc<RenderImage>> {
    use std::{mem::size_of, os::windows::ffi::OsStrExt, ptr, slice};
    use windows_sys::Win32::{
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject,
        },
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::{
            Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW},
            WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx},
        },
    };

    const SIDE: i32 = 32;
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut info = SHFILEINFOW::default();
    unsafe {
        let initialized = CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) >= 0;
        let found = SHGetFileInfoW(
            path.as_ptr(),
            0,
            &mut info,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if initialized {
            CoUninitialize();
        }
        if found == 0 || info.hIcon.is_null() {
            return None;
        }

        let mut bitmap_info = BITMAPINFO::default();
        bitmap_info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bitmap_info.bmiHeader.biWidth = SIDE;
        bitmap_info.bmiHeader.biHeight = -SIDE;
        bitmap_info.bmiHeader.biPlanes = 1;
        bitmap_info.bmiHeader.biBitCount = 32;
        bitmap_info.bmiHeader.biCompression = BI_RGB;

        let dc = CreateCompatibleDC(ptr::null_mut());
        if dc.is_null() {
            DestroyIcon(info.hIcon);
            return None;
        }
        let mut bits = ptr::null_mut();
        let bitmap = CreateDIBSection(
            dc,
            &bitmap_info,
            DIB_RGB_COLORS,
            &mut bits,
            ptr::null_mut(),
            0,
        );
        let pixels = if !bitmap.is_null() && !bits.is_null() {
            let previous = SelectObject(dc, bitmap);
            let length = (SIDE * SIDE * 4) as usize;
            ptr::write_bytes(bits.cast::<u8>(), 0, length);
            let drawn = DrawIconEx(
                dc,
                0,
                0,
                info.hIcon,
                SIDE,
                SIDE,
                0,
                ptr::null_mut(),
                DI_NORMAL,
            );
            let pixels =
                (drawn != 0).then(|| slice::from_raw_parts(bits.cast::<u8>(), length).to_vec());
            SelectObject(dc, previous);
            pixels
        } else {
            None
        };
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        DeleteDC(dc);
        DestroyIcon(info.hIcon);
        let image = image::RgbaImage::from_raw(SIDE as u32, SIDE as u32, pixels?)?;
        let image = if pixels_per_side == SIDE as u32 {
            image
        } else {
            image::imageops::resize(
                &image,
                pixels_per_side,
                pixels_per_side,
                image::imageops::FilterType::Lanczos3,
            )
        };
        Some(Arc::new(RenderImage::new([image::Frame::new(image)])))
    }
}
