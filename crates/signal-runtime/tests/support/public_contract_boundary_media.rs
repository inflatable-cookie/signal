#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use signal_runtime::{
    RuntimeOfflineStretchArtifactMaterializationRegistration, RuntimeOfflineStretchArtifactScope,
    StretchBackendTier, StretchCacheIdentityInput, StretchPromotionReceipt,
};

pub(crate) fn public_offline_stretch_artifact_materialization(
    identity_input: &StretchCacheIdentityInput,
    promotion_receipt: &StretchPromotionReceipt,
) -> RuntimeOfflineStretchArtifactMaterializationRegistration {
    let identity = identity_input.identity().expect("identity should validate");
    RuntimeOfflineStretchArtifactMaterializationRegistration {
        artifact_id: "stretch-artifact:offline-hq".into(),
        plan_id: "stretch-plan:offline-hq".into(),
        clip_id: Some("clip:offline-hq".into()),
        media_asset_id: Some("asset:offline-hq".into()),
        scope: RuntimeOfflineStretchArtifactScope::Export,
        tier: StretchBackendTier::OfflineHighQuality,
        offline_path: identity_input.offline_path,
        cache_identity_hash: identity.stable_hash,
        cache_identity_key: identity.canonical_key,
        promotion_evidence_id: promotion_receipt.evidence_id.clone(),
        input_frame_count: 48_000,
        output_frame_count: 72_000,
        channels: 2,
        sample_rate_hz: 48_000,
        chunk_count: 1,
        max_chunk_source_frames: 48_000,
        chunk_overlap_frames: 2_048,
        max_chunk_render_source_frames: 48_000,
        product_facing_allowed: promotion_receipt.accepts_product_facing_path(
            StretchBackendTier::OfflineHighQuality,
            identity_input.offline_path,
        ),
    }
}

pub(crate) fn public_media_fixture_path(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock should be monotonic enough for test files")
        .as_nanos();
    // macOS clocks tick in microseconds; the counter keeps same-tick paths distinct.
    static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);
    let sequence = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "signal-runtime-public-media-{label}-{}-{unique}-{sequence}.wav",
        std::process::id()
    ))
}

pub(crate) fn write_public_test_wav(path: &Path) {
    let channels = 1u16;
    let sample_rate = 48_000u32;
    let bits_per_sample = 16u16;
    let frame_count = 128u32;
    let block_align = channels * (bits_per_sample / 8);
    let byte_rate = sample_rate * block_align as u32;
    let data_size = frame_count * block_align as u32;
    let riff_size = 36 + data_size;
    let mut bytes = Vec::with_capacity((44 + data_size) as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&riff_size.to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&channels.to_le_bytes());
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&byte_rate.to_le_bytes());
    bytes.extend_from_slice(&block_align.to_le_bytes());
    bytes.extend_from_slice(&bits_per_sample.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_size.to_le_bytes());
    for index in 0..frame_count {
        let sample =
            (((index as f32 / (frame_count - 1) as f32) * 2.0) - 1.0) * i16::MAX as f32 * 0.5;
        bytes.extend_from_slice(&(sample as i16).to_le_bytes());
    }
    fs::write(path, bytes).expect("public media fixture should be written");
}

pub(crate) fn write_public_transient_test_wav(path: &Path) {
    let channels = 1u16;
    let sample_rate = 48_000u32;
    let bits_per_sample = 16u16;
    let frame_count = 48_000u32;
    let block_align = channels * (bits_per_sample / 8);
    let byte_rate = sample_rate * block_align as u32;
    let data_size = frame_count * block_align as u32;
    let riff_size = 36 + data_size;
    let mut bytes = Vec::with_capacity((44 + data_size) as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&riff_size.to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&channels.to_le_bytes());
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&byte_rate.to_le_bytes());
    bytes.extend_from_slice(&block_align.to_le_bytes());
    bytes.extend_from_slice(&bits_per_sample.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_size.to_le_bytes());
    for index in 0..frame_count {
        let sample = if index % 6_000 == 0 { i16::MAX } else { 0 };
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    fs::write(path, bytes).expect("public transient media fixture should be written");
}
