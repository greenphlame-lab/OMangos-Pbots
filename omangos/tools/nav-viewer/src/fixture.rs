//! Recorded snapshot fixtures for the live overlay (design D32): a file of length-delimited
//! protobuf `BotBrainSnapshot` frames — exactly what the inspection service answered. The live
//! mode's "Save fixture" button writes one; `--headless --fixture <file>` renders a frame from it
//! without a server, a window or a GPU.

use std::path::Path;

use admin_proto::v1 as pb;
use anyhow::{Context, Result};
use prost::Message as _;

/// Encode `snapshots` as length-delimited frames.
#[must_use]
pub fn encode(snapshots: &[&pb::BotBrainSnapshot]) -> Vec<u8> {
    let mut out = Vec::new();
    for snap in snapshots {
        out.extend(snap.encode_length_delimited_to_vec());
    }
    out
}

/// Decode a buffer of length-delimited frames.
///
/// # Errors
/// Fails on a truncated or malformed frame.
pub fn decode(mut bytes: &[u8]) -> Result<Vec<pb::BotBrainSnapshot>> {
    let mut out = Vec::new();
    while !bytes.is_empty() {
        let snap = pb::BotBrainSnapshot::decode_length_delimited(&mut bytes)
            .with_context(|| format!("decoding snapshot frame {}", out.len()))?;
        out.push(snap);
    }
    Ok(out)
}

/// Write a fixture file.
///
/// # Errors
/// Fails when the file cannot be written.
pub fn save(path: &Path, snapshots: &[&pb::BotBrainSnapshot]) -> Result<()> {
    std::fs::write(path, encode(snapshots)).with_context(|| format!("writing {}", path.display()))
}

/// Read a fixture file.
///
/// # Errors
/// Fails when the file cannot be read or decoded.
pub fn load(path: &Path) -> Result<Vec<pb::BotBrainSnapshot>> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    decode(&bytes).with_context(|| format!("decoding {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::{decode, encode};

    #[test]
    fn a_fixture_round_trips_frame_by_frame() {
        let snaps = crate::overlay::tests::fixture();
        let refs: Vec<_> = snaps.iter().collect();
        let decoded = decode(&encode(&refs)).expect("decodes");
        assert_eq!(decoded, snaps);
        assert!(
            decode(&[0x05, 0x01]).is_err(),
            "a truncated frame is an error"
        );
        assert!(decode(&[]).expect("empty is fine").is_empty());
    }
}
