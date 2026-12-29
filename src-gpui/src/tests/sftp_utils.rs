use super::*;

#[test]
fn имя_удалённой_записи_не_выходит_из_папки() {
    for name in ["", ".", "..", "a/b", "/foo", "../bar", "a\0b"] {
        assert!(!valid_remote_filename(name));
    }
    for name in [".env", "папка с пробелами", "a..b", "foo:bar"] {
        assert!(valid_remote_filename(name));
    }
    assert!(validate_local_filename("foo:bar").is_err());
}

#[cfg(windows)]
#[test]
fn запрещённые_имена_windows_отклоняются_перед_скачиванием() {
    for name in [
        "NUL.txt",
        "aux",
        "com1",
        "LPT².log",
        "x.",
        "x ",
        "x?y",
        "x\ny",
    ] {
        assert!(validate_local_filename(name).is_err(), "{name:?}");
    }
    for name in ["config", "COM10", "пример.txt", ".env"] {
        assert!(validate_local_filename(name).is_ok(), "{name:?}");
    }
}

#[test]
fn нормализует_пути() {
    assert_eq!(normalize_remote_path("//a//b/"), "/a/b");
    assert_eq!(normalize_remote_path("/"), "/");
    assert_eq!(normalize_remote_path("/a/"), "/a");
    assert_eq!(normalize_remote_path("a/b"), "a/b");
}

#[test]
fn строит_временный_путь() {
    assert_eq!(temp_remote_path("/srv/data/file.txt", "t1"), "/srv/data/.file.txt.uploading-t1");
    assert_eq!(temp_remote_path("/file.txt", "t2"), "/.file.txt.uploading-t2");
    assert_eq!(temp_remote_path("/", "t3"), "/.uploading-t3");
    assert_eq!(temp_remote_path("file.txt", "t4"), ".file.txt.uploading-t4");
    assert_eq!(temp_remote_path("папка//файл", "t5"), "папка/.файл.uploading-t5");
}

#[test]
fn экранирует_кавычки() {
    assert_eq!(escape_remote_path("/tmp/a'b"), "'/tmp/a'\\''b'");
}

#[test]
fn извлекает_расширение() {
    assert_eq!(normalized_extension("Main.RS"), ".rs");
    assert_eq!(normalized_extension("noext"), "");
}

/// Нормализация используется перед каждой операцией с путём, поэтому
/// она обязана быть идемпотентной и не терять содержимое.
#[test]
fn нормализация_идемпотентна() {
    for path in ["//a//b/", "/", "/a/", "a/b", "", "///", "/путь/файл.txt/"] {
        let once = normalize_remote_path(path);
        assert_eq!(normalize_remote_path(&once), once, "путь {path:?} не устоялся");
    }
    assert_eq!(normalize_remote_path(""), "/");
    assert_eq!(normalize_remote_path("///"), "/");
    // Кириллица и пробелы в именах не трогаются.
    assert_eq!(normalize_remote_path("/мой путь/файл.txt"), "/мой путь/файл.txt");
}

/// Временный путь обязан быть уникальным на каждый transferId, иначе
/// параллельные загрузки одного файла конфликтуют.
#[test]
fn временный_путь_уникален_для_каждой_передачи() {
    let first = temp_remote_path("/srv/data/file.txt", "t1");
    let second = temp_remote_path("/srv/data/file.txt", "t2");
    assert_ne!(first, second);
    assert_eq!(first, temp_remote_path("//srv//data//file.txt", "t1"), "нормализация влияет на имя");
    // Скрытый файл лежит рядом с оригиналом, а не в корне.
    assert!(first.starts_with("/srv/data/."));
    assert!(first.ends_with(".uploading-t1"));
}

#[test]
fn распознаёт_отсутствие_файла() {
    let status = |status_code, message: &str| Error::Status(russh_sftp::protocol::Status {
        id: 1,
        status_code,
        error_message: message.to_owned(),
        language_tag: String::new(),
    });
    assert!(is_no_such_file(&status(StatusCode::NoSuchFile, "")));
    assert!(!is_no_such_file(&status(StatusCode::PermissionDenied, "code: 20")));
    assert!(!is_no_such_file(&status(StatusCode::Failure, "No such file")));
    assert!(!is_no_such_file(&Error::IO("ENOENT".into())));
}

#[test]
fn не_подменяет_невалидные_байты_имени() {
    assert_eq!(remote_utf8("файл".into()).unwrap(), "файл");
    assert!(remote_utf8(vec![0xff].into()).is_err());
}

/// Тип файла определяется по битам `st_mode`, а не по младшим девяти.
#[test]
fn тип_файла_определяется_по_битам() {
    let of = |mode| russh_sftp::client::fs::Metadata { permissions: Some(mode), ..Default::default() };
    let without = russh_sftp::client::fs::Metadata::default();

    assert!(is_dir(&of(0o040_755)));
    assert!(!is_dir(&of(0o100_644)));
    assert!(!is_dir(&of(0o755)), "права без битов типа не делают файл каталогом");
    assert!(!is_dir(&without), "без прав тип неизвестен");

    assert!(is_symlink(&of(0o120_777)));
    assert!(!is_symlink(&of(0o100_644)));
    assert!(!is_symlink(&without));
    // Симлинк не считается каталогом даже если права выглядят как `drwx`.
    assert!(!is_dir(&of(0o120_777)));
}

/// Экранирование обязано закрывать путь от инъекции в удалённую команду.
#[test]
fn экранирование_закрывает_инъекцию() {
    // Классическая инъекция через закрытие кавычки и `;`.
    let escaped = escape_remote_path("/tmp/a'; rm -rf /; echo '");
    assert!(escaped.starts_with('\'') && escaped.ends_with('\''));
    // Внутри одинарных кавычек одинарная кавычка экранируется парой.
    assert_eq!(escaped.matches('\'').count() % 2, 0, "нечётное число кавычек: {escaped}");
    assert!(escaped.contains("'\\''"), "кавычка должна быть экранирована");
    assert_eq!(escape_remote_path("/tmp/plain"), "'/tmp/plain'");
}

/// Расширение нужно для выбора распаковщика; файлы без расширения и
/// «скрытые» файлы (`.bashrc`) не должны давать мусорного расширения.
#[test]
fn расширение_для_скрытых_файлов_пустое() {
    assert_eq!(normalized_extension(".bashrc"), "");
    assert_eq!(normalized_extension("archive.TAR.GZ"), ".gz");
    assert_eq!(normalized_extension("путь/к/файлу.Zip"), ".zip");
}

#[test]
fn обычные_файлы_не_считаются_исполняемыми() {
    assert!(!is_executable_file("notes.txt"));
    assert!(!is_executable_file("nginx.conf"));
    assert!(!is_executable_file(".bashrc"));
    assert!(!is_executable_file("README"));
}

#[cfg(windows)]
#[test]
fn исполняемые_файлы_windows_не_уходят_системному_обработчику() {
    assert!(is_executable_file("setup.EXE"));
    assert!(is_executable_file("deploy.cmd"));
    assert!(is_executable_file("shortcut.lnk"));
    // Windows отбрасывает хвостовые точки и пробелы при создании файла.
    assert!(is_executable_file("run.bat."));
    assert!(is_executable_file("run.bat .."));
    // Имя из одного расширения Windows тоже запустит.
    assert!(is_executable_file(".bat"));
}
