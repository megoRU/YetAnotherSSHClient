//! dx 0.7 cannot validate the layout of live Rust values. Compare declarations
//! with the base build before letting new code access existing GPUI entities.
use quote::ToTokens;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

type Sources = BTreeMap<PathBuf, String>;

pub(super) fn snapshot() -> gpui::Result<Sources> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Sources::new();
    // The SSH backend is linked via #[path] outside this crate.
    for dir in ["src", "../src-tauri/src"] {
        for entry in walkdir::WalkDir::new(root.join(dir)) {
            let path = entry?.into_path();
            if path.extension().is_some_and(|ext| ext == "rs") {
                files.insert(path.clone(), fs::read_to_string(path)?);
            }
        }
    }
    for file in ["Cargo.toml", "Cargo.lock", "build.rs", "Dioxus.toml"] {
        files.insert(root.join(file), fs::read_to_string(root.join(file))?);
    }
    Ok(files)
}

pub(super) fn check(base: &Sources, current: &Sources) -> gpui::Result<()> {
    if current.keys().ne(base.keys()) {
        return Err(io::Error::other("source file set changed").into());
    }
    for (path, old) in base {
        let new = &current[path];
        if old != new
            && (path.extension().is_none_or(|ext| ext != "rs")
                || path.components().any(|c| c.as_os_str() == "src-tauri")
                || path.ends_with("lib.rs")
                || path.ends_with("src/ssh.rs")
                || path.ends_with("src/sftp.rs")
                || path.ends_with("build.rs")
                || path.ends_with("hmr.rs")
                || path.ends_with("hmr/compatibility.rs")
                || declarations(old)? != declarations(new)?)
        {
            return Err(
                io::Error::other(format!("incompatible change in {}", path.display())).into(),
            );
        }
    }
    Ok(())
}

fn declarations(source: &str) -> syn::Result<Vec<String>> {
    fn collect(items: &[syn::Item], output: &mut Vec<String>) {
        use syn::Item;
        for item in items {
            match item {
                Item::Mod(module) => {
                    if let Some((_, items)) = &module.content {
                        collect(items, output);
                    }
                    continue;
                }
                Item::Struct(_)
                | Item::Enum(_)
                | Item::Union(_)
                | Item::Type(_)
                | Item::Static(_) => {}
                Item::Fn(f) if f.sig.ident == "main" => {}
                Item::Impl(block) if block.self_ty.to_token_stream().to_string() == "Client" => {
                    for method in &block.items {
                        if let syn::ImplItem::Fn(method) = method
                            && method.sig.ident == "new"
                        {
                            output.push(method.to_token_stream().to_string());
                        }
                    }
                    continue;
                }
                _ => continue,
            }
            output.push(item.to_token_stream().to_string());
        }
    }
    let mut result = Vec::new();
    collect(&syn::parse_file(source)?.items, &mut result);
    Ok(result)
}
