use std::fs::File;
use std::path::{Path, PathBuf};

use signal_dsp_stretch::{
    StretchCorpusAssetRequirement, StretchCorpusListeningSource, STRETCH_CORPUS_MANIFEST,
};
use symphonia::core::{
    codecs::{
        audio::{
            well_known::CODEC_ID_VORBIS, AudioDecoderOptions as SymphoniaDecoderOptions,
            CODEC_ID_NULL_AUDIO,
        },
        CodecParameters as SymphoniaCodecParameters,
    },
    errors::Error as SymphoniaError,
    formats::{probe::Hint as SymphoniaHint, FormatOptions as SymphoniaFormatOptions},
    io::MediaSourceStream,
    meta::MetadataOptions as SymphoniaMetadataOptions,
};

use crate::args::ReportArgs;
use crate::manifest::{field, required_any_field, required_field};

pub(crate) fn load_listening_sources(
    args: &ReportArgs,
) -> Result<Vec<StretchCorpusListeningSource>, String> {
    let mut sources = Vec::new();
    for manifest in &args.listening_source_manifests {
        sources.extend(load_listening_source_manifest(manifest)?);
    }
    Ok(sources)
}

fn load_listening_source_manifest(
    manifest: &PathBuf,
) -> Result<Vec<StretchCorpusListeningSource>, String> {
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(b'\t')
        .from_path(manifest)
        .map_err(|error| format!("failed to open {}: {error}", manifest.display()))?;
    let headers = reader
        .headers()
        .map_err(|error| format!("failed to read {} headers: {error}", manifest.display()))?
        .clone();
    let mut sources = Vec::new();
    for row in reader.records() {
        let record =
            row.map_err(|error| format!("failed to read {} row: {error}", manifest.display()))?;
        let case_id = required_field(manifest, &headers, &record, "case_id")?;
        if !STRETCH_CORPUS_MANIFEST.entries.iter().any(|entry| {
            entry.case.case_id == case_id
                && entry.asset_requirement == StretchCorpusAssetRequirement::OperatorProvidedAudio
        }) {
            return Err(format!(
                "{} uses unsupported listening case id {case_id}",
                manifest.display()
            ));
        }
        let source_path =
            required_any_field(manifest, &headers, &record, &["source_path", "local_path"])?;
        if !Path::new(source_path).exists() {
            return Err(format!(
                "{} references missing source {source_path}",
                manifest.display()
            ));
        }
        sources.push(StretchCorpusListeningSource {
            case_id: case_id.to_string(),
            source_path: source_path.to_string(),
            source_label: field(&headers, &record, "source_label")
                .unwrap_or("operator listening source")
                .to_string(),
            license_title: field(&headers, &record, "license_title")
                .unwrap_or("unknown")
                .to_string(),
            license_url: field(&headers, &record, "license_url")
                .unwrap_or("")
                .to_string(),
            provenance_url: field(&headers, &record, "provenance_url")
                .or_else(|| field(&headers, &record, "track_url"))
                .unwrap_or("")
                .to_string(),
        });
    }
    Ok(sources)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DecodedListeningSourceAudio {
    pub source_path: String,
    pub sample_rate_hz: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

impl DecodedListeningSourceAudio {
    pub fn analyzed_frames(&self) -> usize {
        self.samples.len() / self.channels as usize
    }

    pub fn mono_samples(&self) -> Vec<f32> {
        let channels = self.channels as usize;
        self.samples
            .chunks_exact(channels)
            .map(|frame| frame.iter().sum::<f32>() / channels as f32)
            .collect()
    }
}

pub(crate) fn decode_listening_source_audio(
    source: &StretchCorpusListeningSource,
    frame_limit: usize,
) -> Result<DecodedListeningSourceAudio, String> {
    let path = PathBuf::from(&source.source_path);
    if path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("wav"))
    {
        decode_wav_source_audio(source, &path, frame_limit)
    } else {
        decode_symphonia_source_audio(source, &path, frame_limit)
    }
}

fn decode_wav_source_audio(
    source: &StretchCorpusListeningSource,
    path: &Path,
    frame_limit: usize,
) -> Result<DecodedListeningSourceAudio, String> {
    let mut reader = hound::WavReader::open(path)
        .map_err(|error| format!("failed to open source {}: {error}", path.display()))?;
    let spec = reader.spec();
    if spec.channels == 0 || spec.sample_rate == 0 {
        return Err(format!("invalid source WAV {}", path.display()));
    }
    let limit = sample_limit(frame_limit, spec.channels as usize).unwrap_or(usize::MAX);
    let samples = decode_wav_samples(&mut reader, path, Some(limit))?;
    decoded_audio(source, spec.sample_rate, spec.channels, samples)
}

fn decode_symphonia_source_audio(
    source: &StretchCorpusListeningSource,
    path: &Path,
    frame_limit: usize,
) -> Result<DecodedListeningSourceAudio, String> {
    let file = File::open(path)
        .map_err(|error| format!("failed to open source {}: {error}", path.display()))?;
    let media_stream = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = SymphoniaHint::new();
    if let Some(extension) = path.extension().and_then(|extension| extension.to_str()) {
        hint.with_extension(extension);
    }
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            media_stream,
            SymphoniaFormatOptions::default(),
            SymphoniaMetadataOptions::default(),
        )
        .map_err(|error| format!("failed to probe source {}: {error}", path.display()))?;
    let (track_id, codec_params) = format
        .tracks()
        .iter()
        .find_map(|track| match &track.codec_params {
            Some(SymphoniaCodecParameters::Audio(params))
                if params.codec != CODEC_ID_NULL_AUDIO =>
            {
                Some((track.id, params))
            }
            _ => None,
        })
        .ok_or_else(|| format!("source {} has no supported audio track", path.display()))?;
    // Symphonia 0.6 trims encoder delay and padding by default; 0.5 did not.
    // Keep gapless off so MP3/Vorbis end padding stays untrimmed as in 0.5.
    // For Vorbis, 0.5 always discarded packet 0 (Vorbis I §4.3.7 overlap-add
    // priming), whereas 0.6 only clears it when `gapless` is enabled, so drop
    // the first decoded packet on Vorbis tracks to match 0.5.
    let is_vorbis = codec_params.codec == CODEC_ID_VORBIS;
    let mut skip_vorbis_priming_packet = is_vorbis;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(
            codec_params,
            &SymphoniaDecoderOptions::default().gapless(false),
        )
        .map_err(|error| format!("failed to create decoder for {}: {error}", path.display()))?;
    let mut sample_rate_hz = None;
    let mut output_channels = None;
    let mut samples = Vec::new();
    let mut frames = 0usize;
    let mut interleaved = Vec::<f32>::new();
    loop {
        if frame_limit > 0 && frames >= frame_limit {
            break;
        }
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(SymphoniaError::IoError(error))
                if error.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                skip_vorbis_priming_packet = is_vorbis;
                continue;
            }
            Err(error) => return Err(format!("failed to read {}: {error}", path.display())),
        };
        if packet.track_id != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(error) => return Err(format!("failed to decode {}: {error}", path.display())),
        };
        if skip_vorbis_priming_packet {
            skip_vorbis_priming_packet = false;
            continue;
        }
        let actual_channels = decoded.spec().channels().count();
        let rate = decoded.spec().rate();
        if actual_channels == 0 || rate == 0 {
            continue;
        }
        let channels = actual_channels.clamp(1, 2);
        sample_rate_hz.get_or_insert(rate);
        output_channels.get_or_insert(channels as u16);
        decoded.copy_to_vec_interleaved(&mut interleaved);
        for frame in interleaved.chunks(actual_channels) {
            if frame_limit > 0 && frames >= frame_limit {
                break;
            }
            samples.extend(frame.iter().take(channels));
            frames += 1;
        }
    }
    decoded_audio(
        source,
        sample_rate_hz
            .ok_or_else(|| format!("source {} produced no sample rate", path.display()))?,
        output_channels.ok_or_else(|| format!("source {} produced no channels", path.display()))?,
        samples,
    )
}

fn decoded_audio(
    source: &StretchCorpusListeningSource,
    sample_rate_hz: u32,
    channels: u16,
    samples: Vec<f32>,
) -> Result<DecodedListeningSourceAudio, String> {
    if sample_rate_hz == 0 || channels == 0 || samples.len() < channels as usize {
        return Err(format!(
            "source {} produced no decodable audio",
            source.source_path
        ));
    }
    Ok(DecodedListeningSourceAudio {
        source_path: source.source_path.clone(),
        sample_rate_hz,
        channels,
        samples,
    })
}

pub(crate) fn decode_wav_samples(
    reader: &mut hound::WavReader<std::io::BufReader<std::fs::File>>,
    path: &Path,
    sample_limit: Option<usize>,
) -> Result<Vec<f32>, String> {
    let spec = reader.spec();
    let take = sample_limit.unwrap_or(usize::MAX);
    match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .take(take)
            .map(|sample| {
                sample.map_err(|error| format!("failed to read {}: {error}", path.display()))
            })
            .collect::<Result<Vec<_>, _>>(),
        hound::SampleFormat::Int => {
            let scale = integer_sample_scale(spec.bits_per_sample);
            reader
                .samples::<i32>()
                .take(take)
                .map(|sample| {
                    sample
                        .map(|value| value as f32 / scale)
                        .map_err(|error| format!("failed to read {}: {error}", path.display()))
                })
                .collect::<Result<Vec<_>, _>>()
        }
    }
}

fn sample_limit(frame_limit: usize, channels: usize) -> Option<usize> {
    (frame_limit > 0).then(|| frame_limit.saturating_mul(channels))
}

pub(crate) fn integer_sample_scale(bits_per_sample: u16) -> f32 {
    if bits_per_sample == 0 {
        1.0
    } else {
        2_f32.powi(i32::from(bits_per_sample) - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fnv1a_f32(samples: &[f32]) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for &sample in samples {
            for byte in sample.to_bits().to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
        }
        hash
    }

    fn runtime_fixture(name: &str) -> StretchCorpusListeningSource {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../signal-runtime/tests/fixtures")
            .join(name);
        StretchCorpusListeningSource {
            case_id: "fixture".into(),
            source_path: path.display().to_string(),
            source_label: name.into(),
            license_title: "MIT".into(),
            license_url: String::new(),
            provenance_url: String::new(),
        }
    }

    #[test]
    fn listening_vorbis_decode_matches_symphonia_0_5_frame_count_and_checksum() {
        let source = runtime_fixture("symphonia_tone.ogg");
        let decoded = decode_listening_source_audio(&source, 0).expect("vorbis should decode");
        assert_eq!(decoded.sample_rate_hz, 44_100);
        assert_eq!(decoded.channels, 2);
        assert_eq!(decoded.analyzed_frames(), 5_120);
        assert_eq!(fnv1a_f32(&decoded.samples), 0x31b7_72f6_a702_14a1);
    }

    #[test]
    fn listening_mp3_decode_matches_symphonia_0_5_frame_count_and_checksum() {
        let source = runtime_fixture("symphonia_tone.mp3");
        let decoded = decode_listening_source_audio(&source, 0).expect("mp3 should decode");
        assert_eq!(decoded.sample_rate_hz, 44_100);
        assert_eq!(decoded.channels, 2);
        assert_eq!(decoded.analyzed_frames(), 5_760);
        assert_eq!(fnv1a_f32(&decoded.samples), 0x61bb_5f3f_61d0_801d);
    }
}
