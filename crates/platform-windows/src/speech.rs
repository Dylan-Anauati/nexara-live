//! Text to speech with the voices installed in Windows. It only makes the
//! sound: no audio device is opened here.

use windows::Media::SpeechSynthesis::SpeechSynthesizer;
use windows::Storage::Streams::DataReader;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

/// A voice: its id and "Microsoft Sabina (es-MX)".
pub fn voices() -> Vec<(String, String)> {
    let list = || -> windows::core::Result<Vec<(String, String)>> {
        SpeechSynthesizer::AllVoices()?
            .into_iter()
            .map(|voice| {
                let name = format!("{} ({})", voice.DisplayName()?, voice.Language()?);
                Ok((voice.Id()?.to_string(), name))
            })
            .collect()
    };
    list().unwrap_or_else(|e| {
        log::warn!("Could not list the voices: {e}");
        Vec::new()
    })
}

/// `text` read aloud, as a WAV file. `voice`: the id of one of [`voices`]; if it
/// is not there, the system's. `rate`: 1 is normal. It blocks while it works.
pub fn synthesize(text: &str, voice: &str, rate: f64) -> Result<Vec<u8>, String> {
    let run = || -> windows::core::Result<Vec<u8>> {
        // SAFETY: plain COM initialization; a thread already set up keeps its mode.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let synthesizer = SpeechSynthesizer::new()?;
        if let Some(found) = SpeechSynthesizer::AllVoices()?
            .into_iter()
            .find(|v| v.Id().is_ok_and(|id| id == voice))
        {
            synthesizer.SetVoice(&found)?;
        }
        synthesizer.Options()?.SetSpeakingRate(rate.clamp(0.5, 3.0))?;
        let stream = synthesizer.SynthesizeTextToStreamAsync(&text.into())?.join()?;
        let size = u32::try_from(stream.Size()?).unwrap_or(0);
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
        let loaded = reader.LoadAsync(size)?.join()?;
        let mut wav = vec![0u8; loaded as usize];
        reader.ReadBytes(&mut wav)?;
        Ok(wav)
    };
    // A thread of its own: waiting is not allowed in some of the caller's.
    std::thread::scope(|scope| scope.spawn(run).join())
        .map_err(|_| "the voice failed".to_string())?
        .map_err(|e| e.message())
}
