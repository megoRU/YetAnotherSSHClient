use super::*;
use crate::tests::fixtures::FAKE_TOKEN;

#[test]
fn старый_профиль_сохраняет_настройку_автозапуска() {
    let profile: Profile = serde_json::from_value(json!({
        "enabled": true, "tunnel_id": "", "api_key": "",
    }))
    .expect("старый формат настроек");

    assert!(profile.auto_start);
    let saved = serde_json::to_value(profile).expect("новый формат настроек");
    assert_eq!(saved.get("auto_start").and_then(Value::as_bool), Some(true));
    assert!(saved.get("enabled").is_none());
}

#[test]
fn нормализация_канала_и_диагностика_без_исходных_данных() {
    assert_eq!(canonical_channel(Some(" MAIN ")).as_deref(), Some("main"));
    assert_eq!(
        canonical_channel(Some("HARPOON")).as_deref(),
        Some("harpoon")
    );
    assert_eq!(canonical_channel(None).as_deref(), Some("main"));
    assert!(canonical_channel(Some("main/harpoon")).is_none());
    assert_eq!(diagnostic_label("harpoon"), "harpoon");
    assert!(diagnostic_label(FAKE_TOKEN).starts_with("unknown#"));
    assert!(!diagnostic_label(FAKE_TOKEN).contains(FAKE_TOKEN));
}

#[test]
fn передаются_только_однозначные_заголовки_mcp() {
    let mut headers = Headers::from([
        ("Mcp-Method".to_owned(), vec!["tools/list".to_owned()]),
        ("Authorization".to_owned(), vec![FAKE_TOKEN.to_owned()]),
        (
            "Origin".to_owned(),
            vec!["https://example.invalid".to_owned()],
        ),
    ]);
    let forwarded = tunnel_headers(Some(&headers)).expect("заголовки MCP");
    assert_eq!(forwarded.len(), 1);
    assert_eq!(forwarded.get("mcp-method").unwrap(), "tools/list");

    headers.insert("mcp-method".to_owned(), vec!["tools/call".to_owned()]);
    assert!(tunnel_headers(Some(&headers)).is_err());
}
