use std::{env, process::Command};

fn main() {
    for path in [
        "scripts/migrate-gpui.mjs",
        "src-gpui/src",
        "src/utils/translations.ts",
        "src/utils/theme.ts",
        "src/styles",
        "src/hooks/useSystemFonts.ts",
        "public/fonts",
        "public/icons",
        "src/components/layout/TitleBar.svelte",
        "node_modules/@lucide/svelte/package.json",
        "src/components/views/SettingsView.svelte",
        "src/components/views/settings",
    ] {
        println!("cargo:rerun-if-changed=../{path}");
    }
    let status = Command::new("node")
        .args(["../scripts/migrate-gpui.mjs", "--out"])
        .arg(env::var_os("OUT_DIR").unwrap())
        .status()
        .expect("Не удалось запустить Node.js");
    assert!(status.success(), "Ошибка генерации ресурсов GPUI");
}
