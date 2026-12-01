//! WDT (map-definition) parsing: distinguishes terrain maps from WMO-based maps and reads the single
//! global WMO placement of the latter.
//!
//! A vanilla 1.12 map is either terrain-based (its surface is per-tile ADT files) or WMO-based (it has
//! no ADTs; the whole map is one global WMO named in the WDT's `MWMO` chunk and placed by its `MODF`
//! chunk — most dungeons and raids). The nav extractor reads ADTs for the former and this global WMO
//! for the latter.
//!
//! upstream(dep): namigator `parser/Map/Map.cpp` (the vanilla, non-alpha branch): `has_terrain =
//! !(MPHD.flags & 0x1)`, then `MWMO` name + one `MODF` `WmoPlacement` with `UniqueId == 0xFFFFFFFF`.

use crate::GeomError;

/// A map's global WMO: the model filename plus the `MODF` placement fields the transform needs.
#[derive(Debug, Clone)]
pub struct GlobalWmo {
    /// The WMO root filename (e.g. `World\wmo\Dungeon\...\file.wmo`), as stored in `MWMO`.
    pub name: String,
    /// `MODF` `BasePosition` `[X, Y, Z]`.
    pub position: [f32; 3],
    /// `MODF` `Orientation` `[X, Y, Z]`, degrees.
    pub rotation: [f32; 3],
    /// `MODF` `UniqueId` — `0xFFFFFFFF` for a global WMO, which selects the no-mid-flip translation in
    /// [`crate::coords::wmo_transform`].
    pub unique_id: u32,
    /// `MODF` `nameSet` — the reference's `ModelSpawn::adtId`, the `WMOAreaTable.dbc` `name_set_id`
    /// key of every group of this placement.
    pub name_set: u32,
}

/// A parsed WDT: whether the map has terrain (ADTs), and its global WMO when it does not.
#[derive(Debug, Clone)]
pub struct Wdt {
    /// `true` when the map is surfaced by per-tile ADTs; `false` for a WMO-based map.
    pub has_terrain: bool,
    /// The single global WMO, present only for a WMO-based map.
    pub global_wmo: Option<GlobalWmo>,
}

/// Parses a `.wdt` file. `has_terrain = !(MPHD.flags & 0x1)`; a WMO-based map additionally carries the
/// `MWMO` filename and one `MODF` placement.
///
/// # Errors
/// Returns [`GeomError::Parse`] if the required chunks are missing or truncated.
pub fn parse_wdt(bytes: &[u8]) -> Result<Wdt, GeomError> {
    let mphd = find_chunk(bytes, *b"MPHD").ok_or_else(|| parse_err("MPHD chunk not found"))?;
    let flags = read_u32(mphd, 0).ok_or_else(|| parse_err("MPHD truncated"))?;
    // Bit 0 (`wdt_uses_global_map_obj`) set means the map is a single global WMO, no ADT terrain.
    if flags & 0x1 == 0 {
        return Ok(Wdt {
            has_terrain: true,
            global_wmo: None,
        });
    }

    let mwmo = find_chunk(bytes, *b"MWMO").ok_or_else(|| parse_err("MWMO chunk not found"))?;
    let name = read_cstring(mwmo).ok_or_else(|| parse_err("MWMO has no filename"))?;

    let modf = find_chunk(bytes, *b"MODF").ok_or_else(|| parse_err("MODF chunk not found"))?;
    let (position, rotation, unique_id, name_set) =
        read_modf(modf).ok_or_else(|| parse_err("MODF truncated"))?;

    Ok(Wdt {
        has_terrain: false,
        global_wmo: Some(GlobalWmo {
            name,
            position,
            rotation,
            unique_id,
            name_set,
        }),
    })
}

/// Finds the first chunk whose tag equals `magic`, returning its data slice. `WoW` stores the 4-byte
/// chunk tag reversed on disk (`MPHD` is written as the bytes `DHPM`), so we reverse the wanted magic
/// once and compare against the on-disk bytes.
fn find_chunk(bytes: &[u8], magic: [u8; 4]) -> Option<&[u8]> {
    let mut want = magic;
    want.reverse();
    let mut pos = 0usize;
    while pos + 8 <= bytes.len() {
        let disk: [u8; 4] = bytes.get(pos..pos + 4)?.try_into().ok()?;
        let size = read_u32(bytes, pos + 4)? as usize;
        let data_start = pos + 8;
        let data_end = data_start.checked_add(size)?;
        let data = bytes.get(data_start..data_end)?;
        if disk == want {
            return Some(data);
        }
        pos = data_end;
    }
    None
}

/// A little-endian `u32` at `off`, or `None` if it would read past the end.
fn read_u32(bytes: &[u8], off: usize) -> Option<u32> {
    let end = off.checked_add(4)?;
    let b: [u8; 4] = bytes.get(off..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(b))
}

/// A little-endian `f32` at `off`.
fn read_f32(bytes: &[u8], off: usize) -> Option<f32> {
    read_u32(bytes, off).map(f32::from_bits)
}

/// The first NUL-terminated string in `data` (the `MWMO` filename), or `None` if empty.
fn read_cstring(data: &[u8]) -> Option<String> {
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    let s = data.get(..end)?;
    if s.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(s).into_owned())
}

/// Reads the position, rotation, unique id and name set from a 64-byte `MODF` entry:
/// `name_id(4) unique_id(4) position(12) rotation(12) bounds(24) flags(2) doodad_set(2)
/// name_set(2) pad(2)` — so `name_set` sits at offset 60, exactly where the reference's
/// `WMOInstance::WMOInstance` reads its `adtId`.
fn read_modf(data: &[u8]) -> Option<([f32; 3], [f32; 3], u32, u32)> {
    let unique_id = read_u32(data, 4)?;
    let position = [read_f32(data, 8)?, read_f32(data, 12)?, read_f32(data, 16)?];
    let rotation = [
        read_f32(data, 20)?,
        read_f32(data, 24)?,
        read_f32(data, 28)?,
    ];
    let name_set = u32::from(read_u16(data, 60)?);
    Some((position, rotation, unique_id, name_set))
}

/// A little-endian `u16` at `off`, or `None` if it would read past the end.
fn read_u16(bytes: &[u8], off: usize) -> Option<u16> {
    let end = off.checked_add(2)?;
    let b: [u8; 2] = bytes.get(off..end)?.try_into().ok()?;
    Some(u16::from_le_bytes(b))
}

/// A `GeomError::Parse` for a WDT.
fn parse_err(detail: &str) -> GeomError {
    GeomError::Parse {
        kind: "WDT",
        detail: detail.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{find_chunk, parse_wdt};

    /// Builds a chunk: reversed 4-byte tag + LE u32 size + data.
    fn chunk(tag: [u8; 4], data: &[u8]) -> Vec<u8> {
        let mut rev = tag;
        rev.reverse();
        let mut out = rev.to_vec();
        let len = u32::try_from(data.len()).expect("chunk fits u32");
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn terrain_map_has_no_global_wmo() {
        // MPHD flags = 0 means terrain map; MAIN present but irrelevant.
        let mut wdt = chunk(*b"MPHD", &[0u8; 32]);
        wdt.extend(chunk(*b"MAIN", &[0u8; 8]));
        let parsed = parse_wdt(&wdt).expect("parse");
        assert!(parsed.has_terrain);
        assert!(parsed.global_wmo.is_none());
    }

    #[test]
    fn wmo_map_reads_name_and_placement() {
        let mut mphd = [0u8; 32];
        mphd[0] = 0x01; // wdt_uses_global_map_obj
        let mut modf = [0u8; 64];
        modf[4..8].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // unique_id
        modf[8..12].copy_from_slice(&10.0f32.to_le_bytes()); // position.x
        modf[12..16].copy_from_slice(&20.0f32.to_le_bytes()); // position.y
        modf[16..20].copy_from_slice(&30.0f32.to_le_bytes()); // position.z
        modf[60..62].copy_from_slice(&3u16.to_le_bytes()); // name_set

        let mut wdt = chunk(*b"MPHD", &mphd);
        wdt.extend(chunk(*b"MAIN", &[0u8; 8]));
        wdt.extend(chunk(*b"MWMO", b"World\\wmo\\dungeon.wmo\0"));
        wdt.extend(chunk(*b"MODF", &modf));

        let parsed = parse_wdt(&wdt).expect("parse");
        assert!(!parsed.has_terrain);
        let gwmo = parsed.global_wmo.expect("global wmo");
        assert_eq!(gwmo.name, "World\\wmo\\dungeon.wmo");
        assert_eq!(gwmo.unique_id, 0xFFFF_FFFF);
        // `nameSet` is the reference's `ModelSpawn::adtId` and keys `WMOAreaTable.dbc`; it sits at
        // offset 60, after flags(56) and doodad_set(58).
        assert_eq!(gwmo.name_set, 3);
        assert!((gwmo.position[0] - 10.0).abs() < 1e-6);
        assert!((gwmo.position[2] - 30.0).abs() < 1e-6);
    }

    #[test]
    fn missing_tag_returns_none() {
        let wdt = chunk(*b"MPHD", &[0u8; 32]);
        assert!(find_chunk(&wdt, *b"MODF").is_none());
    }
}
