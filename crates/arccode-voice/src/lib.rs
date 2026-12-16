//! Optional lazy voice-to-text pipeline for ARCcode (`ADR-006`).
//!
//! No passive listening or audio stream exists unless explicitly triggered by
//! the user with the `voice` Cargo feature enabled.

/// Sample rate required by `nnnoiseless` RNNoise processing (48 kHz).
pub const DENOISE_SAMPLE_RATE_HZ: u32 = 48_000;

/// Target sample rate consumed by `whisper-cli` (16 kHz).
pub const WHISPER_SAMPLE_RATE_HZ: u32 = 16_000;

/// Fixed 10 ms frame size at 48 kHz for `nnnoiseless`.
pub const DENOISE_FRAME_SAMPLES: usize = 480;

/// Indicates whether the optional `voice` feature was compiled in.
pub const VOICE_FEATURE_ENABLED: bool = cfg!(feature = "voice");

/// Reports voice backend readiness without opening any microphone stream.
pub fn voice_backend_status() -> &'static str {
    #[cfg(feature = "voice")]
    {
        assert_eq!(nnnoiseless::DenoiseState::FRAME_SIZE, DENOISE_FRAME_SAMPLES);
        let _sample_rate_type = std::any::type_name::<cpal::SampleRate>();
        "ready-lazy"
    }
    #[cfg(not(feature = "voice"))]
    {
        "disabled"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_backend_status_matches_feature_flag() {
        let status = voice_backend_status();
        if VOICE_FEATURE_ENABLED {
            assert_eq!(status, "ready-lazy");
        } else {
            assert_eq!(status, "disabled");
        }
    }
}
