//! WASAPI shared-mode render sink.
//!
//! The recipe is the one measured in `specs/music-rust-v1/research/audio.md`
//! §4: event-driven shared mode, 44.1 kHz stereo f32 source format with
//! `AUTOCONVERTPCM` (the device mix format on the target machine is 48 kHz),
//! a 200 000 hns requested buffer, and `IAudioClock` for position.
//!
//! Threading: the render loop owns the event and does all buffer writes. The
//! sink (player thread) drives `Start`/`Stop`/`Reset` and polls
//! `IAudioClock::GetPosition`. Both threads are MTA; WASAPI objects are
//! free-threaded, so the interfaces are shared without marshalling.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use music_core::{AudioChunk, AudioError, AudioEvent, AudioSink, SourceSpec};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, RPC_E_CHANGED_MODE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioClient, IAudioClock, IAudioRenderClient, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_SERVICE_NOT_RUNNING, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};

/// Source format fed to the engine; shared-mode AUTOCONVERT resamples to the
/// device mix format.
const SOURCE_RATE: u32 = 44_100;
const CHANNELS: usize = 2;
const BYTES_PER_SAMPLE: u16 = 4;
const BLOCK_ALIGN: u16 = CHANNELS as u16 * BYTES_PER_SAMPLE;
/// 20 ms requested period (the engine rounds it to its own quantum).
const BUFFER_HNS: i64 = 200_000;
/// ~460 ms of queued audio at 44.1 kHz / 46 ms blocks.
const QUEUE_BLOCKS: usize = 10;
const WAIT_MS: u32 = 500;
/// Consecutive 500 ms waits with no event while running before declaring the
/// device dead.
const DEAD_WAITS: u32 = 4;
const DEVICE_CHECK_INTERVAL: Duration = Duration::from_secs(1);

std::thread_local! {
    static COM_INIT: ComInit = const { ComInit(Cell::new(false)) };
}

struct ComInit(Cell<bool>);

impl Drop for ComInit {
    fn drop(&mut self) {
        if self.0.get() {
            unsafe { CoUninitialize() };
        }
    }
}

/// Initializes MTA once per thread. `RPC_E_CHANGED_MODE` means the host thread
/// was already initialized (usually STA); COM is usable and this guard must not
/// uninitialize it.
pub(crate) fn ensure_com() -> Result<(), AudioError> {
    COM_INIT.with(|state| {
        if state.0.get() {
            return Ok(());
        }
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            state.0.set(true);
            Ok(())
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(())
        } else {
            Err(AudioError::Other(format!("CoInitializeEx failed: {hr:?}")))
        }
    })
}

// SAFETY: WASAPI interfaces are free-threaded (MTA). The sink only calls
// `Start`/`Stop`/`Reset` and `IAudioClock::GetPosition`; the render thread owns
// the event and the buffer writes.
struct ComPtr<T>(T);
unsafe impl Send for ComPtr<IAudioClient> {}
unsafe impl Send for ComPtr<IAudioClock> {}
unsafe impl Send for ComPtr<IAudioRenderClient> {}

// SAFETY: a Win32 event handle may be signalled and waited on from any thread.
struct SendHandle(HANDLE);
unsafe impl Send for SendHandle {}

struct Queue {
    blocks: VecDeque<AudioChunk>,
    /// A block that was only partly written to the endpoint buffer.
    current: Option<(AudioChunk, usize)>,
    events: VecDeque<AudioEvent>,
    underruns: u64,
    /// At least one chunk has been submitted since the last start/flush.
    have_data: bool,
    in_underrun: bool,
}

impl Queue {
    fn new() -> Self {
        Self {
            blocks: VecDeque::with_capacity(QUEUE_BLOCKS),
            current: None,
            events: VecDeque::new(),
            underruns: 0,
            have_data: false,
            in_underrun: false,
        }
    }

    fn queued_blocks(&self) -> usize {
        self.blocks.len() + usize::from(self.current.is_some())
    }

    fn clear(&mut self) {
        self.blocks.clear();
        self.current = None;
        self.have_data = false;
        self.in_underrun = false;
    }

    fn push_event(&mut self, event: AudioEvent) {
        // The sink is polled every UI frame; keep a bounded backlog anyway.
        if self.events.len() < 64 {
            self.events.push_back(event);
        }
    }
}

struct Shared {
    queue: Mutex<Queue>,
    /// Serializes `GetBuffer`/`ReleaseBuffer` against `Start`/`Stop`/`Reset`.
    /// Lock order: `stream` before `queue`; the anchor is never held with
    /// `queue`.
    stream: Mutex<()>,
    /// `f32` bits, written by the player thread, read once per buffer.
    gain: AtomicU32,
    /// The render thread should pull when the event fires.
    running: AtomicBool,
    shutdown: AtomicBool,
    invalidated: AtomicBool,
}

impl Shared {
    fn new() -> Self {
        Self {
            queue: Mutex::new(Queue::new()),
            stream: Mutex::new(()),
            gain: AtomicU32::new(1.0f32.to_bits()),
            running: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            invalidated: AtomicBool::new(false),
        }
    }

    fn lock_queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock_stream(&self) -> MutexGuard<'_, ()> {
        self.stream.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn push_event(&self, event: AudioEvent) {
        self.lock_queue().push_event(event);
    }

    fn invalidate(&self) {
        self.invalidated.store(true, Ordering::SeqCst);
        self.running.store(false, Ordering::SeqCst);
        self.push_event(AudioEvent::DeviceInvalidated);
    }
}

#[derive(Clone, Copy, Default)]
struct Anchor {
    started: bool,
    running: bool,
    /// Track time at `clock_base`.
    track_base: Duration,
    /// `IAudioClock::GetPosition` value at the last re-anchor.
    clock_base: u64,
    /// Frozen position while paused.
    frozen: Option<Duration>,
}

pub struct WasapiSink {
    shared: Arc<Shared>,
    client: ComPtr<IAudioClient>,
    clock: ComPtr<IAudioClock>,
    /// `IAudioClock::GetFrequency`, measured as 8x the sample rate. Never
    /// assume it equals 44 100.
    frequency: u64,
    event: SendHandle,
    thread: Option<std::thread::JoinHandle<()>>,
    anchor: Mutex<Anchor>,
}

impl WasapiSink {
    pub fn new() -> Result<Self, AudioError> {
        ensure_com()?;

        // SAFETY: every call is on a COM-initialized thread and the HRESULT is
        // checked by the `Result` returned from the windows crate.
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|e| AudioError::DeviceUnavailable(e.to_string()))?;
            let device = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .map_err(|e| AudioError::DeviceUnavailable(e.to_string()))?;
            let client: IAudioClient = device
                .Activate(CLSCTX_ALL, None)
                .map_err(|e| AudioError::DeviceUnavailable(e.to_string()))?;

            let format = WAVEFORMATEX {
                wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
                nChannels: CHANNELS as u16,
                nSamplesPerSec: SOURCE_RATE,
                nAvgBytesPerSec: SOURCE_RATE * BLOCK_ALIGN as u32,
                nBlockAlign: BLOCK_ALIGN,
                wBitsPerSample: BYTES_PER_SAMPLE * 8,
                cbSize: 0,
            };
            let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    flags,
                    BUFFER_HNS,
                    0,
                    &format,
                    None,
                )
                .map_err(|e| AudioError::DeviceUnavailable(e.to_string()))?;

            let buffer_frames = client
                .GetBufferSize()
                .map_err(|e| AudioError::DeviceUnavailable(e.to_string()))?;
            let render: IAudioRenderClient = client
                .GetService()
                .map_err(|e| AudioError::Other(format!("IAudioRenderClient: {e}")))?;
            let clock: IAudioClock = client
                .GetService()
                .map_err(|e| AudioError::Other(format!("IAudioClock: {e}")))?;
            let frequency = clock
                .GetFrequency()
                .map_err(|e| AudioError::Other(format!("IAudioClock::GetFrequency: {e}")))?;
            if frequency == 0 {
                return Err(AudioError::Other(
                    "IAudioClock::GetFrequency returned 0".into(),
                ));
            }

            let device_id = endpoint_id(&device).unwrap_or_default();
            let event = CreateEventW(None, false, false, PCWSTR::null())
                .map_err(|e| AudioError::Other(format!("CreateEventW: {e}")))?;
            if let Err(e) = client.SetEventHandle(event) {
                let _ = CloseHandle(event);
                return Err(AudioError::Other(format!("SetEventHandle: {e}")));
            }

            let shared = Arc::new(Shared::new());
            let thread_client = ComPtr(client.clone());
            let thread_render = ComPtr(render);
            let thread_shared = Arc::clone(&shared);
            let thread_event = SendHandle(event);
            let spawned = std::thread::Builder::new()
                .name("wasapi-render".into())
                .spawn(move || {
                    render_loop(
                        thread_client,
                        thread_render,
                        thread_event,
                        thread_shared,
                        buffer_frames,
                        device_id,
                    );
                });
            let thread = match spawned {
                Ok(thread) => thread,
                Err(e) => {
                    let _ = CloseHandle(event);
                    return Err(AudioError::Other(format!("render thread: {e}")));
                }
            };

            Ok(Self {
                shared,
                client: ComPtr(client),
                clock: ComPtr(clock),
                frequency,
                event: SendHandle(event),
                thread: Some(thread),
                anchor: Mutex::new(Anchor::default()),
            })
        }
    }

    /// Number of underruns observed by the render loop.
    pub fn underruns(&self) -> u64 {
        self.shared.lock_queue().underruns
    }

    /// Discards queued audio and re-anchors the clock to `to` without rebuilding
    /// the endpoint.
    pub fn seek(&mut self, to: Duration) -> Result<(), AudioError> {
        self.reset_to(to)
    }

    fn reset_to(&mut self, base: Duration) -> Result<(), AudioError> {
        ensure_com()?;
        self.check_alive()?;
        self.shared.lock_queue().clear();

        let mut anchor = self.lock_anchor();
        if !anchor.started {
            return Ok(());
        }
        let was_running = anchor.running;
        let _stream = self.shared.lock_stream();
        let _ = unsafe { self.client.0.Stop() };
        unsafe { self.client.0.Reset() }.map_err(|e| self.report(e))?;
        let clock_base = self.clock_frames().unwrap_or(0);
        if was_running {
            unsafe { self.client.0.Start() }.map_err(|e| self.report(e))?;
        }
        anchor.track_base = base;
        anchor.clock_base = clock_base;
        anchor.frozen = if was_running { None } else { Some(base) };
        anchor.running = was_running;
        self.shared.running.store(was_running, Ordering::SeqCst);
        Ok(())
    }

    fn lock_anchor(&self) -> MutexGuard<'_, Anchor> {
        self.anchor.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn check_alive(&self) -> Result<(), AudioError> {
        if self.shared.invalidated.load(Ordering::SeqCst) {
            Err(AudioError::DeviceInvalidated)
        } else {
            Ok(())
        }
    }

    fn clock_frames(&self) -> Option<u64> {
        let mut position = 0u64;
        unsafe { self.clock.0.GetPosition(&mut position, None) }
            .ok()
            .map(|()| position)
    }

    fn position_locked(&self, anchor: &Anchor) -> Duration {
        if !anchor.started {
            return Duration::ZERO;
        }
        if let Some(frozen) = anchor.frozen {
            return frozen;
        }
        let frames = self.clock_frames().unwrap_or(anchor.clock_base);
        let delta = frames.saturating_sub(anchor.clock_base);
        anchor.track_base.saturating_add(Duration::from_secs_f64(
            delta as f64 / self.frequency as f64,
        ))
    }

    fn report(&self, error: windows::core::Error) -> AudioError {
        if is_device_lost(&error) {
            self.shared.invalidate();
            AudioError::DeviceInvalidated
        } else {
            AudioError::Other(format!("WASAPI: {error}"))
        }
    }

    /// Final teardown: stop the endpoint, wake and join the render thread.
    fn shutdown(&mut self) {
        self.stop();
        self.shared.shutdown.store(true, Ordering::SeqCst);
        let _ = unsafe { SetEvent(self.event.0) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// `stop` is a reversible endpoint stop: buffered audio is dropped and
/// `position` freezes, but the endpoint and render thread stay alive so
/// `resume` is cheap. `Drop` performs the final shutdown and joins the thread.
impl AudioSink for WasapiSink {
    fn pause(&mut self) {
        if ensure_com().is_err() {
            return;
        }
        let mut anchor = self.lock_anchor();
        if !anchor.started || !anchor.running {
            return;
        }
        let frozen = self.position_locked(&anchor);
        let _stream = self.shared.lock_stream();
        unsafe { self.client.0.Stop() }.ok();
        anchor.frozen = Some(frozen);
        anchor.running = false;
        self.shared.running.store(false, Ordering::SeqCst);
    }

    fn resume(&mut self) {
        if ensure_com().is_err() {
            return;
        }
        let mut anchor = self.lock_anchor();
        if !anchor.started || anchor.running {
            return;
        }
        let base = self.clock_frames().unwrap_or(anchor.clock_base);
        let _stream = self.shared.lock_stream();
        if unsafe { self.client.0.Start() }.is_err() {
            return;
        }
        anchor.track_base = anchor.frozen.unwrap_or(anchor.track_base);
        anchor.clock_base = base;
        anchor.frozen = None;
        anchor.running = true;
        self.shared.running.store(true, Ordering::SeqCst);
    }

    fn start(&mut self, spec: SourceSpec) -> Result<(), AudioError> {
        ensure_com()?;
        self.check_alive()?;
        if spec.sample_rate != SOURCE_RATE || spec.channels as usize != CHANNELS {
            tracing::warn!(
                sample_rate = spec.sample_rate,
                channels = spec.channels,
                "audio spec differs from the sink's 44.1 kHz stereo f32 source; \
                 WASAPI may resample"
            );
        }

        self.shared.lock_queue().clear();
        let mut anchor = self.lock_anchor();
        let _stream = self.shared.lock_stream();
        if anchor.started {
            let _ = unsafe { self.client.0.Stop() };
            unsafe { self.client.0.Reset() }.map_err(|e| self.report(e))?;
        }
        let clock_base = self.clock_frames().unwrap_or(0);
        unsafe { self.client.0.Start() }.map_err(|e| self.report(e))?;
        *anchor = Anchor {
            started: true,
            running: true,
            track_base: Duration::ZERO,
            clock_base,
            frozen: None,
        };
        self.shared.running.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn submit(&mut self, chunk: AudioChunk) -> Result<Option<AudioChunk>, AudioError> {
        self.check_alive()?;
        if chunk.is_empty() {
            return Ok(None);
        }
        let mut queue = self.shared.lock_queue();
        if queue.queued_blocks() >= QUEUE_BLOCKS {
            return Ok(Some(chunk));
        }
        queue.blocks.push_back(chunk);
        queue.have_data = true;
        queue.in_underrun = false;
        Ok(None)
    }

    fn flush(&mut self) -> Result<(), AudioError> {
        let frozen = {
            let anchor = self.lock_anchor();
            self.position_locked(&anchor)
        };
        self.reset_to(frozen)
    }

    fn set_gain(&mut self, gain: f32) {
        self.shared.gain.store(gain.to_bits(), Ordering::Relaxed);
    }

    fn position(&self) -> Duration {
        let _ = ensure_com();
        self.position_locked(&self.lock_anchor())
    }

    fn poll_event(&mut self) -> Option<AudioEvent> {
        self.shared.lock_queue().events.pop_front()
    }

    fn stop(&mut self) {
        let _ = ensure_com();
        {
            let mut anchor = self.lock_anchor();
            if anchor.started {
                let frozen = self.position_locked(&anchor);
                anchor.frozen = Some(frozen);
            }
            anchor.running = false;
        }
        self.shared.running.store(false, Ordering::SeqCst);
        let stream = self.shared.lock_stream();
        let _ = unsafe { self.client.0.Stop() };
        drop(stream);
        self.shared.lock_queue().clear();
    }
}

impl Drop for WasapiSink {
    fn drop(&mut self) {
        self.shutdown();
        let _ = unsafe { CloseHandle(self.event.0) };
    }
}

fn is_device_lost(error: &windows::core::Error) -> bool {
    error.code() == AUDCLNT_E_DEVICE_INVALIDATED || error.code() == AUDCLNT_E_SERVICE_NOT_RUNNING
}

fn render_loop(
    client: ComPtr<IAudioClient>,
    render: ComPtr<IAudioRenderClient>,
    event: SendHandle,
    shared: Arc<Shared>,
    buffer_frames: u32,
    mut device_id: String,
) {
    if ensure_com().is_err() {
        shared.invalidate();
        return;
    }

    // SAFETY: this thread initialized COM above; the enumerator lives on this
    // thread only and is used for the default-device change poll.
    let enumerator: Option<IMMDeviceEnumerator> =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok();
    let mut dead_waits = 0u32;
    let mut last_device_check = Instant::now();

    loop {
        if shared.shutdown.load(Ordering::SeqCst) {
            break;
        }
        let wait = unsafe { WaitForSingleObject(event.0, WAIT_MS) };
        if shared.shutdown.load(Ordering::SeqCst) {
            break;
        }
        if wait != WAIT_OBJECT_0 {
            if shared.running.load(Ordering::SeqCst) {
                dead_waits += 1;
                if dead_waits >= DEAD_WAITS {
                    tracing::warn!("WASAPI event stopped firing; invalidating sink");
                    shared.invalidate();
                    break;
                }
            }
            continue;
        }
        dead_waits = 0;

        if !shared.running.load(Ordering::SeqCst) {
            continue;
        }
        if let Err(error) = render_once(&client.0, &render.0, &shared, buffer_frames) {
            if is_device_lost(&error) {
                shared.invalidate();
            } else {
                tracing::warn!(%error, "WASAPI render failed; invalidating sink");
                shared.invalidate();
            }
            break;
        }

        if last_device_check.elapsed() >= DEVICE_CHECK_INTERVAL {
            last_device_check = Instant::now();
            if let Some(enumerator) = enumerator.as_ref() {
                check_default_device(enumerator, &mut device_id, &shared);
            }
        }
    }

    shared.running.store(false, Ordering::SeqCst);
    shared.push_event(AudioEvent::Closed);
}

fn render_once(
    client: &IAudioClient,
    render: &IAudioRenderClient,
    shared: &Shared,
    buffer_frames: u32,
) -> windows::core::Result<()> {
    let _stream = shared.lock_stream();
    // SAFETY: the client is initialized and running; the returned pointer is
    // valid for exactly `avail` frames until ReleaseBuffer.
    unsafe {
        let padding = client.GetCurrentPadding()?;
        let avail = buffer_frames.saturating_sub(padding);
        if avail == 0 {
            return Ok(());
        }
        let ptr = render.GetBuffer(avail)?;
        let dst = std::slice::from_raw_parts_mut(ptr as *mut f32, avail as usize * CHANNELS);
        let gain = f32::from_bits(shared.gain.load(Ordering::Relaxed));

        let mut queue = shared.lock_queue();
        let written = fill_from_queue(&mut queue, dst, gain);
        if (written as usize) < avail as usize {
            dst[written as usize * CHANNELS..].fill(0.0);
            if queue.have_data && !queue.in_underrun {
                queue.in_underrun = true;
                queue.underruns += 1;
                queue.push_event(AudioEvent::Underrun);
            }
        } else {
            queue.in_underrun = false;
        }
        drop(queue);

        let flags = if written == 0 {
            AUDCLNT_BUFFERFLAGS_SILENT.0 as u32
        } else {
            0
        };
        render.ReleaseBuffer(avail, flags)?;
    }
    Ok(())
}

/// Writes interleaved f32 x gain into `dst`; returns the number of frames
/// written. Partial blocks stay in the queue for the next event.
fn fill_from_queue(queue: &mut Queue, dst: &mut [f32], gain: f32) -> u32 {
    let avail = (dst.len() / CHANNELS) as u32;
    let mut written = 0u32;
    while written < avail {
        if queue.current.is_none() {
            let Some(block) = queue.blocks.pop_front() else {
                break;
            };
            if block.is_empty() {
                continue;
            }
            queue.current = Some((block, 0));
        }

        let finished;
        {
            let (block, offset) = queue.current.as_mut().expect("current block");
            let total_frames = block.len() / CHANNELS;
            let remaining = total_frames.saturating_sub(*offset);
            let frames = remaining.min((avail - written) as usize);
            if frames == 0 {
                finished = true;
            } else {
                let dst_start = written as usize * CHANNELS;
                let src_start = *offset * CHANNELS;
                for i in 0..frames * CHANNELS {
                    dst[dst_start + i] = block[src_start + i] * gain;
                }
                *offset += frames;
                written += frames as u32;
                finished = *offset == total_frames;
            }
        }
        if finished {
            queue.current = None;
        }
    }
    written
}

fn endpoint_id(device: &IMMDevice) -> Option<String> {
    // SAFETY: `GetId` returns a CoTaskMemAlloc'd string we copy and free.
    unsafe {
        let id = device.GetId().ok()?;
        let text = id.to_string().ok();
        CoTaskMemFree(Some(id.0 as *const core::ffi::c_void));
        text
    }
}

fn device_sample_rate(device: &IMMDevice) -> Option<u32> {
    // SAFETY: activate a fresh client for the mix format; the returned
    // WAVEFORMATEX is CoTaskMemAlloc'd. The struct is packed, so read the
    // field with `read_unaligned`.
    unsafe {
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
        let format = client.GetMixFormat().ok()?;
        let rate = std::ptr::addr_of!((*format).nSamplesPerSec).read_unaligned();
        CoTaskMemFree(Some(format as *const core::ffi::c_void));
        Some(rate)
    }
}

fn check_default_device(
    enumerator: &IMMDeviceEnumerator,
    current_id: &mut String,
    shared: &Shared,
) {
    // SAFETY: same MTA thread that created the enumerator.
    let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) };
    let Ok(device) = device else {
        return;
    };
    let Some(id) = endpoint_id(&device) else {
        return;
    };
    if id == *current_id {
        return;
    }
    *current_id = id;
    let sample_rate = device_sample_rate(&device).unwrap_or(SOURCE_RATE);
    shared.push_event(AudioEvent::DeviceChanged { sample_rate });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(frames: usize) -> AudioChunk {
        vec![0.5f32; frames * CHANNELS].into_boxed_slice()
    }

    #[test]
    fn sink_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<WasapiSink>();
    }

    #[test]
    fn fill_pulls_partial_blocks_in_order() {
        let mut queue = Queue::new();
        queue.have_data = true;
        queue.blocks.push_back(chunk(2));
        queue.blocks.push_back(chunk(3));
        let mut dst = vec![0.0f32; 4 * CHANNELS];

        assert_eq!(fill_from_queue(&mut queue, &mut dst, 0.5), 4);
        assert_eq!(dst[0], 0.25);
        assert_eq!(dst[3 * CHANNELS], 0.25);

        // One frame (from the second block) is still queued.
        assert_eq!(queue.queued_blocks(), 1);
        let mut rest = vec![0.0f32; 2 * CHANNELS];
        assert_eq!(fill_from_queue(&mut queue, &mut rest, 1.0), 1);
        assert_eq!(queue.queued_blocks(), 0);
        assert_eq!(rest[0], 0.5);
    }

    #[test]
    fn queue_caps_at_ten_blocks_and_flush_drops_them() {
        let mut queue = Queue::new();
        for _ in 0..QUEUE_BLOCKS {
            queue.blocks.push_back(chunk(1));
        }
        assert_eq!(queue.queued_blocks(), QUEUE_BLOCKS);
        queue.clear();
        assert_eq!(queue.queued_blocks(), 0);
        assert!(!queue.have_data);
    }

    #[test]
    fn empty_blocks_do_not_stall_the_fill() {
        let mut queue = Queue::new();
        queue.blocks.push_back(Vec::new().into_boxed_slice());
        queue.blocks.push_back(chunk(1));
        let mut dst = vec![0.0f32; CHANNELS];
        assert_eq!(fill_from_queue(&mut queue, &mut dst, 1.0), 1);
        assert_eq!(dst[0], 0.5);
    }

    /// Real-device smoke: one second of silence at gain 0.0, position must
    /// advance 1.0 +/- 0.1 s and no error event may be reported. Run with
    /// `cargo test -p music-platform -- --ignored wasapi_smoke --nocapture`.
    #[test]
    #[ignore = "requires a real render endpoint; plays 1 s of silence (gain 0.0)"]
    fn wasapi_smoke() {
        let mut sink = WasapiSink::new().expect("WASAPI sink (is a render endpoint present?)");
        sink.set_gain(0.0);
        sink.start(SourceSpec {
            sample_rate: SOURCE_RATE,
            channels: CHANNELS as u16,
            duration: Some(Duration::from_secs(1)),
        })
        .expect("start");

        // 1 s of stereo silence, fed in 2048-sample blocks as the queue drains.
        let frames = SOURCE_RATE as usize;
        let samples = vec![0.0f32; frames * CHANNELS];
        let mut offset = 0usize;
        let feed_start = Instant::now();
        while offset < samples.len() {
            let end = (offset + 2_048).min(samples.len());
            let block = samples[offset..end].to_vec().into_boxed_slice();
            match sink.submit(block).expect("submit") {
                None => offset = end,
                Some(_) => {
                    assert!(
                        feed_start.elapsed() < Duration::from_secs(5),
                        "queue never drained"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut position = sink.position();
        while position < Duration::from_millis(1_000) {
            assert!(
                Instant::now() < deadline,
                "position stalled at {position:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
            position = sink.position();
        }

        println!(
            "wasapi_smoke: position={:?} ({:.4} s), underruns={}",
            position,
            position.as_secs_f64(),
            sink.underruns()
        );
        assert!(
            (position.as_secs_f64() - 1.0).abs() <= 0.1,
            "position {position:?} outside 1.0 +/- 0.1 s"
        );

        let mut errors = Vec::new();
        while let Some(event) = sink.poll_event() {
            if matches!(
                event,
                AudioEvent::DeviceInvalidated | AudioEvent::DeviceChanged { .. }
            ) {
                errors.push(event);
            }
        }
        assert!(errors.is_empty(), "error events: {errors:?}");
        sink.stop();
    }
}
