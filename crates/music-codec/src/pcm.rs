//! Conversion from symphonia's typed audio buffers to interleaved `f32`.
//!
//! MP3 decodes to `f32` already, but the `AudioSource` contract is format-neutral, so every
//! standard sample format symphonia can produce is normalised here. Integer samples are mapped
//! onto `[-1.0, 1.0)` by dividing by the positive full-scale value; the unsigned formats are
//! first re-centred on zero. `f32` values are passed through unchanged (decoded MP3 can exceed
//! 1.0; clamping is a gain-stage concern, not a decoding one).

use symphonia::core::audio::sample::{i24, u24};
use symphonia::core::audio::{Audio, AudioBuffer, GenericAudioBufferRef};

/// Convert `buf` to interleaved `f32` in canonical channel order.
pub fn to_interleaved_f32(buf: &GenericAudioBufferRef<'_>) -> Vec<f32> {
    match buf {
        GenericAudioBufferRef::U8(b) => interleave(b, |s| (f32::from(s) - 128.0) / 128.0),
        GenericAudioBufferRef::U16(b) => interleave(b, |s| (f32::from(s) - 32_768.0) / 32_768.0),
        GenericAudioBufferRef::U24(b) => {
            interleave(b, |s: u24| (s.inner() as f32 - 8_388_608.0) / 8_388_608.0)
        }
        GenericAudioBufferRef::U32(b) => {
            interleave(b, |s| (s as f32 - 2_147_483_648.0) / 2_147_483_648.0)
        }
        GenericAudioBufferRef::S8(b) => interleave(b, |s| f32::from(s) / 128.0),
        GenericAudioBufferRef::S16(b) => interleave(b, |s| f32::from(s) / 32_768.0),
        GenericAudioBufferRef::S24(b) => interleave(b, |s: i24| s.inner() as f32 / 8_388_608.0),
        GenericAudioBufferRef::S32(b) => interleave(b, |s| s as f32 / 2_147_483_648.0),
        GenericAudioBufferRef::F32(b) => interleave(b, |s| s),
        GenericAudioBufferRef::F64(b) => interleave(b, |s| s as f32),
    }
}

fn interleave<S, F>(buf: &AudioBuffer<S>, convert: F) -> Vec<f32>
where
    S: symphonia::core::audio::sample::Sample,
    F: Fn(S) -> f32,
{
    let frames = buf.frames();
    let channels = buf.num_planes();
    let mut out = Vec::with_capacity(frames * channels);
    for frame in 0..frames {
        for channel in 0..channels {
            let plane = buf
                .plane(channel)
                .expect("channel index is within num_planes");
            out.push(convert(plane[frame]));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use symphonia::core::audio::sample::Sample;
    use symphonia::core::audio::{AudioBuffer, AudioMut, AudioSpec, Channels, Position};

    fn stereo_spec() -> AudioSpec {
        AudioSpec::new(
            44_100,
            Channels::Positioned(Position::FRONT_LEFT | Position::FRONT_RIGHT),
        )
    }

    fn one_frame<S: Sample>(samples: [S; 2]) -> AudioBuffer<S> {
        let mut buf = AudioBuffer::new(stereo_spec(), 1);
        buf.resize(1, &samples);
        buf
    }

    #[test]
    fn signed_16_bit_is_scaled_by_full_scale() {
        let buf = one_frame([i16::MIN, i16::MAX]);
        let out = to_interleaved_f32(&GenericAudioBufferRef::S16(&buf));
        assert_eq!(out, vec![-1.0, 32_767.0 / 32_768.0]);
    }

    #[test]
    fn signed_24_bit_is_scaled_by_full_scale() {
        let buf = one_frame([i24::MIN, i24::MAX]);
        let out = to_interleaved_f32(&GenericAudioBufferRef::S24(&buf));
        assert_eq!(out, vec![-1.0, 8_388_607.0 / 8_388_608.0]);
    }

    #[test]
    fn unsigned_8_bit_is_recentred() {
        let buf = one_frame([0u8, 255u8]);
        let out = to_interleaved_f32(&GenericAudioBufferRef::U8(&buf));
        assert_eq!(out, vec![-1.0, 127.0 / 128.0]);
    }

    #[test]
    fn interleaving_is_frame_major() {
        let mut buf = AudioBuffer::<i16>::new(stereo_spec(), 2);
        buf.resize(2, &[1, -1]);
        // Plane 0 is left, plane 1 is right.
        buf.plane_mut(0).unwrap()[1] = 3;
        buf.plane_mut(1).unwrap()[1] = -3;
        let out = to_interleaved_f32(&GenericAudioBufferRef::S16(&buf));
        assert_eq!(
            out,
            vec![
                1.0 / 32_768.0,
                -1.0 / 32_768.0,
                3.0 / 32_768.0,
                -3.0 / 32_768.0
            ]
        );
    }
}
