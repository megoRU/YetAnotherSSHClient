use base64::{Engine, engine::general_purpose::STANDARD};
use minisign::{PublicKey, PublicKeyBox, SecretKey, SecretKeyBox, SignatureBox};
use std::{
    env,
    fs::{self, File},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn decode(s: &str) -> Result<String> {
    Ok(String::from_utf8(STANDARD.decode(s.trim())?)?)
}

fn run() -> Result<()> {
    let mut args = env::args().skip(1);
    let command = args.next().ok_or("missing command")?;
    let version = args.next().ok_or("missing version")?;
    let public = PublicKey::from_box(PublicKeyBox::from_string(&decode(include_str!(
        "../../../src-gpui/updater.pub"
    ))?)?)?;
    let private = match command.as_str() {
        "sign" => {
            let encoded = env::var("TAURI_SIGNING_PRIVATE_KEY")?;
            let key = SecretKeyBox::from_string(&decode(&encoded)?)?;
            let password = env::var("TAURI_SIGNING_PRIVATE_KEY_PASSWORD").unwrap_or_default();
            Some(SecretKey::from_box(key, Some(password))?)
        }
        "verify" => None,
        _ => return Err("invalid command".into()),
    };
    let mut count = 0;
    for file in args {
        let name = Path::new(&file)
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("missing name")?;
        let sig_path = format!("{file}.sig");
        if let Some(key) = &private {
            let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
            let comment = format!("timestamp:{timestamp}\tfile:{name}\tversion:{version}");
            let sig = minisign::sign(
                Some(&public),
                key,
                File::open(&file)?,
                Some(&comment),
                Some("signature from YASSH release key"),
            )?;
            fs::write(&sig_path, STANDARD.encode(sig.into_string()))?;
        }
        let document = decode(&fs::read_to_string(sig_path)?)?;
        let sig = SignatureBox::from_string(&document)?;
        minisign::verify(&public, &sig, File::open(&file)?, true, false, false)?;
        if command == "verify" {
            // Exercise the readers shipped in both generations of the desktop app.
            let key = decode(include_str!("../../../src-gpui/updater.pub"))?;
            let legacy_key = legacy_verify::PublicKey::decode(&key)?;
            let legacy_sig = legacy_verify::Signature::decode(&document)?;
            let gpui_key = gpui_verify::PublicKey::decode(&key)?;
            let gpui_sig = gpui_verify::Signature::decode(&document)?;
            let mut bytes = fs::read(&file)?;
            legacy_key.verify(&bytes, &legacy_sig, true)?;
            gpui_key.verify(&bytes, &gpui_sig, false)?;
            *bytes.first_mut().ok_or("empty file")? ^= 1;
            if legacy_key.verify(&bytes, &legacy_sig, true).is_ok()
                || gpui_key.verify(&bytes, &gpui_sig, false).is_ok()
            {
                return Err("invalid signature accepted".into());
            }
        }
        let comment = sig.trusted_comment()?;
        if !comment
            .split_whitespace()
            .any(|t| t.strip_prefix("version:") == Some(&version))
            || !comment
                .split_whitespace()
                .any(|t| t.strip_prefix("file:") == Some(name))
        {
            return Err("signed name/version mismatch".into());
        }
        count += 1;
    }
    if count == 0 {
        return Err("missing packages".into());
    }
    Ok(())
}

fn main() {
    // Do not print parser errors or key material to CI logs.
    if run().is_err() {
        eprintln!("Package signing or verification failed");
        std::process::exit(1);
    }
}
