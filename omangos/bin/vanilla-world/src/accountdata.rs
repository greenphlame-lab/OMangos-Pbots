//! Server-side account data: the zlib-compressed UI-config / key-binding / macro / chat-cache /
//! layout blobs the client uploads (`CMSG_UPDATE_ACCOUNT_DATA`) and downloads
//! (`CMSG_REQUEST_ACCOUNT_DATA` → `SMSG_UPDATE_ACCOUNT_DATA`).
//!
//! Classic splits the eight data types (`NUM_ACCOUNT_DATA_TYPES`) into a per-account set (types 0, 2,
//! 4 — `GLOBAL_CACHE_MASK`) and a per-character set (types 1, 3, 5, 6, 7 — `PER_CHARACTER_CACHE_MASK`).
//! Account-wide blobs are keyed by account id, per-character blobs by character guid. We store the
//! *decompressed* bytes and recompress on request, so the on-disk form is independent of the client's
//! compression. The wire blob is decompressed here (not in the typed message parser, whose inline
//! inflate panics on malformed input — a network-facing denial of service).
//!
//! upstream: classic/src/game/Entities/MiscHandler.cpp `HandleUpdateAccountData` /
//! `HandleRequestAccountData`; classic/src/game/Server/WorldSession.cpp `SetAccountData` /
//! `GetAccountData` (the `account_data` / `character_account_data` tables).

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use shared::ObjectGuid;
use sqlx::PgPool;
use wire::AccountDataUpdate;

/// `NUM_ACCOUNT_DATA_TYPES` — the eight cache blocks (0..=7). upstream: `AccountDataType`.
const NUM_ACCOUNT_DATA_TYPES: u32 = 8;

/// The same count, as the digest array's length. upstream: `NUM_ACCOUNT_DATA_TYPES`.
const BLOCKS: usize = wire::server::login_session::ACCOUNT_DATA_BLOCKS;

/// One MD5 digest's length. upstream: `MD5Hash::GetLength()`.
const DIGEST: usize = wire::server::login_session::ACCOUNT_DATA_DIGEST;
/// `GLOBAL_CACHE_MASK` — types 0, 2, 4 are stored per account. upstream: `WorldSession.h`.
const GLOBAL_CACHE_MASK: u32 = 0x15;
/// The largest decompressed blob the server accepts. upstream: the `0xFFFF` cap in
/// `HandleUpdateAccountData`.
const MAX_DECOMPRESSED: u32 = 0xFFFF;

/// Whether `data_type` is an account-wide block (vs. per-character). upstream: the
/// `(1 << type) & GLOBAL_CACHE_MASK` test in `SetAccountData`/`GetAccountData`.
fn is_global(data_type: u32) -> bool {
    (1u32 << data_type) & GLOBAL_CACHE_MASK != 0
}

/// Decompresses a zlib blob to at most `expected` bytes. Returns `None` on a malformed blob or a
/// length mismatch (the client lied about the size), so a bad upload is dropped, not trusted.
fn inflate(compressed: &[u8], expected: u32) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(expected as usize);
    // Cap the reader so a zip-bomb cannot exhaust memory: read one byte past the promised size and
    // reject if anything remains.
    let mut decoder = ZlibDecoder::new(compressed).take(u64::from(expected) + 1);
    if decoder.read_to_end(&mut out).is_err() {
        return None;
    }
    (out.len() == expected as usize).then_some(out)
}

/// Compresses `data` with zlib. upstream: the `compress()` call in `HandleRequestAccountData`.
fn deflate(data: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data)?;
    encoder.finish()
}

/// The persistence key for a block: the account id for a global block, else the character guid.
fn storage_key(account_id: u32, character: ObjectGuid, data_type: u32) -> (bool, i32) {
    if is_global(data_type) {
        (true, i32::from_ne_bytes(account_id.to_ne_bytes()))
    } else {
        (false, i32::try_from(character.counter()).unwrap_or(0))
    }
}

/// Handles `CMSG_UPDATE_ACCOUNT_DATA`: decompresses the uploaded blob and persists it (or erases the
/// block when the client sent a zero size). Fire-and-forget on the ordered persist queue, keyed by the
/// owning account/character so writes to one block stay ordered. A malformed or oversized blob is
/// dropped with a warning (the client should never send one). upstream: `HandleUpdateAccountData`.
pub fn handle_update(
    pool: &PgPool,
    account_id: u32,
    character: ObjectGuid,
    update: AccountDataUpdate,
) {
    let AccountDataUpdate {
        data_type,
        decompressed_size,
        compressed,
    } = update;
    if data_type >= NUM_ACCOUNT_DATA_TYPES {
        tracing::warn!(data_type, "ignoring an out-of-range account-data type");
        return;
    }
    if decompressed_size > MAX_DECOMPRESSED {
        tracing::warn!(decompressed_size, "dropping an oversized account-data blob");
        return;
    }
    // A zero size erases the block; otherwise decompress the upload.
    let data = if decompressed_size == 0 {
        Vec::new()
    } else {
        let Some(data) = inflate(&compressed, decompressed_size) else {
            tracing::warn!(data_type, "dropping a malformed account-data blob");
            return;
        };
        data
    };

    let (global, key) = storage_key(account_id, character, data_type);
    let data_type = i16::try_from(data_type).unwrap_or(0);
    let decompressed = i32::try_from(decompressed_size).unwrap_or(0);
    let change_time = jiff::Timestamp::now().as_second();
    let pool = pool.clone();
    // Key per owner so a global block (account) and a per-char block (guid) order independently.
    let persist_key = if global {
        u64::from(account_id) | (1u64 << 63)
    } else {
        u64::from(character.counter())
    };
    world_core::persist::submit(persist_key, async move {
        let result = if global {
            sqlx::query!(
                "INSERT INTO vanilla.account_data \
                 (account_id, data_type, decompressed_size, data, change_time) \
                 VALUES ($1, $2, $3, $4, $5) \
                 ON CONFLICT (account_id, data_type) DO UPDATE \
                 SET decompressed_size = EXCLUDED.decompressed_size, \
                     data = EXCLUDED.data, change_time = EXCLUDED.change_time",
                key,
                data_type,
                decompressed,
                data,
                change_time,
            )
            .execute(&pool)
            .await
        } else {
            sqlx::query!(
                "INSERT INTO vanilla.character_account_data \
                 (character_guid, data_type, decompressed_size, data, change_time) \
                 VALUES ($1, $2, $3, $4, $5) \
                 ON CONFLICT (character_guid, data_type) DO UPDATE \
                 SET decompressed_size = EXCLUDED.decompressed_size, \
                     data = EXCLUDED.data, change_time = EXCLUDED.change_time",
                key,
                data_type,
                decompressed,
                data,
                change_time,
            )
            .execute(&pool)
            .await
        };
        if let Err(err) = result {
            tracing::error!(?err, "could not persist account data");
        }
    });
}

/// Handles `CMSG_REQUEST_ACCOUNT_DATA`: loads the stored block, recompresses it, and returns the
/// `(opcode, body)` for the `SMSG_UPDATE_ACCOUNT_DATA` reply — `type`, the decompressed length, then
/// the zlib blob. An unknown type, a missing block (replies an empty blob), or a compression failure
/// returns `None`/an empty payload as the reference does. upstream: `HandleRequestAccountData`.
pub async fn request_reply(
    pool: &PgPool,
    account_id: u32,
    character: ObjectGuid,
    data_type: u32,
) -> Option<(wire::ServerOpcode, Vec<u8>)> {
    if data_type >= NUM_ACCOUNT_DATA_TYPES {
        return None;
    }
    let (global, key) = storage_key(account_id, character, data_type);
    let type_col = i16::try_from(data_type).unwrap_or(0);
    let data: Vec<u8> = if global {
        sqlx::query_scalar!(
            "SELECT data FROM vanilla.account_data WHERE account_id = $1 AND data_type = $2",
            key,
            type_col,
        )
        .fetch_optional(pool)
        .await
    } else {
        sqlx::query_scalar!(
            "SELECT data FROM vanilla.character_account_data \
             WHERE character_guid = $1 AND data_type = $2",
            key,
            type_col,
        )
        .fetch_optional(pool)
        .await
    }
    .unwrap_or_else(|err| {
        tracing::error!(?err, "could not load account data");
        None
    })
    .unwrap_or_default();

    let decompressed_size = u32::try_from(data.len()).unwrap_or(0);
    let compressed = if data.is_empty() {
        Vec::new()
    } else {
        match deflate(&data) {
            Ok(blob) => blob,
            Err(err) => {
                tracing::error!(?err, "could not compress account data");
                return None;
            }
        }
    };

    Some(wire::server::session::update_account_data(
        data_type,
        decompressed_size,
        &compressed,
    ))
}

/// The per-block MD5 digests the client compares against its locally cached UI config to decide
/// whether to re-upload each block.
///
/// Eight blocks in type order (`0..8`) — global blocks (0, 2, 4) keyed by account, per-character
/// (1, 3, 5, 6, 7) by guid — each a 16-byte MD5 over the block's decompressed data, or 16 zero
/// bytes when the block is empty.
///
/// upstream: `WorldSession::SendAccountDataTimes` (MD5s each `AccountData::Data`).
pub async fn account_data_times(
    pool: &PgPool,
    account_id: u32,
    character: ObjectGuid,
) -> [[u8; DIGEST]; BLOCKS] {
    use md5::{Digest, Md5};

    let mut digests = [[0_u8; DIGEST]; BLOCKS];
    for data_type in 0..NUM_ACCOUNT_DATA_TYPES {
        let (global, key) = storage_key(account_id, character, data_type);
        let type_col = i16::try_from(data_type).unwrap_or(0);
        let data: Vec<u8> = if global {
            sqlx::query_scalar!(
                "SELECT data FROM vanilla.account_data WHERE account_id = $1 AND data_type = $2",
                key,
                type_col,
            )
            .fetch_optional(pool)
            .await
        } else {
            sqlx::query_scalar!(
                "SELECT data FROM vanilla.character_account_data \
                 WHERE character_guid = $1 AND data_type = $2",
                key,
                type_col,
            )
            .fetch_optional(pool)
            .await
        }
        .unwrap_or_else(|err| {
            tracing::error!(
                ?err,
                data_type,
                "could not load account data for the times digest"
            );
            None
        })
        .unwrap_or_default();

        // An empty block keeps its sixteen zero bytes, which is what the reference writes for
        // one it has never been sent.
        if !data.is_empty()
            && let Some(slot) = usize::try_from(data_type)
                .ok()
                .and_then(|index| digests.get_mut(index))
        {
            slot.copy_from_slice(Md5::digest(&data).as_slice());
        }
    }
    digests
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_mask_classifies_account_vs_character_blocks() {
        // Arrange / Act / Assert: types 0,2,4 are account-wide; 1,3,5,6,7 are per-character.
        for global in [0, 2, 4] {
            assert!(is_global(global), "type {global} is account-wide");
        }
        for per_char in [1, 3, 5, 6, 7] {
            assert!(!is_global(per_char), "type {per_char} is per-character");
        }
    }

    #[test]
    fn deflate_then_inflate_round_trips_the_blob() {
        // Arrange
        let original = b"# saved variables\nMyAddonDB = { foo = 1, bar = \"baz\" }\n".to_vec();

        // Act
        let compressed = deflate(&original).expect("compresses");
        let restored = inflate(
            &compressed,
            u32::try_from(original.len()).expect("len fits u32"),
        );

        // Assert
        assert_eq!(restored.as_deref(), Some(original.as_slice()));
    }

    #[test]
    fn inflate_rejects_a_size_mismatch() {
        // Arrange: a blob that decompresses to 5 bytes, but the client claims 99.
        let compressed = deflate(b"hello").expect("compresses");

        // Act
        let restored = inflate(&compressed, 99);

        // Assert
        assert_eq!(restored, None, "a lied-about size is rejected");
    }

    #[test]
    fn inflate_rejects_garbage() {
        // Arrange / Act
        let restored = inflate(&[0xDE, 0xAD, 0xBE, 0xEF], 4);

        // Assert
        assert_eq!(
            restored, None,
            "a non-zlib blob does not panic and is rejected"
        );
    }
}
