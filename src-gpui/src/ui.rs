use serde::Deserialize;
use std::collections::HashMap;

pub struct Palette {
    pub name: String,
    pub background: u32,
    pub surface: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    /// Заливка для белых подписей. Обычный accent используется для значков и обводки.
    pub primary: u32,
    pub hover: u32,
    pub border: u32,
}

pub const UPDATE_MINT: u32 = 0x70e2c1;

impl Palette {
    pub fn update_indicator(&self) -> u32 {
        if self.name.contains("Light") {
            0x08745e
        } else {
            UPDATE_MINT
        }
    }
}

#[derive(Clone, Copy)]
pub struct TerminalPalette {
    pub background: u32,
    pub foreground: u32,
    pub cursor: u32,
    pub selection: u32,
    pub ansi: [u32; 16],
}

pub struct Row {
    pub label: String,
    pub hint: Option<String>,
    pub field: Option<String>,
    pub shortcut: Option<String>,
}

pub struct Section {
    pub id: String,
    pub category: Option<String>,
    pub heading: String,
    pub icon: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub rows: Vec<Row>,
}

pub struct Resources {
    pub keywords: Vec<(String, u32)>,
    locales: HashMap<&'static str, HashMap<&'static str, &'static str>>,
    pub themes: Vec<Palette>,
    terminal_themes: HashMap<String, TerminalPalette>,
    pub families: Vec<String>,
    pub sections: Vec<Section>,
    selected: usize,
}

mod catalog;
type TranslationTable = &'static [(&'static str, &'static str)];
fn translations(entries: TranslationTable) -> HashMap<&'static str, &'static str> {
    entries.iter().copied().collect()
}

impl Resources {
    pub fn load() -> Self {
        catalog::load()
    }

    pub fn select(&mut self, theme: &str, light: bool) {
        let default = if light { "Light" } else { "Dark" };
        self.selected = self
            .themes
            .iter()
            .position(|p| p.name == theme)
            .or_else(|| self.themes.iter().position(|p| p.name == default))
            .unwrap_or_default();
    }

    pub fn palette(&self) -> &Palette {
        &self.themes[self.selected]
    }

    pub fn terminal_palette(&self, theme: &str) -> TerminalPalette {
        self.terminal_themes
            .get(theme)
            .copied()
            .unwrap_or(self.terminal_themes["Light"])
    }

    pub fn translate(&self, language: &str, key: &str) -> String {
        if let Some(payload) = key
            .strip_prefix("\u{1e}YASSH_I18N:")
            .and_then(|s| s.strip_suffix('\u{1f}'))
        {
            #[derive(Deserialize)]
            struct Message {
                key: String,
                params: HashMap<String, String>,
            }
            if let Ok(msg) = serde_json::from_str::<Message>(payload) {
                let mut text = self.translate(language, &msg.key);
                for (name, value) in msg.params {
                    text = text.replace(&format!("{{{name}}}"), &value);
                }
                return text;
            }
        }
        self.locales
            .get(language)
            .and_then(|l| l.get(key))
            .or_else(|| self.locales["en"].get(key))
            .copied()
            .unwrap_or(key)
            .to_owned()
    }
}

use gpui::{prelude::*, *};
use std::{borrow::Cow, sync::Arc};

pub struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let bytes: &'static [u8] = include!(concat!(env!("OUT_DIR"), "/assets.rs"));
        Ok(Some(Cow::Borrowed(bytes)))
    }
    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit_assets::AllAssets.list(path)
    }

    fn snap_svg_strokes(&self, path: &str) -> bool {
        path.ends_with(".svg")
            && (path.starts_with("icons/")
                || path.strip_prefix("app/").is_some_and(|name| !name.contains('/')))
    }
}

pub fn icon(name: &str, size: f32) -> gpui_component::Icon {
    gpui_component::Icon::default()
        .path(format!("app/{name}.svg"))
        .size(px(size))
        .flex_none()
}
pub fn row() -> Div {
    div().flex().items_center()
}
pub fn center() -> Div {
    row().justify_center().flex_none()
}
pub fn column() -> Div {
    div().flex().flex_col()
}
pub fn os_icon(os: &str, size: f32) -> impl IntoElement {
    let os = os.to_lowercase();
    let name = [
        "ubuntu", "debian", "centos", "fedora", "alma", "rocky", "arch", "alpine",
    ]
    .into_iter()
    .find(|name| os.contains(name))
    .unwrap_or("default");
    LogoView(Logo::Os(name), size)
}

pub fn title_logo() -> impl IntoElement {
    LogoView(Logo::App, 26.)
}

#[derive(Clone, Copy, Hash)]
enum Logo {
    App,
    Os(&'static str),
}

#[derive(IntoElement)]
struct LogoView(Logo, f32);

impl RenderOnce for LogoView {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        // Растр и разметка должны совпасть до пикселя. При 125% 26 px дают 32×32.
        let Self(logo, logical_size) = self;
        let side = window.pixel_snap(px(logical_size));
        let width = (f32::from(side) * window.scale_factor()).round().max(1.) as u32;
        img(move |window: &mut Window, cx: &mut App| {
            window.use_asset::<AssetLogger<Logo>>(&(logo, width), cx)
        })
        .size(side)
        .flex_none()
        .object_fit(ObjectFit::Contain)
    }
}

impl Asset for Logo {
    type Source = (Self, u32);
    type Output = Result<Arc<RenderImage>, ImageCacheError>;

    fn load(
        (logo, width): Self::Source,
        cx: &mut App,
    ) -> impl Future<Output = Self::Output> + Send + 'static {
        let renderer = cx.svg_renderer();
        let assets = cx.asset_source().clone();
        async move {
            // Если есть PNG нужного размера, выводим его без повторной фильтрации.
            let path = match logo {
                Self::App if width == 32 => "app/32x32.png".to_owned(),
                Self::App if width == 48 || width * 2 <= 48 => "app/48x48.png".to_owned(),
                Self::App => "app/128x128.png".to_owned(),
                Self::Os(name) => format!("app/os/{name}.svg"),
            };
            let invalid_asset = || ImageCacheError::Asset(path.clone().into());
            let bytes = assets.load(&path)?.ok_or_else(invalid_asset)?;
            let source = match logo {
                Self::App => Image::from_bytes(ImageFormat::Png, bytes.into_owned())
                    .to_image_data(renderer)?,
                Self::Os(_) => {
                    let svg = renderer.parse_svg(&bytes)?;
                    let side = DevicePixels((width * 2) as i32);
                    renderer.render_parsed(&svg, SvgSize::Size(size(side, side)))?
                }
            };
            let dimensions = source.size(0);
            let w = dimensions.width.0 as u32;
            let h = dimensions.height.0 as u32;
            if w == width && h == width {
                return Ok(source);
            }
            let mut pixels = source
                .as_bytes(0)
                .filter(|_| w > 0 && h > 0)
                .and_then(|data| image::RgbaImage::from_raw(w, h, data.to_vec()))
                .ok_or_else(invalid_asset)?;
            let height = ((h * width + w / 2) / w).max(1);
            // Фильтруем с учётом прозрачности, чтобы края не темнели на светлом фоне.
            for image::Rgba(pixel) in pixels.pixels_mut() {
                pixel.swap(0, 2);
                let alpha = u16::from(pixel[3]);
                for channel in &mut pixel[..3] {
                    *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
                }
            }
            let mut output = image::imageops::resize(
                &pixels,
                width,
                height,
                image::imageops::FilterType::Lanczos3,
            );
            for image::Rgba(pixel) in output.pixels_mut() {
                swap_rgba_pa_to_bgra(pixel);
            }
            Ok(Arc::new(RenderImage::new([image::Frame::new(output)])))
        }
    }
}
