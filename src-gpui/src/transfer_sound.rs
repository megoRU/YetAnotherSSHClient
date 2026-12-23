const SUCCESS_WAV: &[u8] = include_bytes!("../../public/sound/success.wav");

pub(crate) fn play_success(volume: f32) {
    if !volume.is_finite() || volume <= 0. {
        return;
    }

    // The bundled sound has a 44-byte WAV header and signed 16-bit PCM samples.
    let mut wav = SUCCESS_WAV.to_vec();
    let volume = volume.min(1.);
    for sample in wav[44..].as_chunks_mut::<2>().0 {
        let value = i16::from_le_bytes(*sample);
        *sample = ((f32::from(value) * volume).round() as i16).to_le_bytes();
    }
    if !play(&wav) {
        yassh_gpui::logger::warn("Transfers", "Could not play the transfer success sound");
    }
}

#[cfg(windows)]
fn play(wav: &[u8]) -> bool {
    use windows_sys::Win32::Media::Audio::{PlaySoundA, SND_MEMORY, SND_NODEFAULT, SND_SYNC};

    // Synchronous playback keeps the in-memory WAV alive until WinMM is done.
    unsafe {
        PlaySoundA(
            wav.as_ptr(),
            std::ptr::null_mut(),
            SND_MEMORY | SND_NODEFAULT | SND_SYNC,
        ) != 0
    }
}

#[cfg(not(windows))]
fn play(wav: &[u8]) -> bool {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    let Ok(mut file) = tempfile::Builder::new().suffix(".wav").tempfile() else {
        return false;
    };
    if file.write_all(wav).is_err() {
        return false;
    }
    let players: &[&str] = if cfg!(target_os = "macos") {
        &["/usr/bin/afplay"]
    } else {
        &["pw-play", "paplay", "aplay"]
    };
    players.iter().any(|player| {
        Command::new(player)
            .arg(file.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    })
}
