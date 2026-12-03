use crate::{Error, FRAME_SAMPLES, OpusPacket, Result, SAMPLE_RATE};
use opus::{Application, Bitrate, Channels, Signal};

/// Target bitrate for speech. Wideband VoIP Opus is transparent enough at 32 kbit/s.
const BITRATE: i32 = 32_000;
/// Loss rate the encoder tunes its in-band FEC for.
const EXPECTED_LOSS_PERCENT: i32 = 10;
/// A 20 ms frame never needs more than this at 32 kbit/s; leave generous headroom.
const MAX_PACKET: usize = 1275;
/// The longest Opus packet, 120 ms, in 48 kHz mono samples.
const MAX_PACKET_SAMPLES: usize = FRAME_SAMPLES * 6;
/// The most audio [`OpusDecoder::recover`] makes for packets that never came: 120 ms. A longer
/// gap has run the playout dry already, and concealing it after the fact would only add delay.
pub const MAX_CONCEALED_SAMPLES: usize = FRAME_SAMPLES * 6;

/// One 20 ms Opus frame of digital silence (TOC `0xF8`: CELT-only, fullband, 20 ms, mono, one
/// frame; payload `0xFF 0xFE`: the silence flag). Sent in place of the microphone while muted:
/// the media server ends a call that sends no RTP at all (`410`/`301005`
/// `MediaConnectivityFailure`, seen live 2026-11-21 joined muted with the camera off), and a
/// browser keeps sending silence for a disabled track. Nothing captured is in it.
pub const OPUS_SILENCE: [u8; 3] = [0xF8, 0xFF, 0xFE];

fn audio_err(what: &str, e: opus::Error) -> Error {
    Error::Audio(format!("opus {what}: {e}"))
}

/// PCM frame to [`OpusPacket`]: VoIP application, 32 kbit/s VBR, in-band FEC and DTX on.
///
/// With DTX, stretches of silence encode to 1-2 byte packets.
pub struct OpusEncoder {
    inner: opus::Encoder,
}

impl OpusEncoder {
    pub fn new() -> Result<Self> {
        let mut inner = opus::Encoder::new(SAMPLE_RATE, Channels::Mono, Application::Voip)
            .map_err(|e| audio_err("encoder init", e))?;
        let set = |what, r: std::result::Result<(), opus::Error>| r.map_err(|e| audio_err(what, e));
        set("set_bitrate", inner.set_bitrate(Bitrate::Bits(BITRATE)))?;
        set("set_signal", inner.set_signal(Signal::Voice))?;
        set("set_inband_fec", inner.set_inband_fec(true))?;
        set(
            "set_packet_loss_perc",
            inner.set_packet_loss_perc(EXPECTED_LOSS_PERCENT),
        )?;
        set("set_dtx", inner.set_dtx(true))?;
        Ok(Self { inner })
    }

    /// Encode exactly one 20 ms frame ([`FRAME_SAMPLES`] samples).
    pub fn encode(&mut self, pcm: &[i16]) -> Result<OpusPacket> {
        if pcm.len() != FRAME_SAMPLES {
            return Err(Error::Audio(format!(
                "opus encode: expected {FRAME_SAMPLES} samples, got {}",
                pcm.len()
            )));
        }
        self.inner
            .encode_vec(pcm, MAX_PACKET)
            .map_err(|e| audio_err("encode", e))
    }
}

/// [`OpusPacket`] to PCM frame, with packet-loss concealment.
pub struct OpusDecoder {
    inner: opus::Decoder,
    /// Decoded audio short of a whole 20 ms frame (from packets of 10 ms or less), completed by
    /// the packets after it.
    pending: Vec<i16>,
}

impl OpusDecoder {
    pub fn new() -> Result<Self> {
        let inner = opus::Decoder::new(SAMPLE_RATE, Channels::Mono)
            .map_err(|e| audio_err("decoder init", e))?;
        Ok(Self {
            inner,
            pending: Vec::new(),
        })
    }

    /// Decode one packet into whole 20 ms frames: one for a 20 ms packet, two or three for the
    /// 40 and 60 ms packets a meeting's media server sends (up to six for Opus's longest, 120 ms).
    /// A shorter packet (10, 5 or 2.5 ms, which our `minptime=10` allows) comes out once the
    /// packets after it make a whole frame, so it may give none. An empty packet means "lost" and
    /// is concealed as one frame.
    pub fn decode(&mut self, packet: &[u8]) -> Result<Vec<i16>> {
        // libopus conceals as much audio as the buffer holds, so a lost packet gets one frame;
        // a real one gets room for the longest packet, or a 40 or 60 ms one fails with "buffer
        // too small" and the whole packet is lost (live 2026-11-30, a meeting's audio broke up).
        let room = if packet.is_empty() {
            FRAME_SAMPLES
        } else {
            MAX_PACKET_SAMPLES
        };
        let mut out = vec![0i16; room];
        let n = self
            .inner
            .decode(packet, &mut out, false)
            .map_err(|e| audio_err("decode", e))?;
        out.truncate(n);
        Ok(self.whole_frames(out))
    }

    /// Whole frames, and nothing padded: a 10 ms packet padded to 20 ms played the audio at
    /// half speed, and the playout buffer dropped what piled up behind it.
    fn whole_frames(&mut self, out: Vec<i16>) -> Vec<i16> {
        if self.pending.is_empty() && out.len().is_multiple_of(FRAME_SAMPLES) {
            return out;
        }
        self.pending.extend_from_slice(&out);
        let whole = self.pending.len() / FRAME_SAMPLES * FRAME_SAMPLES;
        self.pending.drain(..whole).collect()
    }

    /// Synthesise one frame for a packet that never arrived.
    pub fn conceal(&mut self) -> Result<Vec<i16>> {
        self.decode(&[])
    }

    /// Synthesise the audio of `lost` packets that never arrived, just before `next` (which is
    /// not decoded here: [`decode`](Self::decode) it after). Each lost packet is taken to be as
    /// long as `next`, and at most [`MAX_CONCEALED_SAMPLES`] are made. libopus conceals all but
    /// the last frame and rebuilds that one from the low-bitrate copy `next` carries of it
    /// (in-band FEC, which our encoder and Teams' send), or conceals it too when `next` has none.
    pub fn recover(&mut self, lost: usize, next: &[u8]) -> Result<Vec<i16>> {
        let per_packet = match self.inner.get_nb_samples(next) {
            Ok(n) if n > 0 => n,
            _ => FRAME_SAMPLES,
        };
        let samples = (lost * per_packet).min(MAX_CONCEALED_SAMPLES);
        if samples == 0 {
            return Ok(Vec::new());
        }
        let mut out = vec![0i16; samples];
        let n = self
            .inner
            .decode(next, &mut out, true)
            .map_err(|e| audio_err("decode fec", e))?;
        out.truncate(n);
        Ok(self.whole_frames(out))
    }
}
