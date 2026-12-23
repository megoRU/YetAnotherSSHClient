use serde::Deserialize;
use std::collections::HashMap;

pub struct Palette {
    pub name: String,
    pub background: u32,
    pub surface: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub hover: u32,
    pub border: u32,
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
use std::borrow::Cow;

pub struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let bytes: &'static [u8] = include!(concat!(env!("OUT_DIR"), "/assets.rs"));
        Ok(Some(Cow::Borrowed(bytes)))
    }
    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit_assets::AllAssets.list(path)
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
pub fn os_icon(os: &str, size: f32) -> Img {
    let os = os.to_lowercase();
    let name = [
        "ubuntu", "debian", "centos", "fedora", "alma", "rocky", "arch", "alpine",
    ]
    .into_iter()
    .find(|name| os.contains(name))
    .unwrap_or("default");
    img(SharedString::from(format!("app/os/{name}.svg")))
        .size(px(size))
        .flex_none()
        .object_fit(ObjectFit::Contain)
}
