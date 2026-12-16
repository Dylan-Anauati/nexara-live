//! Short sounds on the default output.

use windows::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_SYNC};
use windows::core::PCWSTR;

/// Plays a WAV file held in memory and returns when it ends. Call it from a
/// thread of its own.
pub fn play_wav(wav: &[u8]) {
    // SAFETY: with SND_MEMORY the pointer is the file itself, and SND_SYNC
    // keeps the call from returning while the system still reads it.
    let played = unsafe { PlaySoundW(PCWSTR(wav.as_ptr().cast()), None, SND_MEMORY | SND_SYNC | SND_NODEFAULT) };
    if !played.as_bool() {
        log::warn!("The alert sound could not be played");
    }
}
