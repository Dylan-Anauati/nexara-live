//! What the programs of this computer are playing, as they tell Windows for
//! the media keys: Spotify, the browsers, most players.

use std::time::Duration;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession, GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;

/// Largest cover read, in bytes.
const MAX_COVER: u64 = 16 * 1024 * 1024;

/// A program that plays something, or has it paused.
pub struct Session {
    /// The id Windows gives the program: "Spotify.exe", "Brave"…
    pub app: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// How far it is now, and how long it is; `None` if the program does not say.
    pub progress: Option<(Duration, Duration)>,
    thumbnail: Option<IRandomAccessStreamReference>,
}

/// Reads the sessions. Its calls wait for other programs: not for the thread
/// of the interface.
pub struct Reader(GlobalSystemMediaTransportControlsSessionManager);

impl Reader {
    pub fn new() -> Result<Self, String> {
        // SAFETY: plain COM initialization; a thread already set up keeps its mode.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
            .and_then(|request| request.join())
            .map(Self)
            .map_err(|e| e.message())
    }

    /// One that fails (it was just closed) is left out.
    pub fn sessions(&self) -> Result<Vec<Session>, String> {
        let sessions = self.0.GetSessions().map_err(|e| e.message())?;
        Ok(sessions
            .into_iter()
            .filter_map(|session| read(&session).ok())
            .collect())
    }
}

fn read(session: &GlobalSystemMediaTransportControlsSession) -> windows::core::Result<Session> {
    let playing = session.GetPlaybackInfo()?.PlaybackStatus()?
        == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
    let media = session.TryGetMediaPropertiesAsync()?.join()?;
    Ok(Session {
        app: session.SourceAppUserModelId()?.to_string(),
        title: media.Title()?.to_string(),
        artist: media.Artist()?.to_string(),
        playing,
        progress: progress(session, playing).ok().flatten(),
        thumbnail: media.Thumbnail().ok(),
    })
}

fn progress(
    session: &GlobalSystemMediaTransportControlsSession,
    playing: bool,
) -> windows::core::Result<Option<(Duration, Duration)>> {
    let line = session.GetTimelineProperties()?;
    let start = line.StartTime()?.Duration;
    let length = line.EndTime()?.Duration - start;
    if length <= 0 {
        return Ok(None);
    }
    let mut position = line.Position()?.Duration - start;
    if playing {
        // The position is the one of its last update, which can be minutes old.
        // SAFETY: it only returns the time.
        let now = unsafe { GetSystemTimeAsFileTime() };
        let now = (i64::from(now.dwHighDateTime) << 32) | i64::from(now.dwLowDateTime);
        let updated = line.LastUpdatedTime()?.UniversalTime;
        if updated > 0 {
            position += (now - updated).max(0);
        }
    }
    // In units of 100 ns.
    let span = |ticks: i64| Duration::from_nanos(ticks.max(0) as u64 * 100);
    Ok(Some((span(position.min(length)), span(length))))
}

impl Session {
    /// The file of the cover.
    pub fn cover(&self) -> Option<Vec<u8>> {
        let read = || -> windows::core::Result<Option<Vec<u8>>> {
            let Some(thumbnail) = &self.thumbnail else {
                return Ok(None);
            };
            let stream = thumbnail.OpenReadAsync()?.join()?;
            let size = stream.Size()?;
            if size == 0 || size > MAX_COVER {
                return Ok(None);
            }
            let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
            let loaded = reader.LoadAsync(size as u32)?.join()?;
            let mut bytes = vec![0u8; loaded as usize];
            reader.ReadBytes(&mut bytes)?;
            Ok(Some(bytes))
        };
        read().ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    /// Reads this computer: it only checks that it can be asked.
    #[test]
    fn sessions_can_be_listed() {
        let Ok(reader) = super::Reader::new() else {
            return;
        };
        for session in reader.sessions().unwrap() {
            if let Some((position, length)) = session.progress {
                assert!(position <= length);
            }
            let cover = session.cover().map_or(0, |c| c.len());
            println!("{} playing {} cover {cover} {:?}", session.app, session.playing, session.progress);
        }
    }
}
