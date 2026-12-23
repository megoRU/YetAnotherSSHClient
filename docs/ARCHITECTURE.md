# Архитектура YetAnotherSSHClient

Клиент собирается из `src-gpui/Cargo.toml`. Имя программы для установщиков, ярлыков и MCP осталось `yassh-client`. Версия берётся из раздела `[package]`, основной код находится в `src-gpui/src`.

- `main.rs` создаёт окно GPUI и среду Tokio. Через `instance.rs` повторный запуск активирует открытое окно. Команда `mcp` запускает stdio-мост отдельно и не занимает блокировку интерфейса.
- `shell.rs`, `home/`, `settings/`, `remote/` и `forwarding/` отвечают за интерфейс. Терминал использует `alacritty_terminal`, локальные процессы работают через `portable-pty`.
- `lib.rs` подключает SSH, SFTP, MCP, хранилище, резервное копирование и телеметрию. `services.rs` управляет фоновыми службами.
- `ui/catalog.rs` содержит темы и структуру настроек. Словари хранятся в `ui/ru.rs`, `ui/en.rs` и `ui/sov.rs`. Скрипт `build.rs` встраивает шрифты из `public/fonts` и иконки. Во время запуска исходники интерфейса не читаются.
- `paths.rs`, `config.rs`, `secrets.rs`, `vault.rs` и `keychain.rs` сохраняют прежние пути, формат профиля и идентификаторы записей системного хранилища. `preferences.rs` накладывает настройки GPUI поверх профиля. При ошибке чтения профиля сохранение настроек блокируется.
- `updater.rs` проверяет и устанавливает пакеты. Подробности в [описании обновлений](UPDATER.md).

## Разработка

Из корня репозитория запустите `node src-gpui/dev.mjs --hmr` для разработки с Dioxus CLI или `node src-gpui/dev.mjs` для обычного запуска. Скрипт на Windows находит компилятор шейдеров из Windows SDK. Для сборки достаточно Cargo и системных инструментов целевой платформы.

```sh
cargo build --locked --manifest-path src-gpui/Cargo.toml
cargo check --locked --all-features --tests --manifest-path src-gpui/Cargo.toml
cargo build --locked --manifest-path installer/signer/Cargo.toml
```

Команда `cargo check --tests` только проверяет компиляцию. Зависимости для Linux перечислены в `installer/linux-deps.sh`.
