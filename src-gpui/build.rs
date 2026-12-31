use std::{env, fs, path::PathBuf};

fn files(dir: &str, extension: &str) -> Vec<String> {
    println!("cargo:rerun-if-changed={dir}");
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|f| f.ends_with(extension))
        .collect();
    names.sort();
    names
}

fn main() {
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut assets = String::from("match path {\n");
    for (dir, prefix, extension) in [
        ("assets/icons", "", ".svg"),
        ("../public/icons/os", "os/", ".svg"),
        ("../public/icons", "", "32x32.png"),
        ("../public/icons", "", "48x48.png"),
        ("../public/icons", "", "128x128.png"),
    ] {
        for file in files(dir, extension) {
            assets.push_str(&format!(r#""app/{prefix}{file}" => include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/{dir}/{file}")),
"#));
        }
    }
    assets.push_str("_ => return gpui_kit_assets::AllAssets.load(path),\n}");
    fs::write(output.join("assets.rs"), assets).unwrap();
    let mut fonts = String::from("vec![\n");
    for file in files("../public/fonts", ".ttf") {
        fonts.push_str(&format!(r#"std::borrow::Cow::Borrowed(&include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../public/fonts/{file}"))[..]),
"#));
    }
    fonts.push(']');
    fs::write(output.join("fonts.rs"), fonts).unwrap();
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=icons/icon.ico");
    // The Dioxus linker embeds the Windows icon configured in Dioxus.toml in HMR builds.
    if cfg!(feature = "hot-reload") && std::env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some() {
        return;
    }
    let version = concat!(
        "YASSH_VERSION=",
        env!("CARGO_PKG_VERSION_MAJOR"),
        ",",
        env!("CARGO_PKG_VERSION_MINOR"),
        ",",
        env!("CARGO_PKG_VERSION_PATCH"),
        ",0"
    );
    let version_text = concat!("YASSH_VERSION_TEXT=\"", env!("CARGO_PKG_VERSION"), "\"");
    embed_resource::compile_for("app.rc", ["yassh-client"], [version, version_text])
        .manifest_required()
        .expect("embed the yassh-client Windows resources");
}
