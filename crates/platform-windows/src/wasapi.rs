//! Microphone and system audio capture with WASAPI.
//!
//! Every stream delivers interleaved 32-bit float stereo at 48 kHz: the shared
//! mode engine converts the device format (`AUTOCONVERTPCM`). System audio uses
//! process loopback that excludes this process, like ScreenCaptureKit's
//! `excludesCurrentProcessAudio` on macOS; on systems without it (before
//! Windows 10 2004) it falls back to the default output's loopback.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    ActivateAudioInterfaceAsync, AudioSessionStateExpired, DEVICE_STATE_ACTIVE, EDataFlow,
    IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient, IAudioRenderClient,
    IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    BLOB, CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    STGM_READ,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{Error, HRESULT, IUnknown, Interface, PCWSTR, Ref, Result, implement};

/// Sample rate of every stream.
pub const RATE: u32 = 48_000;
/// Channels of every stream (interleaved).
pub const CHANNELS: usize = 2;
/// Id reported by the system audio stream.
pub const SYSTEM_ID: &str = "system";

/// Size of the shared-mode buffer: room for a late reader.
const BUFFER: Duration = Duration::from_millis(200);
/// How long process loopback activation may take.
const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(5);
/// How often a pinned loopback looks for a new default output.
const DEFAULT_CHECK: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

/// Active microphones, in system order.
pub fn microphones() -> Vec<Device> {
    let list = || -> Result<Vec<Device>> {
        let collection =
            unsafe { enumerator()?.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)? };
        let count = unsafe { collection.GetCount()? };
        Ok((0..count)
            .filter_map(|i| unsafe { collection.Item(i) }.ok())
            .filter_map(|device| describe(&device).ok())
            .collect())
    };
    list().unwrap_or_else(|e| {
        log::warn!("Could not list microphones: {e}");
        Vec::new()
    })
}

/// The microphone the system uses by default.
pub fn default_microphone() -> Option<Device> {
    let device = default_device(eCapture).ok()?;
    describe(&device).ok()
}

/// Id of the default microphone, cheaper than `default_microphone`.
pub fn default_microphone_id() -> Option<String> {
    default_device(eCapture)
        .ok()
        .and_then(|d| device_id(&d).ok())
}

/// Whether a microphone with this id is plugged in and enabled.
pub fn microphone_connected(id: &str) -> bool {
    open_device(id).is_ok_and(|d| active(&d))
}

/// A running process: the one that started it and its executable.
pub(crate) struct Process {
    parent: u32,
    pub(crate) exe: String,
}

/// Windows's own shell. It starts most programs, so capturing its tree would
/// capture everything again.
const SHELL: &str = "explorer.exe";

/// Executables with an audio session (playing or paused), without this one.
pub fn audio_apps() -> Result<Vec<String>> {
    join_mta();
    let (sessions, processes) = (session_processes()?, processes()?);
    let own = unsafe { GetCurrentProcessId() };
    let names: BTreeSet<_> = sessions
        .iter()
        .filter(|pid| !ancestry(**pid, &processes).contains(&own))
        .filter_map(|pid| processes.get(pid))
        .filter(|p| !p.exe.eq_ignore_ascii_case(SHELL))
        .map(|p| p.exe.clone())
        .collect();
    Ok(names.into_iter().collect())
}

/// Processes this one started whose executable is `exe`.
pub fn own_children(exe: &str) -> Result<Vec<u32>> {
    let own = unsafe { GetCurrentProcessId() };
    let is_child = |p: &Process| p.parent == own && p.exe.eq_ignore_ascii_case(exe);
    Ok(processes()?.iter().filter(|(_, p)| is_child(p)).map(|(pid, _)| *pid).collect())
}

/// Launchers: what they start is another program, not part of them.
const LAUNCHERS: [&str; 8] = [
    "steam.exe",
    "EpicGamesLauncher.exe",
    "Battle.net.exe",
    "EADesktop.exe",
    "upc.exe",
    "GalaxyClient.exe",
    "RiotClientServices.exe",
    "cmd.exe",
];

/// Processes to capture one by one to hear everything except this one, each with
/// the position of its executable in `apart` (none: any other program). Windows
/// can leave out a single process per capture, not two.
pub fn processes_apart(apart: &[String]) -> Result<Vec<(u32, Option<usize>)>> {
    join_mta();
    let own = unsafe { GetCurrentProcessId() };
    Ok(groups(&session_processes()?, &processes()?, own, apart))
}

#[derive(Clone, Copy, PartialEq)]
enum Group {
    Own,
    Apart(usize),
    Other,
}

fn groups(
    sessions: &[u32],
    processes: &HashMap<u32, Process>,
    own: u32,
    apart: &[String],
) -> Vec<(u32, Option<usize>)> {
    let is = |exe: &str, names: &[&str]| names.iter().any(|n| n.eq_ignore_ascii_case(exe));
    // A helper belongs to the program that started it.
    let group = |pid: u32| {
        for (i, pid) in ancestry(pid, processes).into_iter().enumerate() {
            if pid == own {
                return Group::Own;
            }
            let Some(process) = processes.get(&pid) else {
                continue;
            };
            let found = apart.iter().position(|a| a.eq_ignore_ascii_case(&process.exe));
            if let Some(found) = found.filter(|_| i == 0 || !is(&process.exe, &LAUNCHERS)) {
                return Group::Apart(found);
            }
        }
        Group::Other
    };
    // A capture brings the whole tree along: trees that hold something of
    // another group can't be captured without it.
    let mut mixed: BTreeSet<u32> = BTreeSet::new();
    for pid in processes.keys() {
        let own_group = group(*pid);
        if own_group == Group::Other && !sessions.contains(pid) {
            continue;
        }
        mixed.extend(ancestry(*pid, processes)[1..].iter().filter(|p| group(**p) != own_group));
    }
    let wanted: BTreeMap<u32, Option<usize>> = sessions
        .iter()
        .filter(|pid| processes.get(pid).is_some_and(|p| !is(&p.exe, &[SHELL])) && !mixed.contains(pid))
        .filter_map(|pid| match group(*pid) {
            Group::Own => None,
            Group::Apart(i) => Some((*pid, Some(i))),
            Group::Other => Some((*pid, None)),
        })
        .collect();
    // A process whose parent is captured already sounds with it.
    wanted
        .iter()
        .filter(|(pid, _)| !ancestry(**pid, processes)[1..].iter().any(|p| wanted.contains_key(p)))
        .map(|(pid, group)| (*pid, *group))
        .collect()
}

/// `pid`, its parent, its grandparent…
fn ancestry(pid: u32, processes: &HashMap<u32, Process>) -> Vec<u32> {
    let mut line = vec![pid];
    while let Some(process) = processes.get(&line[line.len() - 1]) {
        // Ids are reused: a dead parent's may now be a descendant's.
        if process.parent == 0 || line.contains(&process.parent) {
            break;
        }
        line.push(process.parent);
    }
    line
}

/// Processes with an audio session on any output.
fn session_processes() -> Result<Vec<u32>> {
    let mut found = BTreeSet::new();
    unsafe {
        let outputs = enumerator()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..outputs.GetCount()? {
            // An output can go away while it is being read.
            let Ok(list) = outputs
                .Item(i)
                .and_then(|d| d.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None))
                .and_then(|m| m.GetSessionEnumerator())
            else {
                continue;
            };
            for j in 0..list.GetCount().unwrap_or(0) {
                let Ok(session) = list
                    .GetSession(j)
                    .and_then(|s| s.cast::<IAudioSessionControl2>())
                else {
                    continue;
                };
                if session.GetState().is_ok_and(|s| s != AudioSessionStateExpired)
                    && let Ok(pid) = session.GetProcessId()
                    && pid != 0
                {
                    found.insert(pid);
                }
            }
        }
    }
    Ok(found.into_iter().collect())
}

pub(crate) fn processes() -> Result<HashMap<u32, Process>> {
    let mut found = HashMap::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more.is_ok() {
            let name = &entry.szExeFile;
            let len = name.iter().position(|c| *c == 0).unwrap_or(name.len());
            let exe = String::from_utf16_lossy(&name[..len]);
            let parent = entry.th32ParentProcessID;
            found.insert(entry.th32ProcessID, Process { parent, exe });
            more = Process32NextW(snapshot, &mut entry);
        }
        let _ = CloseHandle(snapshot);
    }
    Ok(found)
}

/// Streams open or opening: what each one captures, what it is doing and since when.
static OPEN: Mutex<BTreeMap<usize, (String, &'static str, Instant)>> = Mutex::new(BTreeMap::new());
/// The program is closing: nothing else opens.
static CLOSING: AtomicBool = AtomicBool::new(false);
/// Opening the microphone takes less than this when all is well.
const SLOW_OPEN: Duration = Duration::from_secs(1);
/// Releasing a stream that takes longer than this is written down.
const SLOW_CLOSE: Duration = Duration::from_millis(500);
/// One stream opens or closes at a time: the Windows audio service has been
/// seen to hang when several do it at once or the process dies with them open.
/// Who has the turn and since when.
static TURN: Mutex<Option<(usize, Instant)>> = Mutex::new(None);
/// A call that takes longer is stuck in Windows or in a driver: it loses its
/// turn, so one bad device doesn't leave the rest without sound.
const STUCK: Duration = Duration::from_secs(5);
/// What a stream says it is doing inside Windows, where it can get stuck.
const OPENING: &str = "opening";
const CLOSING_IT: &str = "closing";

struct Turn(usize);

impl Drop for Turn {
    fn drop(&mut self) {
        let mut turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        // It may be someone else's by now.
        if turn.is_some_and(|(id, _)| id == self.0) {
            *turn = None;
        }
    }
}

/// Waits for the turn, or until `give_up`.
fn turn(id: usize, give_up: impl Fn() -> bool) -> Option<Turn> {
    loop {
        if give_up() {
            return None;
        }
        {
            let mut turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
            if turn.is_none_or(|(_, since)| since.elapsed() >= STUCK) {
                *turn = Some((id, Instant::now()));
                return Some(Turn(id));
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn open_streams() -> MutexGuard<'static, BTreeMap<usize, (String, &'static str, Instant)>> {
    OPEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Counts a stream from before it opens until it is released.
struct Counted(usize);

impl Counted {
    fn new(what: String) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        open_streams().insert(id, (what, "waiting to open", Instant::now()));
        Self(id)
    }

    fn doing(&self, what: &'static str) {
        if let Some(stream) = open_streams().get_mut(&self.0) {
            (stream.1, stream.2) = (what, Instant::now());
        }
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        open_streams().remove(&self.0);
    }
}

/// With `true`, no stream opens from now on: the program is closing.
pub fn set_closing(closing: bool) {
    CLOSING.store(closing, Ordering::SeqCst);
}

/// The turn to open a stream, unless the program is closing.
fn turn_to_open(counted: &Counted) -> Result<Turn> {
    let turn = turn(counted.0, || CLOSING.load(Ordering::SeqCst))
        .ok_or_else(|| Error::from_hresult(windows::Win32::Foundation::E_ABORT))?;
    counted.doing(OPENING);
    Ok(turn)
}

/// The stream that Windows has been opening for longer than `limit`, if any.
pub fn stuck_opening(limit: Duration) -> Option<String> {
    let open = open_streams();
    open.values().find(|(_, doing, since)| *doing == OPENING && since.elapsed() >= limit).map(|(what, ..)| what.clone())
}

/// Waits until every stream is released, at most `limit`, or until the only
/// ones left are stuck: waiting longer would not release them. Returns those
/// that remain and what each one was doing.
pub fn wait_closed(limit: Duration) -> Vec<String> {
    let deadline = Instant::now() + limit;
    loop {
        let open = open_streams();
        if open.is_empty() {
            return Vec::new();
        }
        let stuck = |(_, doing, since): &(String, &str, Instant)| {
            (*doing == OPENING || *doing == CLOSING_IT) && since.elapsed() >= STUCK
        };
        if Instant::now() >= deadline || open.values().all(stuck) {
            return open
                .values()
                .map(|(what, doing, since)| format!("{what}: {doing}, {} ms", since.elapsed().as_millis()))
                .collect();
        }
        drop(open);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A running capture stream. Stops when dropped.
pub struct Stream {
    client: ManuallyDrop<IAudioClient>,
    capture: ManuallyDrop<IAudioCaptureClient>,
    device: Option<IMMDevice>,
    id: String,
    /// Captures the output that was the default when it opened, which Windows
    /// does not follow when the user picks another one.
    pinned: bool,
    checked: Instant,
    counted: Counted,
}

// SAFETY: WASAPI objects are free-threaded in the multithreaded apartment that
// `join_mta` enters, and `Stream` only uses them through `&mut self`.
unsafe impl Send for Stream {}

impl Stream {
    /// Opens the microphone `id`, or the default one.
    pub fn microphone(id: Option<&str>) -> Result<Self> {
        let counted = Counted::new("microphone".into());
        let _turn = turn_to_open(&counted)?;
        let started = Instant::now();
        join_mta();
        let device = match id {
            Some(id) => open_device(id)?,
            None => default_device(eCapture)?,
        };
        let found = started.elapsed();
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None)? };
        let activated = started.elapsed();
        let id = device_id(&device)?;
        let stream = Self::start(client, 0, Some(device), id, false, counted);
        // Which step Windows is slow at: it has taken tens of seconds.
        let total = started.elapsed();
        if total >= SLOW_OPEN {
            log::warn!(
                "Opening the microphone took {} ms: finding it {}, activating it {}, starting it {}",
                total.as_millis(),
                found.as_millis(),
                (activated - found).as_millis(),
                (total - activated).as_millis()
            );
        }
        stream
    }

    /// Opens what one process and those it started play.
    pub fn process(pid: u32) -> Result<Self> {
        let counted = Counted::new(format!("process {pid}"));
        let _turn = turn_to_open(&counted)?;
        join_mta();
        let client = process_loopback(pid, true)?;
        Self::start(
            client,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            None,
            format!("process {pid}"),
            false,
            counted,
        )
    }

    /// Opens everything the system plays except this process.
    pub fn system() -> Result<Self> {
        let counted = Counted::new("system".into());
        let _turn = turn_to_open(&counted)?;
        join_mta();
        match process_loopback(unsafe { GetCurrentProcessId() }, false) {
            Ok(client) => Self::start(
                client,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                None,
                SYSTEM_ID.into(),
                false,
                counted,
            ),
            Err(e) => {
                log::warn!("Process loopback unavailable ({e}); capturing the whole output");
                let device = default_device(eRender)?;
                let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None)? };
                Self::start(
                    client,
                    AUDCLNT_STREAMFLAGS_LOOPBACK,
                    Some(device),
                    SYSTEM_ID.into(),
                    true,
                    counted,
                )
            }
        }
    }

    fn start(
        client: IAudioClient,
        flags: u32,
        device: Option<IMMDevice>,
        id: String,
        pinned: bool,
        counted: Counted,
    ) -> Result<Self> {
        let flags =
            flags | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        let buffer = (BUFFER.as_nanos() / 100) as i64;
        unsafe {
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, buffer, 0, &format(), None)?;
            let capture: IAudioCaptureClient = client.GetService()?;
            client.Start()?;
            counted.doing("open");
            Ok(Self {
                client: ManuallyDrop::new(client),
                capture: ManuallyDrop::new(capture),
                device,
                id,
                pinned,
                checked: Instant::now(),
                counted,
            })
        }
    }

    /// Id of the opened device, or `SYSTEM_ID`.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// False once the device was unplugged or disabled.
    pub fn connected(&self) -> bool {
        self.device.as_ref().is_none_or(active)
    }

    /// True once a pinned loopback's output stopped being the default, so the
    /// stream should be reopened on the new one. Looks at most once a second.
    pub fn default_moved(&mut self) -> bool {
        let Some(device) = self.device.as_ref().filter(|_| self.pinned) else {
            return false;
        };
        if self.checked.elapsed() < DEFAULT_CHECK {
            return false;
        }
        self.checked = Instant::now();
        let default = default_device(eRender).and_then(|d| device_id(&d)).ok();
        device_id(device).is_ok_and(|opened| moved(&opened, default.as_deref()))
    }

    /// Appends every captured frame to `out` and returns when the first one was
    /// captured, if anything was. Fails when the device goes away.
    pub fn read(&mut self, out: &mut Vec<f32>) -> Result<Option<Instant>> {
        let mut first: Option<u64> = None;
        loop {
            let pending = unsafe { self.capture.GetNextPacketSize()? };
            if pending == 0 {
                break;
            }
            let mut data = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            let mut qpc = 0u64;
            unsafe {
                self.capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))?;
            }
            let len = frames as usize * CHANNELS;
            if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                out.resize(out.len() + len, 0.0);
            } else {
                // SAFETY: the buffer holds `frames` frames in the format given to
                // `Initialize` (float stereo) until `ReleaseBuffer`.
                let samples = unsafe { std::slice::from_raw_parts(data.cast::<f32>(), len) };
                out.extend_from_slice(samples);
            }
            unsafe { self.capture.ReleaseBuffer(frames)? };
            if first.is_none() && frames > 0 {
                first = Some(qpc);
            }
        }
        Ok(first.map(captured_at))
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.counted.doing("waiting to close");
        let _turn = turn(self.counted.0, || false);
        self.counted.doing(CLOSING_IT);
        let started = Instant::now();
        // SAFETY: nothing uses either of them after this; releasing them here
        // keeps the whole close inside the turn.
        unsafe {
            let _ = self.client.Stop();
            ManuallyDrop::drop(&mut self.capture);
            ManuallyDrop::drop(&mut self.client);
        }
        if started.elapsed() >= SLOW_CLOSE {
            log::info!("Audio capture {} took {} ms to close", self.id, started.elapsed().as_millis());
        }
    }
}

/// What this program plays on the default output, for the user to listen to.
/// Stops when dropped.
pub struct Output {
    client: ManuallyDrop<IAudioClient>,
    render: ManuallyDrop<IAudioRenderClient>,
    /// Frames that fit in its buffer.
    size: u32,
    id: String,
    checked: Instant,
    counted: Counted,
}

// SAFETY: as for `Stream`.
unsafe impl Send for Output {}

impl Output {
    pub fn open() -> Result<Self> {
        let counted = Counted::new("listening".into());
        let _turn = turn_to_open(&counted)?;
        join_mta();
        let device = default_device(eRender)?;
        let id = device_id(&device)?;
        let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        // SAFETY: calls on live objects with a format that outlives them.
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, (BUFFER.as_nanos() / 100) as i64, 0, &format(), None)?;
            let size = client.GetBufferSize()?;
            let render: IAudioRenderClient = client.GetService()?;
            client.Start()?;
            counted.doing("open");
            Ok(Self {
                client: ManuallyDrop::new(client),
                render: ManuallyDrop::new(render),
                size,
                id,
                checked: Instant::now(),
                counted,
            })
        }
    }

    /// Frames written that have not sounded yet. Fails when the device goes away.
    pub fn pending(&self) -> Result<usize> {
        // SAFETY: live object.
        unsafe { self.client.GetCurrentPadding() }.map(|frames| frames as usize)
    }

    /// Writes as many of these frames as fit.
    pub fn write(&mut self, frames: &[[f32; CHANNELS]]) -> Result<()> {
        let free = (self.size as usize).saturating_sub(self.pending()?);
        let frames = &frames[..frames.len().min(free)];
        if frames.is_empty() {
            return Ok(());
        }
        // SAFETY: `GetBuffer` gives room for that many frames in the format given
        // to `Initialize` (float stereo) until `ReleaseBuffer`.
        unsafe {
            let data = self.render.GetBuffer(frames.len() as u32)?;
            std::ptr::copy_nonoverlapping(frames.as_ptr(), data.cast::<[f32; CHANNELS]>(), frames.len());
            self.render.ReleaseBuffer(frames.len() as u32, 0)
        }
    }

    /// True once the user picked another output. Looks at most once a second.
    pub fn default_moved(&mut self) -> bool {
        if self.checked.elapsed() < DEFAULT_CHECK {
            return false;
        }
        self.checked = Instant::now();
        let default = default_device(eRender).and_then(|d| device_id(&d)).ok();
        moved(&self.id, default.as_deref())
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.counted.doing("waiting to close");
        let _turn = turn(self.counted.0, || false);
        self.counted.doing(CLOSING_IT);
        // SAFETY: nothing uses either of them after this.
        unsafe {
            let _ = self.client.Stop();
            ManuallyDrop::drop(&mut self.render);
            ManuallyDrop::drop(&mut self.client);
        }
    }
}

/// Whether the program is closing: nothing opens any more.
pub fn closing() -> bool {
    CLOSING.load(Ordering::SeqCst)
}

/// Interleaved float stereo at `RATE`.
fn format() -> WAVEFORMATEX {
    let block = (CHANNELS * size_of::<f32>()) as u16;
    WAVEFORMATEX {
        wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
        nChannels: CHANNELS as u16,
        nSamplesPerSec: RATE,
        nAvgBytesPerSec: RATE * u32::from(block),
        nBlockAlign: block,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

/// Turns a capture time (QPC in 100 ns units, 0 if the driver gives none) into
/// an `Instant`.
fn captured_at(qpc_100ns: u64) -> Instant {
    let now = Instant::now();
    if qpc_100ns == 0 {
        return now;
    }
    let mut counter = 0i64;
    let mut frequency = 0i64;
    let ok = unsafe {
        QueryPerformanceCounter(&mut counter).is_ok()
            && QueryPerformanceFrequency(&mut frequency).is_ok()
    };
    if !ok || frequency <= 0 {
        return now;
    }
    let now_100ns = (counter as i128 * 10_000_000 / frequency as i128) as i64;
    let age = now_100ns
        .saturating_sub(qpc_100ns as i64)
        .clamp(0, 10_000_000);
    now.checked_sub(Duration::from_nanos(age as u64 * 100))
        .unwrap_or(now)
}

/// Joins the multithreaded apartment on the calling thread. A thread that is
/// already in another apartment keeps it; WASAPI works from either.
fn join_mta() {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    // Threads that never initialized COM use the process MTA that `mf` keeps.
    crate::mf::startup()?;
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn default_device(flow: EDataFlow) -> Result<IMMDevice> {
    unsafe { enumerator()?.GetDefaultAudioEndpoint(flow, eConsole) }
}

fn open_device(id: &str) -> Result<IMMDevice> {
    let wide: Vec<u16> = id.encode_utf16().chain(Some(0)).collect();
    unsafe { enumerator()?.GetDevice(PCWSTR(wide.as_ptr())) }
}

/// Whether the output a loopback opened (`opened`) is no longer the default.
fn moved(opened: &str, default: Option<&str>) -> bool {
    default.is_some_and(|default| default != opened)
}

fn active(device: &IMMDevice) -> bool {
    unsafe { device.GetState() }.is_ok_and(|state| state == DEVICE_STATE_ACTIVE)
}

fn device_id(device: &IMMDevice) -> Result<String> {
    unsafe {
        let raw = device.GetId()?;
        let id = raw.to_string();
        CoTaskMemFree(Some(raw.0 as *const _));
        id.map_err(|_| Error::from_hresult(windows::Win32::Foundation::E_FAIL))
    }
}

fn describe(device: &IMMDevice) -> Result<Device> {
    let id = device_id(device)?;
    let name = unsafe {
        let store = device.OpenPropertyStore(STGM_READ)?;
        let value = store.GetValue(&PKEY_Device_FriendlyName)?;
        let text = value.Anonymous.Anonymous.Anonymous.pwszVal;
        // `value` clears itself when dropped.
        if text.is_null() {
            String::new()
        } else {
            text.to_string().unwrap_or_default()
        }
    };
    Ok(Device { id, name })
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activation(Mutex<Option<mpsc::Sender<()>>>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activation_Impl {
    fn ActivateCompleted(
        &self,
        _operation: Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> Result<()> {
        if let Some(done) = self.0.lock().ok().and_then(|mut done| done.take()) {
            let _ = done.send(());
        }
        Ok(())
    }
}

/// An audio client over what the process tree of `pid` plays (`include`), or
/// over everything else.
fn process_loopback(pid: u32, include: bool) -> Result<IAudioClient> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: if include {
                    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
                } else {
                    PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
                },
            },
        },
    };
    // `PROPVARIANT` clears itself on drop, which would free `params` (on the
    // stack): keep it from dropping.
    let mut prop = std::mem::ManuallyDrop::new(PROPVARIANT::default());
    // SAFETY: a VT_BLOB that points at `params`, which outlives the activation
    // call.
    unsafe {
        let inner = &mut prop.Anonymous.Anonymous;
        inner.vt = VT_BLOB;
        inner.Anonymous.blob = BLOB {
            cbSize: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            pBlobData: (&raw mut params).cast(),
        };
    }
    let (tx, rx) = mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Activation(Mutex::new(Some(tx))).into();
    let operation = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*prop),
            &handler,
        )?
    };
    rx.recv_timeout(ACTIVATION_TIMEOUT)
        .map_err(|_| Error::from_hresult(windows::Win32::Foundation::E_FAIL))?;
    let mut result = HRESULT(0);
    let mut client: Option<IUnknown> = None;
    unsafe { operation.GetActivateResult(&mut result, &mut client)? };
    result.ok()?;
    client
        .ok_or_else(|| Error::from_hresult(windows::Win32::Foundation::E_FAIL))?
        .cast()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// These share the list of open streams.
    static ALONE: Mutex<()> = Mutex::new(());

    /// Opens no device.
    #[test]
    fn waits_for_the_streams_to_be_released() {
        let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        let counted = Counted::new("test".into());
        counted.doing("open");
        let left = wait_closed(Duration::from_millis(20));
        assert!(left.len() == 1 && left[0].starts_with("test: open, "), "{left:?}");
        let closing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            drop(counted);
        });
        assert!(wait_closed(Duration::from_secs(5)).is_empty());
        closing.join().unwrap();
        // Closing, not even the ones already asked for open.
        set_closing(true);
        assert!(Stream::process(0).is_err() && Stream::microphone(None).is_err() && Stream::system().is_err());
        set_closing(false);
        assert!(wait_closed(Duration::ZERO).is_empty(), "a refused one doesn't count");
    }

    /// Opens no device either.
    #[test]
    fn a_stuck_stream_holds_neither_the_rest_nor_the_exit() {
        let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(long_ago) = Instant::now().checked_sub(STUCK) else { return };
        let counted = Counted::new("stuck".into());
        open_streams().insert(counted.0, ("stuck".into(), OPENING, long_ago));
        assert_eq!(stuck_opening(STUCK).as_deref(), Some("stuck"));
        *TURN.lock().unwrap() = Some((counted.0, long_ago));
        let started = Instant::now();
        let mine = turn(usize::MAX, || false).unwrap();
        drop(Turn(counted.0));
        assert!(TURN.lock().unwrap().is_some(), "it can't take back a turn it lost");
        drop(mine);
        assert!(TURN.lock().unwrap().is_none());
        assert_eq!(wait_closed(Duration::from_secs(10)).len(), 1);
        assert!(started.elapsed() < Duration::from_secs(1), "nothing waits for it");
    }

    #[test]
    fn default_microphone_is_listed() {
        let Some(default) = default_microphone() else {
            return; // No microphone on this machine.
        };
        assert!(
            microphones().iter().any(|d| d.id == default.id),
            "{default:?}"
        );
        assert!(microphone_connected(&default.id));
        assert!(!default.name.is_empty());
    }

    #[test]
    fn unknown_microphone_is_not_connected() {
        assert!(!microphone_connected("{0.0.1.00000000}.{not-a-device}"));
    }

    #[test]
    #[ignore = "opens the real microphone: it can hang the Windows audio service"]
    fn microphone_delivers_stereo_frames() {
        if default_microphone().is_none() {
            return;
        }
        let mut stream = Stream::microphone(None).expect("open the default microphone");
        let mut samples = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(2);
        while samples.len() < RATE as usize / 10 * CHANNELS && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            let at = stream.read(&mut samples).expect("read");
            if let Some(at) = at {
                assert!(at <= Instant::now());
            }
        }
        assert!(
            samples.len() >= RATE as usize / 10 * CHANNELS,
            "{}",
            samples.len()
        );
        assert_eq!(samples.len() % CHANNELS, 0);
        assert!(stream.connected());
    }

    /// The whole-output loopback stays on the device that was the default when
    /// it opened, so it must reopen when the user picks another output.
    #[test]
    fn a_new_default_output_means_the_loopback_moved() {
        assert!(moved(
            "{0.0.0.00000000}.{speakers}",
            Some("{0.0.0.00000000}.{headset}")
        ));
        assert!(!moved(
            "{0.0.0.00000000}.{speakers}",
            Some("{0.0.0.00000000}.{speakers}")
        ));
        // With no default output there is nothing better to move to.
        assert!(!moved("{0.0.0.00000000}.{speakers}", None));
    }

    #[test]
    fn excluded_programs_are_never_inside_a_captured_tree() {
        let list = [
            (10, 1, "explorer.exe"),
            (20, 10, "Spotify.exe"),
            (21, 20, "Spotify.exe"),
            (30, 10, "steam.exe"),
            (31, 30, "game.exe"),
            (40, 10, "nexara-live.exe"),
            (41, 40, "msedgewebview2.exe"),
            (50, 10, "launcher.exe"),
            (51, 50, "spotify.EXE"),
            (60, 999, "Discord.exe"),
        ];
        let processes: HashMap<u32, Process> = list
            .into_iter()
            .map(|(pid, parent, exe)| {
                let exe = exe.to_string();
                (pid, Process { parent, exe })
            })
            .collect();
        let sessions = [10, 21, 30, 31, 41, 50, 51, 60, 77];
        // The game sounds with Steam; the launcher would bring Spotify along;
        // 77 ended meanwhile.
        let roots = |sessions: &[u32], excluded: &str| -> Vec<u32> {
            let all = groups(sessions, &processes, 40, &[excluded.to_string()]);
            all.into_iter().filter(|(_, group)| group.is_none()).map(|(pid, _)| pid).collect()
        };
        assert_eq!(roots(&sessions, "spotify.exe"), [30, 60]);
        assert_eq!(roots(&[31, 60], "spotify.exe"), [31, 60]);
        assert_eq!(roots(&sessions, "game.exe"), [21, 50, 60]);

        let apart = |names: &[&str], sessions: &[u32]| {
            groups(sessions, &processes, 40, &names.iter().map(|n| n.to_string()).collect::<Vec<_>>())
        };
        // Each with its own, and the music on its own too.
        assert_eq!(apart(&["Discord.exe", "spotify.exe"], &[51, 60, 21]), [(21, Some(1)), (51, Some(1)), (60, Some(0))]);
        // A game is not part of the launcher that started it.
        assert_eq!(apart(&["steam.exe"], &[30, 31]), [(31, None)]);
        assert_eq!(apart(&[], &[30, 60]), [(30, None), (60, None)]);
    }

    /// Two programs must be playing: a 15 kHz tone in `KEPT_APP` and a 17 kHz one
    /// in `LEFT_OUT_APP` (executable names), above what games play.
    #[test]
    #[ignore = "needs two programs playing known tones"]
    fn only_the_excluded_program_is_missing() {
        let left_out = std::env::var("LEFT_OUT_APP").unwrap();
        let kept = std::env::var("KEPT_APP").unwrap();
        // Strength of `hz` over everything but `excluded`, program by program.
        let heard = |excluded: &str, hz: f64| {
            let all = processes_apart(&[excluded.to_string()]).unwrap();
            let pids: Vec<u32> = all.into_iter().filter(|(_, group)| group.is_none()).map(|(pid, _)| pid).collect();
            let mut streams: Vec<_> = pids.iter().map(|p| Stream::process(*p).unwrap()).collect();
            let mut recorded = vec![Vec::new(); streams.len()];
            let end = Instant::now() + Duration::from_secs(1);
            while Instant::now() < end {
                std::thread::sleep(Duration::from_millis(10));
                for (stream, out) in streams.iter_mut().zip(&mut recorded) {
                    stream.read(out).unwrap();
                }
            }
            let power = |samples: &Vec<f32>| {
                let (mut re, mut im) = (0.0f64, 0.0f64);
                for (i, frame) in samples.as_chunks::<CHANNELS>().0.iter().enumerate() {
                    let phase = std::f64::consts::TAU * ((i as f64 * hz / f64::from(RATE)) % 1.0);
                    re += f64::from(frame[0]) * phase.cos();
                    im += f64::from(frame[0]) * phase.sin();
                }
                re.hypot(im) * 2.0 / (samples.len() / CHANNELS).max(1) as f64
            };
            recorded.iter().map(power).sum::<f64>()
        };
        eprintln!("programs: {:?}", audio_apps().unwrap());
        let with = [heard("", 15000.0), heard("", 17000.0)];
        let without = [heard(&left_out, 15000.0), heard(&left_out, 17000.0)];
        let other = [heard(&kept, 15000.0), heard(&kept, 17000.0)];
        eprintln!("all {with:?}\nwithout {left_out} {without:?}\nwithout {kept} {other:?}");
        assert!(without[0] > with[0] * 0.5 && without[1] < with[1] * 0.1);
        assert!(other[1] > with[1] * 0.5 && other[0] < with[0] * 0.1);
    }

    #[test]
    fn processes_are_listed_with_their_executable() {
        let all = processes().unwrap();
        let own = &all[&std::process::id()];
        assert!(own.exe.to_lowercase().ends_with(".exe"), "{}", own.exe);
    }

    #[test]
    #[ignore = "opens the real system audio: it can hang the Windows audio service"]
    fn system_audio_opens_and_reads() {
        let mut stream = Stream::system().expect("open system audio");
        assert_eq!(stream.id(), SYSTEM_ID);
        let mut samples = Vec::new();
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(10));
            stream.read(&mut samples).expect("read");
        }
        assert_eq!(samples.len() % CHANNELS, 0);
        assert!(stream.connected());
        assert!(!stream.default_moved());
    }
}
