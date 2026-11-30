# music-rust — audio stack de-risking (symphonia + WASAPI shared mode)

Probe date: 2026-11-27. Timebox: 35 min (overran slightly; see "what was not proven").

Everything here was executed on the target machine. Numbers are measured, not estimated;
where something is from a header/doc and not measured it is labelled **[doc]**.

## 0. Environment (verified)

| item | value |
|---|---|
| OS | Windows 11 build 26200 x64 |
| rustc | 1.100.0 (0ef1bc386 2026-11-09), x86_64-pc-windows-msvc |
| cargo | 1.100.0 (3acc79c0c 2026-11-05) |
| test file | `D:\work\code\github\music-rust\raw\test2.mp3`, 4 210 431 B, ID3v2.4, no cover |
| probe workspace | `C:\Users\admin\AppData\Local\Temp\music-rust-probe\audio` |
| default render endpoint | mix format **48 000 Hz, 2 ch, 32-bit, wFormatTag=65534 (EXTENSIBLE)** |
| device period | default 100 000 hns (10.0 ms), min 30 000 hns (3.0 ms) |

Nothing in `D:\work\code\github\music-rust` was modified. The probe is
`#![windows_subsystem = "windows"]` (no console ever) and opened no window.

## 1. Crates and versions

Locked by `Cargo.lock` in the probe:

```toml
[package]
name = "probe"
version = "0.1.0"
edition = "2021"

[dependencies]
symphonia = { version = "0.6.1", default-features = false, features = ["mp3", "id3v2", "id3v1"] }
id3 = "1.17.4"
windows = { version = "0.62.2", features = [
    "Win32_Foundation",
    "Win32_System_Com",
    "Win32_System_Variant",
    "Win32_Media_Audio",
    "Win32_System_Threading",
    "Win32_System_ProcessStatus",
] }

[profile.release]
debug = false
```

Resolved: `symphonia 0.6.1`, `symphonia-core 0.6.1`, `symphonia-bundle-mp3 0.6.1`,
`symphonia-metadata 0.6.1`, `id3 1.17.4`, `windows 0.62.2`, `windows-core 0.62.2`.

### GOTCHA #1 — MP3 is NOT a default feature in symphonia 0.6

`default = [opt-simd, all-meta, adpcm, flac, mkv, ogg, pcm, vorbis, wav]`.

There is no `mp3` in that list (0.5 had it). Without `features = ["mp3"]` you get a clean
compile and a runtime `unsupported format` on every MP3. Use
`features = ["mp3", "id3v2", "id3v1"]` and `default-features = false` for the smallest build
(add `all-meta` if you also want APE/Vorbis comments).

### GOTCHA #2 — symphonia 0.6 is a big API break vs 0.5

| 0.5 | 0.6.1 |
|---|---|
| `symphonia::core::probe::Hint` | `symphonia::core::formats::probe::Hint` |
| `probe.format(hint, mss, fmt, meta)` | `probe.probe(hint, mss, fmt, meta)` |
| `Hint::with_extension` returns `Self` | takes `&mut self`, returns `&mut Self` → declare `let mut hint` |
| `track.codec_params: CodecParameters` (struct) | `Option<CodecParameters>` **enum** (`Audio`/`Video`/`Subtitle`) |
| `params.sample_rate: u32` | `params.sample_rate: Option<u32>` |
| `params.channels: Option<Channels>` | `params.channels: Option<Channels>` (same) |
| `reader.next_packet() -> Result<Packet>` | `-> Result<Option<Packet>>` (`Ok(None)` = EOF) |
| `AudioBufferRef` | `GenericAudioBufferRef` |
| `decoder.decode(&packet)?` → `AudioBufferRef` | → `GenericAudioBufferRef<'_>` |
| `reader.metadata() -> Option<Metadata>` | `-> Metadata<'_>` with `.current() -> Option<&MetadataRevision>` |
| `revision.tags()` (Vec) | `revision.media.tags` (**field**) + `.media.visuals` |
| `StandardTagKey::TrackTitle` | `StandardTag::TrackTitle(Arc<String>)` |
| `codecs.make(&params, &opts)` | `make_audio_decoder(&params, &AudioDecoderOptions::default())` |

`FormatReader::metadata()` returning `Metadata<'_>` instead of `Option` is easy to miss:
`if let Some(rev) = reader.metadata().current()`.

## 2. symphonia — track parameters, decode, seek

### 2.1 What it reports for `raw/test2.mp3`

```
format: mp3 (MPEG Audio Layer 3 Native)          probe = 0.359 ms
audio: 44100 Hz, 2 ch, bits_per_sample = None (0), time_base = 1/44100
reported duration: 262.743 s   num_frames = 11 586 958   delay = 1105   padding = 1057
decoded (full file): 11 586 958 frames = 262.743 s in 0.248 s => 1059.8x realtime
                     (56.6 ms of CPU per 60 s of audio), peak = 1.0572, 0 packet errors
duration error: -0.000 s (-0.00 %)
metadata (id3v2): TIT2 = 一如年少模样, TPE1 = 陈鸿宇, TALB = 一如年少模样, TSSE = Lavf58.76.100
```

Notes:
* 262.743 s = 4:22.74. The Xing/Info frame carries `num_frames`, so duration is exact and
  `num_frames` is already **delay- and padding-corrected** (LAME gapless: 1105 + 1057 frames
  trimmed). Trust `track.duration` over `num_frames / sample_rate` when they disagree.
* `bits_per_sample` is `None` for MP3 (it is a lossy codec; there is no intrinsic bit depth).
  Do not use it to pick the WASAPI format — always feed f32.
* Peak 1.0572 > 1.0: decoded MP3 **can exceed full scale**. If you ever apply gain > 0 you must
  clamp; at gain 0.0 it is irrelevant.
* 1060x realtime on one core for stereo 44.1 k. Decoding is ~0.1 % of one core in steady state.

### 2.2 Duration for VBR without Xing/VBRI

Read from `symphonia-bundle-mp3-0.6.1/src/demuxer.rs` (lines 431-476):

1. Try Xing/Info tag in the first frame → `num_frames = xing_frames * 1152 - delay - padding`.
2. Else try a VBRI tag → same arithmetic.
3. Else, **if and only if the source is seekable**, "estimate duration from bitrate":
   `estimate_num_mpeg_frames()` walks the file assuming the *first frame's* bitrate holds for
   the whole file, then multiplies by 1152.

Consequence: for a **VBR file with no Xing header the reported duration is wrong**, roughly by
the ratio of the mean bitrate to the first frame's bitrate. Nothing in the API tells you the
number is an estimate. symphonia does **not** scan all frames.

Practical rule for the player:
* Treat `track.duration` as authoritative only if a Xing/VBRI tag was present. You cannot see
  that flag through the public API, so either
  (a) accept the estimate and let the position clock correct itself at EOF, or
  (b) if exact duration matters (progress bar, "remaining"), walk packets once with
  `next_packet()` only (no decode) and count `dur`, which costs a full file read but no DSP.
  On this file a full *decode* pass is 0.25 s; a demux-only pass is faster still.
* `mss.is_seekable()` is what gates the estimate, so streaming/non-seekable sources report
  `duration = None` rather than a wrong number. Handle `None` in the UI.

### 2.3 Probe + decode skeleton (compiles against 0.6.1)

```rust
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::codecs::CodecParameters;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::default::{get_codecs, get_probe};

let file = std::fs::File::open(path)?;
let mss = MediaSourceStream::new(Box::new(file), Default::default());

let mut hint = Hint::new();          // NB: with_extension takes &mut self in 0.6
hint.with_extension("mp3");

let mut format = get_probe().probe(
    &hint, mss, FormatOptions::default(), MetadataOptions::default(),
)?;

let track = format.first_track(TrackType::Audio).ok_or("no audio")?;
let track_id = track.id;
let params = match track.codec_params.as_ref() {
    Some(CodecParameters::Audio(a)) => a.clone(),
    _ => return Err("not audio".into()),
};
let sample_rate = params.sample_rate.unwrap_or(44_100);
let channels    = params.channels.as_ref().map(|c| c.count()).unwrap_or(2);

// duration in seconds, if the container/track provided one
let duration_s = match (track.time_base, track.duration) {
    (Some(tb), Some(d)) => tb.calc_duration(d).map(|t| t.as_secs_f64()),
    _ => None,
};

let mut dec = get_codecs()
    .make_audio_decoder(&params, &AudioDecoderOptions::default())?;

let mut interleaved: Vec<f32> = Vec::new();
loop {
    match format.next_packet() {
        Ok(Some(pkt)) => {
            if pkt.track_id != track_id { continue; }
            match dec.decode(&pkt) {
                Ok(buf) => {
                    interleaved.clear();
                    buf.copy_to_vec_interleaved(&mut interleaved); // always f32, always interleaved
                    // buf.frames() == interleaved.len() / channels
                }
                Err(Error::DecodeError(_)) => continue,   // skip a bad frame, keep going
                Err(e) => return Err(e.into()),
            }
        }
        Ok(None) => break,                 // EOF (0.6: Option)
        Err(Error::ResetRequired) => break, // re-probe / rebuild decoder in a real player
        Err(e) => return Err(e.into()),
    }
}
```

`copy_to_vec_interleaved::<f32>` does sample-format conversion for you (MP3 decodes to f32
already, so it is a memcpy in practice). `buf.frames()`, `buf.spec().rate()`,
`buf.spec().channels().count()` are the other accessors you need.

### 2.4 Seek semantics (`SeekTo`, `SeekMode`)

0.6 signature:

```rust
fn seek(&mut self, mode: SeekMode, to: SeekTo) -> Result<SeekedTo>;

pub enum SeekTo {
    Time { time: Time, track_id: Option<u32> },
    Timestamp { ts: Timestamp, track_id: u32 },
}
pub struct SeekedTo { pub track_id: u32, pub required_ts: Timestamp, pub actual_ts: Timestamp }
pub enum SeekMode { Coarse, Accurate }
```

Measured on test2.mp3, seeking to 30.000 s:

```
Accurate -> required_ts=1323000 actual_ts=1321391 => 29.9635 s (delta -36.5 ms)
Coarse   -> required_ts=1323000 actual_ts=1321391 => 29.9635 s (delta -36.5 ms)
```

Truths to design around:
* **`FormatReader::seek` is never sample-accurate.** The doc comment says it plainly: the
  reader can only seek to the nearest *packet*; a decoder must then decode-and-discard to the
  exact frame. Here the packet boundary is 1609 frames = 36.5 ms early (MP3 granules are 1152
  samples, so you land up to ~26 ms + decoder delay before the target).
* `Accurate` guarantees `actual_ts <= required_ts`. `Coarse` may overshoot; for MP3 symphonia
  has no faster coarse path, so **both modes produced identical results** — do not pay for a
  second code path expecting different behaviour.
* The returned `actual_ts` is the *packet* timestamp, not where the decoder's first output
  frame sits (MP3 has 529 samples of decoder delay). Sample-exact seek = seek Accurate, then
  `skip = (target_ts - actual_ts)` frames, decode and throw away `skip` frames, and also
  account for the codec delay via `track.delay`.
* `Time::try_from_secs_f64(30.0).unwrap()` is the ergonomic constructor; `Time` is
  seconds+nanos, `Timestamp` is i64 ticks in the track timebase (`1/44100` for MP3).
* **After any successful seek you must call `decoder.reset()`** — the trait doc says decoder
  state is invalidated.

## 3. Metadata: symphonia vs the `id3` crate

Fixtures were generated byte-by-byte (so the encodings are guaranteed, not whatever an encoder
felt like writing) plus a 200-file corpus (4 variants × 50, 131 KB each).

### 3.1 Semantics

| fixture | symphonia `probe()` metadata | `id3::Tag::read_from_path` |
|---|---|---|
| v2.4, UTF-8 (`v24_utf8.mp3`) | TIT2/TPE1/TALB all correct, Chinese intact | title/artist/album all correct, 3 frames |
| v2.3, **UTF-16 + BOM** (`v23_utf16.mp3`) | correct, Chinese intact | correct, Chinese intact |
| no ID3 at all (`noid3.mp3`) | `Ok`, zero tags (format still parsed) | `Err(NoTag)` — you must treat as "no tags", not "corrupt" |
| malformed tag (`malformed.mp3`) | **`Err(unexpected end of file)` — the whole probe fails, no track at all** | `Err(StringDecoding)` |
| empty tag, size 0 (`emptytag.mp3`) | `Ok`, zero tags | `Ok`, all fields `None`, 0 frames |

Key asymmetries:
* symphonia folds tag reading into probing, so a malformed ID3 tag **kills format probing**
  and you lose the audio track too. For a library scanner that is a bad failure mode: one
  corrupt tag = one unplayable-looking file.
* The `id3` crate fails only the tag read; you can still play the file. `NoTag` vs `StringDecoding`
  are distinct `id3::Error` variants, so you can distinguish "untagged" from "corrupt".
* Both handle UTF-16 with BOM and v2.3/v2.4 correctly (this is the case that usually breaks).
* symphonia exposes IDs as raw keys (`TIT2`) plus an optional typed `StandardTag`
  (`StandardTag::TrackTitle(Arc<String>)`); the `id3` crate gives `title()/artist()/album()`
  directly via `TagLike`. symphonia's `TALB` on test2.mp3 maps to `Album`, but note the file
  itself has album == title, so do not use it to sanity-check the mapping.

### 3.2 Timing (200 files, warm-ish cache, same process, sequential)

```
symphonia probe : total=17.2 ms  mean=0.086 ms  p50=0.081  p95=0.116  max=0.208  ok=150/200
id3 crate       : total=13.4 ms  mean=0.067 ms  p50=0.063  p95=0.085  max=0.304  ok=100/200
```

(`ok` counts differ by design: `id3` returns `Err(NoTag)` for the 50 tagless files and
`Err` for the 50 malformed ones; symphonia returns `Ok` for tagless but `Err` for malformed,
so neither is "better" on the count alone — see 3.1.)

Extrapolated: 5 000 files ≈ **0.43 s** (symphonia) vs **0.34 s** (id3) of pure parse time.
Both are irrelevant next to disk I/O; do not choose on speed.

### 3.3 Recommendation for 5 000 files

**Use the `id3` crate for the library index, and symphonia only for playback.**

Why:
1. **Failure isolation.** A malformed tag must not cost you the track. With `id3` you still get
   a playable file and can show "Unknown artist"; with symphonia's probe you get `Err` and no
   `FormatReader` at all, so you would have to retry the probe with ID3 parsing disabled
   (possible via `MetadataOptions`, but then you are maintaining two probe paths).
2. **Typed access.** `title()/artist()/album()` + `TagLike` beat matching on `StandardTag`
   variants and unwrapping `Arc<String>`.
3. **Explicit "no tag" signal** (`Error::NoTag`) instead of an empty tag list that is
   indistinguishable from a tag with only unknown frames.
4. It is marginally faster and does not pull the container parser into the scanner.

Keep symphonia for: format/codec/duration probing at play time, and anything where you need
embedded art (`id3` can decode pictures with the default `decode_picture` feature, but for a
low-memory player prefer to read art lazily/out-of-process).

If you want one dependency only, symphonia's metadata is acceptable **provided** you wrap
`probe()` in a retry with `MetadataOptions` that skips ID3 on error; that retry is the cost.

## 4. WASAPI shared mode (windows 0.62.2)

### 4.1 Init recipe that was measured to work

Device mix format is 48 kHz while the file is 44.1 kHz — this is exactly the case that needs
`AUTOCONVERTPCM`. Flags used:

```rust
let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM      // 0x8000_0000
          | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY // 0x0800_0000
          | AUDCLNT_STREAMFLAGS_EVENTCALLBACK;      // 0x0004_0000
```

```rust
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioClient, IAudioClock, IAudioRenderClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

unsafe {
    CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;                       // MTA, see §5

    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
    let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;

    // Source format we want to feed: 44.1 kHz stereo f32.
    let block = 2u16 * 4;                       // channels * bytes/sample
    let src = WAVEFORMATEX {
        wFormatTag: 3,                          // WAVE_FORMAT_IEEE_FLOAT
        nChannels: 2,
        nSamplesPerSec: 44_100,
        nAvgBytesPerSec: 44_100 * block as u32,
        nBlockAlign: block,
        wBitsPerSample: 32,
        cbSize: 0,
    };

    // hnsBufferDuration = 200_000 (20 ms). 0 would mean "use the device period" (10 ms here).
    client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 200_000, 0, &src, None)?;

    let buf_frames  = client.GetBufferSize()?;      // 1036 frames => 23.5 ms at 44.1 kHz
    let stream_lat  = client.GetStreamLatency()?;   // 0 hns on this endpoint (see §4.3)
    let render: IAudioRenderClient = client.GetService()?;
    let clock:  IAudioClock        = client.GetService()?;

    let ev = CreateEventW(None, false, false, PCWSTR::null())?;  // auto-reset, non-signalled
    client.SetEventHandle(ev)?;
}
```

`Initialize` takes 6 args in windows 0.62:
`(sharemode, streamflags, hnsbufferduration, hnsperiodicity, pformat: *const WAVEFORMATEX, audiosessionguid: Option<*const GUID>)`.
In shared mode `hnsperiodicity` **must be 0**.

### 4.2 Event-driven render loop with f32 frames

```rust
client.Start()?;                        // resume == Start after a Stop
let mut written: u64 = 0;
loop {
    if WaitForSingleObject(ev, 500) != WAIT_OBJECT_0 { break; }   // 500 ms => device pulled

    let pad   = client.GetCurrentPadding()?;          // frames already queued, unplayed
    let avail = buf_frames.saturating_sub(pad);       // space we may fill now
    if avail == 0 { continue; }

    let p = render.GetBuffer(avail)?;                 // *mut u8, valid for `avail` frames
    let dst = std::slice::from_raw_parts_mut(p as *mut f32, avail as usize * 2);
    // fill dst with interleaved f32 (2 ch); then:
    render.ReleaseBuffer(avail, 0)?;                  // flags: 0, or AUDCLNT_BUFFERFLAGS_SILENT
    written += avail as u64;
}
client.Stop()?;                          // pause
```

* `GetBuffer(n)` is valid for exactly `n` frames = `n * nBlockAlign` bytes. Never write fewer
  than you pass to `ReleaseBuffer`, never pass more than you got.
* `AUDCLNT_BUFFERFLAGS_SILENT` (2) as the `ReleaseBuffer` flag lets you release a buffer
  without touching its contents. For this probe the requirement was "gain 0.0", so samples
  were written explicitly (multiplied by `black_box(0.0f32)` to keep the work real); in
  production `SILENT` is cheaper when you genuinely have nothing to play.
* Pause/resume is `Stop`/`Start` on `IAudioClient`. `Stop` leaves the endpoint buffer queued;
  call `Reset()` if you want to discard it (seek/discontinuity).
* Do **not** sleep in the loop; the event is the clock. A 500 ms wait timeout is the watchdog
  for a dead device.

### 4.3 Measured buffer/latency

```
requested period          : 20.0 ms (200_000 hns)
GetBufferSize()           : 1036 frames = 23.5 ms @ 44.1 kHz
GetStreamLatency()        : 0 hns            <-- yes, zero
device period (default)   : 10.0 ms; min 3.0 ms
```

`GetBufferSize` came back 1036, not 882 (= 20 ms), because the engine rounds the period up to
its own quantum and the shared-mode buffer is sized in the *engine* clock (48 kHz): 1036
frames at 44.1 k = 1128 frames at 48 k, which is the engine's 20 ms quantum + rounding. Budget
for one buffer of latency (~23.5 ms), plus the endpoint's own buffering, plus one period of
the SRC.

## 5. Threading and COM

* **Yes, the render thread needs its own `CoInitializeEx`** if it is not the thread that
  created the device. COM apartment state is per-thread; an `IAudioClient` created on thread A
  and used from thread B without `CoInitializeEx` on B gives `CO_E_NOTINITIALIZED`
  (0x800401F0) or RPC_E_WRONG_THREAD-style failures. The probe calls
  `CoInitializeEx(None, COINIT_MULTITHREADED)` at the top of both the negotiation path and the
  render path.
* **Use MTA (`COINIT_MULTITHREADED`), not STA.** WASAPI objects are free-threaded; MTA avoids
  a message pump (an STA thread that never pumps deadlocks marshalled calls). The probe ran
  MTA and called `IAudioRenderClient` from a different thread than the one that created the
  client with no marshalling, which only works in MTA.
* `CoUninitialize()` must be called once per successful `CoInitializeEx` on that thread; the
  probe leaks it deliberately because the process exits.
* Practical shape for the player: **one dedicated render thread** that (a) CoInitializeEx(MTA),
  (b) opens device+client, (c) owns the event loop; a **separate decode thread** pushes
  interleaved f32 into a ring buffer. Do not create/destroy the client per track — reuse it and
  `Stop`/`Reset`/`Start`.
* Buffer alignment: `GetBuffer` returns a pointer that is aligned for `f32` (the engine writes
  WAVEFORMATEXTENSIBLE float data at 4-byte alignment and in practice 16-byte). Still, do not
  assume more than 4-byte alignment: use `from_raw_parts_mut::<f32>` (requires only align_of::<f32>())
  and never `align_to`. Size constraint is `n * nBlockAlign` bytes with `nBlockAlign = 8` for
  2ch f32; the count must be **≤ `buf_frames - GetCurrentPadding()`** and the whole thing must
  be released in one `ReleaseBuffer` call (partial release is `AUDCLNT_E_OUT_OF_ORDER` 0x88890007).
* `AUDCLNT_BUFFERFLAGS_*` are `ReleaseBuffer` flags (u32), not `GetBuffer` arguments:
  `DATA_DISCONTINUITY` (1), `SILENT` (2), `TIMESTAMP_ERROR` (4). `TIMESTAMP_ERROR` only
  appears via `IAudioClient3`/`GetBuffer2`-style APIs and is informational.

## 6. Measured: memory, CPU, position clock

Probe: decode 3.2 s of test2.mp3 into interleaved f32 on a worker thread, then feed WASAPI at
gain 0.0 for 3 s, event-driven, 20 ms requested period. Three runs.

```
run 1: buffer 1036 fr (23.5 ms) | played 3.006 s | written 133777 fr (3.033 s)
       IAudioClock freq=352800 pos=1061928 (3.0100 s) | render CPU 0.52 % | private WS median 2 609 152 B (2.49 MB)
run 2: buffer 1036 fr           | played 3.006 s | written 133336 fr (3.023 s)
       IAudioClock freq=352800 pos=1058400 (3.0000 s) | render CPU 0.00 % | private WS median 2 564 096 B (2.45 MB)
run 3: buffer 1036 fr           | played 3.002 s | written 133336 fr (3.023 s)
       IAudioClock freq=352800 pos=1058400 (3.0000 s) | render CPU 0.00 % | private WS median 2 621 440 B (2.50 MB)
```

* **Private working set: 2.45–2.50 MB, median 2.49 MB** for the whole probe process during
  playback. Of that, 1.08 MB is the decoded 3.2 s f32 buffer itself, so the bare
  decode+WASAPI shell is ≈1.4 MB. Private WS grew by only ~20 KB going from idle to playing —
  WASAPI shared mode does not add a meaningful private footprint.
* **CPU:** render thread 0.00–0.52 % of one core (it wakes ~43 times/s and memcpys zeros;
  the 0.52 % sample is the first-run page-fault noise). Decode: 3.6 ms of CPU for 3.2 s of
  audio = **0.11 %** of one core, consistent with the 1060x-realtime full-file number.
  Combined steady state ≈ **0.1–0.6 % of one core** for 44.1 k stereo.
* Decode of 3.2 s took **3.6 ms**, i.e. the decode thread is idle ~99.9 % of the time; a
  decode thread that wakes on a ring-buffer low-water mark is the right design.

## 7. Position clock — `IAudioClock::GetPosition` wins, with a trap

Measured, at `Stop()` after ~3 s:

| | value | in seconds |
|---|---|---|
| frames written to endpoint buffer ÷ 44100 | 133336 | **3.0235** |
| `IAudioClock::GetPosition()` ÷ `GetFrequency()` | 1058400 ÷ 352800 | **3.0000** |
| wall clock | | 3.002 |

**GOTCHA #3 — `GetFrequency()` is not the sample rate.** It returned **352 800 = 8 × 44 100**
on this endpoint with 44.1 k→48 k autoconvert. Dividing position by 44 100 (the "obvious"
thing) gives 24.0 s instead of 3.0 s — a 21-second error that looks like a working clock.
Always `pos as f64 / freq as f64`; never assume `freq == sample_rate`, and never hardcode
48 000 either.

**Recommendation: use `IAudioClock::GetPosition() / GetFrequency()` as the playout clock.**
Reasons, all measured above:

1. **Frames-written is structurally ahead of playout by exactly one buffer.** 3.0235 − 3.0000
   = 23.5 ms = one `GetBufferSize()` buffer. Every frame you `ReleaseBuffer` is counted
   *before* the DAC sees it, so a frames-written clock is always "what I have queued", not
   "what the user hears". The offset is not constant — it moves when the engine's padding
   varies — so you cannot subtract a fixed constant.
2. `GetPosition` matched wall clock to ~2 ms over 3 s (0.07 %), which is the accuracy you want
   for a progress bar and for lyric/subtitle sync.
3. It keeps working across `Stop`/`Start` (position does not reset on Stop; `Reset()` discards
   the buffer and the position restarts from the discontinuity).

Design:
* Maintain `anchor = (clock_seconds, track_seconds)` at each Start/seek. Position =
  `track_anchor + (clock_now - clock_anchor)`.
* Poll the clock at UI rate (~10–20 Hz) on the UI thread; do **not** derive position from the
  render loop's frame counter.
* On `AUDCLNT_E_DEVICE_INVALIDATED`, re-open the client and re-anchor — do not try to
  preserve the sub-second offset.
* `IAudioClock::GetPosition` also returns the QPC timestamp; that is only useful if you need
  to correlate with `QueryPerformanceCounter` for A/V sync. Not needed for an MP3 player.

## 8. Failure modes (measured where possible)

| failure | how it surfaces | measured evidence / handling |
|---|---|---|
| **No default render device** | `IMMDeviceEnumerator::GetDefaultAudioEndpoint` returns `Err`; HRESULT is `0x80070490` (ERROR_NOT_FOUND) **[doc]** | Not reproducible without disabling the endpoint. Treat as "no output device": show a banner, keep decoding, retry on `IMMNotificationClient::OnDefaultDeviceChanged`. `GetDefaultAudioEndpoint` does **not** fall back to another endpoint. |
| **Device format rejection** | `IAudioClient::Initialize` → `AUDCLNT_E_UNSUPPORTED_FORMAT` **0x88890008**, or `IsFormatSupported` → `S_FALSE` + a closest-match `WAVEFORMATEX` you must `CoTaskMemFree` | Measured: `IsFormatSupported(SHARED, 44.1k/2ch/f32)` returned **S_OK** on this machine because the engine resamples for shared streams; exclusive mode at any format returned **0x88890008**. Recipe: always request 44.1k/2ch/f32 **with** `AUTOCONVERTPCM|SRC_DEFAULT_QUALITY`; if Initialize still fails, fall back to the device mix format from `GetMixFormat()` and do your own conversion. |
| **Endpoint invalidated mid-play** (`AUDCLNT_E_DEVICE_INVALIDATED` **0x88890004**) | any of `GetCurrentPadding`, `GetBuffer`, `ReleaseBuffer`, `GetPosition` returns it; `WaitForSingleObject` may also stop signalling | Not reproducible here without unplugging. Handle: on 0x88890004, break the loop, `Stop()`+release all interfaces, re-enumerate, rebuild the client, re-anchor the clock, resume from the current track position. Also subscribe to `IMMNotificationClient` (`OnDefaultDeviceChanged`, `OnDeviceRemoved`) so the UI reacts without waiting for an audio call to fail. |
| **Exclusive-mode app holding the device** | `AUDCLNT_E_DEVICE_IN_USE` **0x8889000A** when you ask for exclusive; a *shared* stream is unaffected (the engine mixes) | Measured: on this endpoint exclusive is not even *supported* — `IsFormatSupported(EXCLUSIVE, 48k/2ch/16bit)` and `(…/32bit)` both returned **0x88890008**, and `Initialize(EXCLUSIVE, …)` likewise. So "another app holds it exclusively" cannot happen on this machine; your shared stream will simply mix with whatever is playing. Design for 0x8889000A anyway (other machines) and treat it as "retry later / stay shared". |
| **Re-initializing an already initialized client** | **0x88890002** `AUDCLNT_E_ALREADY_INITIALIZED` | Hit this for real during the probe (reused one `IAudioClient` for two Initialize calls). One `Initialize` per client: `Activate` a fresh client for every new format. |
| Device pulled while idle / service stopped | `AUDCLNT_E_SERVICE_NOT_RUNNING` **0x88890010** | Same recovery as invalidation. |
| Buffer size rejected | `AUDCLNT_E_BUFFER_SIZE_ERROR` **0x88890016**, `…_NOT_ALIGNED` **0x88890019** | Only when you pass a non-zero `hnsPeriodicity` or an unaligned exclusive buffer. Passing `hnsPeriodicity = 0` in shared mode and letting the engine size the buffer avoids both. |
| Out-of-order release | `AUDCLNT_E_OUT_OF_ORDER` **0x88890007** | Caused by `ReleaseBuffer(n)` with `n` ≠ the `n` passed to `GetBuffer`, or two releases without an intervening Get. |

All HRESULT values above were read from `windows-0.62.2`'s
`Win32/Media/Audio/mod.rs` (lines ~1452-1484); the `0x88890008` / `0x88890002` ones were also
observed live.

## 9. Gotcha list (the short version)

1. symphonia 0.6.1: **MP3 is not in default features**.
2. symphonia 0.6: `probe()` not `format()`, `Hint` moved, `next_packet()` → `Option`,
   `GenericAudioBufferRef`, `codec_params` is an `Option<enum>`, `media.tags` is a field.
3. `Hint::with_extension` takes `&mut self` in 0.6 → `let mut hint`.
4. symphonia's probe **fails the whole file on a malformed ID3 tag** → use the `id3` crate
   for library scanning.
5. `id3` returns `Err(NoTag)` for untagged files — that is not corruption.
6. `id3` writes all text frames as UTF-8 **even for v2.3** (spec says v2.3 is Latin-1/UTF-16).
   Reading is fine; if you ever write v2.3 tags for third-party players, expect some to
   mis-render them.
7. MP3 `bits_per_sample` is `None`; decoded peaks can exceed 1.0.
8. VBR without Xing/VBRI gets a **bitrate estimate** for duration, silently.
9. `seek` is packet-accurate at best: 36.5 ms early here, both `Accurate` and `Coarse`.
   Sample-accurate = decode and discard. `decoder.reset()` after every seek.
10. WASAPI: one `Initialize` per `IAudioClient` (0x88890002 otherwise).
11. `GetFrequency()` ≠ sample rate — 352 800 here. Divide by the reported frequency.
12. Frames-written is ahead of playout by one buffer (23.5 ms).
13. `GetStreamLatency()` returned **0**, which is not "zero latency" — budget one buffer plus
    the endpoint's own buffering.
14. Shared mode `hnsPeriodicity` must be 0; `Initialize` takes 6 args in windows 0.62.
15. `GetMixFormat` returns a `CoTaskMemAlloc`'d pointer — `CoTaskMemFree` it.
16. `WAVEFORMATEX` is `#[repr(C, packed(1))]` in windows 0.62: you cannot take a reference to
    its fields (E0793 "reference to field of packed struct is unaligned"). Copy to locals
    before `format!`.
17. `IsFormatSupported` with `ppclosestmatch = None` returns `E_POINTER` (0x80004003), not a
    format verdict. Pass a `*mut *mut WAVEFORMATEX`.

## 10. What was not proven (honest gaps)

* Device removal / invalidation was **not** exercised (would require unplugging or disabling
  the endpoint). The 0x88890004 path is from headers + the documented contract.
* "Default device missing" is **[doc]** (0x80070490); not reproducible without disabling audio.
* Exclusive mode could not be obtained at all on this endpoint (0x88890008 for 16-bit and
  32-bit at 48 kHz), so "another app holds it exclusively" is untested rather than disproven.
  `AUDCLNT_E_DEVICE_IN_USE` handling is therefore untested code.
* VBR-without-Xing duration error was derived from the demuxer source, not measured on a
  synthetic VBR file (no LAME/ffmpeg on this machine to produce one). The code path and its
  consequence are certain; the magnitude is not.
* Memory numbers are for the probe process (2.5 MB), not a full player with UI, playlist and
  artwork cache. They are a floor, not a target.

## 11. Probe source layout

```
C:\Users\admin\AppData\Local\Temp\music-rust-probe\audio\
  Cargo.toml
  src\main.rs      # modes: info | gen | meta | negotiate | wasapi ; corpus generation
  src\dec.rs       # symphonia probe/decode/seek + metadata dump
  src\wasapi.rs    # negotiation probes + event-driven 3 s silent render + measurement
  target\release\probe.exe
  info.log  meta.log  neg.log  w.log  w1.log  w2.log
```

Run (the binary is `windows_subsystem = "windows"`, so results go to the log file, never to a
console):

```
probe.exe info      D:\...\test2.mp3  info.log
probe.exe gen       corpus            gen.log
probe.exe meta      corpus\corpus     meta.log
probe.exe negotiate x                 neg.log
probe.exe wasapi    D:\...\test2.mp3  w.log
```

No process was left running; all probes exit on their own within 3.1 s.
