//! `GameObject` display models: the collision mesh a *spawned* game object occludes with.
//!
//! The static collision tiles hold only what the map files place; a game object created at runtime
//! (a door swinging shut, a summoned ice block) carries its own model and is tracked separately, in
//! the dynamic tree. This module owns the offline half of that: reading
//! `GameObjectDisplayInfo.dbc`, decoding each referenced `.m2`/`.wmo` collision mesh once, and
//! serialising the whole set into a single artifact the server maps at startup.
//!
//! It replaces the reference's two-part arrangement — the vmap extractor's `ExtractGameobjectModels`
//! writes `GameObjectModels.dtree` (display id → model name + bounds) and one `.vmo` per model,
//! which `LoadGameObjectModelList` + `VMapManager2::acquireModelInstance` then reunite at runtime.
//! One file, one lookup, same content.
//!
//! Selection matches the reference exactly: a display row is included only when its model file
//! parses **and carries collision geometry** (`Model::open` bails on `nBoundingTriangles == 0`, and
//! `GameObjectModel::initialize` additionally drops zero-bounds models). Everything else has no
//! model at all and therefore never occludes.
//!
//! upstream: `classic/contrib/vmap_extractor/vmapextract/gameobject_extract.cpp`
//! `ExtractGameobjectModels` + classic/src/game/vmap/GameObjectModel.cpp `LoadGameObjectModelList`

use std::collections::HashMap;

use glam::Vec3;

use crate::GeomError;

/// Artifact magic + version. Bumped whenever the layout below changes.
const MAGIC: &[u8; 8] = b"OMGOMDL1";

/// One display model's collision mesh, in the model's own local space.
///
/// The frame is the raw client model frame — the reference's `.vmo` is the same thing (its
/// extractor applies `fixCoordSystem` on read and the inverse swap on write, which cancel), so a
/// placed instance is `position + Rz(orientation) · (vertex · scale)`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GameObjectMesh {
    /// Model-local vertices.
    pub verts: Vec<Vec3>,
    /// Triangles as indices into [`verts`](Self::verts).
    pub tris: Vec<[u32; 3]>,
}

impl GameObjectMesh {
    /// Builds a mesh from independent model-space triangles — the fixture seam for tests that need
    /// a collidable display model without a client install.
    #[must_use]
    pub fn from_triangles(triangles: &[[(f32, f32, f32); 3]]) -> Self {
        let mut mesh = Self::default();
        // Vertices are appended three at a time, so the next triangle's base index is a running
        // count; the caller's winding order is kept.
        let mut base: u32 = 0;
        for tri in triangles {
            mesh.verts
                .extend(tri.iter().map(|v| Vec3::new(v.0, v.1, v.2)));
            mesh.tris.push([base, base + 1, base + 2]);
            base += 3;
        }
        mesh
    }

    /// Whether the mesh carries no triangles.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tris.is_empty()
    }

    /// The model-local axis-aligned bounds `(min, max)`, or `None` for an empty mesh.
    #[must_use]
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let mut iter = self.verts.iter();
        let first = *iter.next()?;
        Some(iter.fold((first, first), |(lo, hi), &v| (lo.min(v), hi.max(v))))
    }
}

/// Every collidable game-object display model, keyed by `GameObjectDisplayInfo` id.
///
/// Models are deduplicated by file path: the several hundred display rows that share a model share
/// one mesh here too, exactly as the reference's `acquireModelInstance` refcounts one `WorldModel`
/// per name.
#[derive(Debug, Clone, Default)]
pub struct GameObjectModels {
    meshes: Vec<GameObjectMesh>,
    by_display: HashMap<u32, u32>,
}

impl GameObjectModels {
    /// The collision mesh for `display_id`, or `None` when that display has no collidable model —
    /// the reference's `model_list.find(...) == end()`, which leaves the game object with no
    /// `m_model` and therefore no occlusion at all.
    #[must_use]
    pub fn get(&self, display_id: u32) -> Option<&GameObjectMesh> {
        let index = *self.by_display.get(&display_id)? as usize;
        self.meshes.get(index)
    }

    /// How many display ids resolve to a collidable model.
    #[must_use]
    pub fn display_count(&self) -> usize {
        self.by_display.len()
    }

    /// How many distinct meshes are held (display ids sharing a model share a mesh).
    #[must_use]
    pub fn mesh_count(&self) -> usize {
        self.meshes.len()
    }

    /// Whether nothing at all was extracted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_display.is_empty()
    }

    /// Serialises the set into the runtime artifact.
    ///
    /// Layout, all little-endian: magic (8 bytes), mesh count, then per mesh `vertex_count`,
    /// `triangle_count`, the vertices as `f32` triples and the triangles as `u32` triples; finally
    /// the display-id table as `count` then `(display_id, mesh_index)` pairs.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&u32::try_from(self.meshes.len()).unwrap_or(0).to_le_bytes());
        for mesh in &self.meshes {
            out.extend_from_slice(&u32::try_from(mesh.verts.len()).unwrap_or(0).to_le_bytes());
            out.extend_from_slice(&u32::try_from(mesh.tris.len()).unwrap_or(0).to_le_bytes());
            for v in &mesh.verts {
                out.extend_from_slice(&v.x.to_le_bytes());
                out.extend_from_slice(&v.y.to_le_bytes());
                out.extend_from_slice(&v.z.to_le_bytes());
            }
            for tri in &mesh.tris {
                for index in tri {
                    out.extend_from_slice(&index.to_le_bytes());
                }
            }
        }
        let mut pairs: Vec<(u32, u32)> = self
            .by_display
            .iter()
            .map(|(&display, &index)| (display, index))
            .collect();
        // Sorted so the artifact is reproducible across runs (the map's iteration order is not).
        pairs.sort_unstable();
        out.extend_from_slice(&u32::try_from(pairs.len()).unwrap_or(0).to_le_bytes());
        for (display, index) in pairs {
            out.extend_from_slice(&display.to_le_bytes());
            out.extend_from_slice(&index.to_le_bytes());
        }
        out
    }

    /// Parses the runtime artifact written by [`encode`](Self::encode).
    ///
    /// # Errors
    /// Returns [`GeomError::Io`] when the bytes are truncated, carry the wrong magic, or name a
    /// mesh index / vertex index that does not exist.
    pub fn decode(bytes: &[u8]) -> Result<Self, GeomError> {
        let mut cursor = Reader::new(bytes);
        if cursor.take(MAGIC.len()) != Some(MAGIC.as_slice()) {
            return Err(GeomError::Io("not a gameobject-model artifact".to_owned()));
        }
        let mesh_count = cursor.u32()?;
        let mut meshes = Vec::with_capacity(mesh_count as usize);
        for _ in 0..mesh_count {
            let vertex_count = cursor.u32()?;
            let triangle_count = cursor.u32()?;
            let mut verts = Vec::with_capacity(vertex_count as usize);
            for _ in 0..vertex_count {
                verts.push(Vec3::new(cursor.f32()?, cursor.f32()?, cursor.f32()?));
            }
            let mut tris = Vec::with_capacity(triangle_count as usize);
            for _ in 0..triangle_count {
                let tri = [cursor.u32()?, cursor.u32()?, cursor.u32()?];
                if tri.iter().any(|&i| i >= vertex_count) {
                    return Err(GeomError::Io(
                        "gameobject model triangle indexes a missing vertex".to_owned(),
                    ));
                }
                tris.push(tri);
            }
            meshes.push(GameObjectMesh { verts, tris });
        }
        let pair_count = cursor.u32()?;
        let mut by_display = HashMap::with_capacity(pair_count as usize);
        for _ in 0..pair_count {
            let display = cursor.u32()?;
            let index = cursor.u32()?;
            if index >= mesh_count {
                return Err(GeomError::Io(
                    "gameobject display id points at a missing mesh".to_owned(),
                ));
            }
            by_display.insert(display, index);
        }
        Ok(Self { meshes, by_display })
    }

    /// Stores `mesh` and returns its index, or `None` past `u32::MAX` meshes.
    pub(crate) fn push_mesh(&mut self, mesh: GameObjectMesh) -> Option<u32> {
        let index = u32::try_from(self.meshes.len()).ok()?;
        self.meshes.push(mesh);
        Some(index)
    }

    /// Points `display_id` at an already-stored mesh.
    pub(crate) fn bind_display(&mut self, display_id: u32, mesh_index: u32) {
        self.by_display.insert(display_id, mesh_index);
    }
}

/// A little-endian cursor over the artifact bytes.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(len)?;
        let slice = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(slice)
    }

    fn u32(&mut self) -> Result<u32, GeomError> {
        let bytes = self
            .take(4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .ok_or_else(|| GeomError::Io("gameobject model artifact truncated".to_owned()))?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn f32(&mut self) -> Result<f32, GeomError> {
        Ok(f32::from_bits(self.u32()?))
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::{GameObjectMesh, GameObjectModels};

    /// A two-display set where both displays share one mesh, to pin the artifact round-trip and the
    /// mesh sharing the encoder relies on.
    fn set() -> GameObjectModels {
        let mut models = GameObjectModels::default();
        let mesh = || GameObjectMesh {
            verts: vec![
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(0.0, 1.0, 2.5),
            ],
            tris: vec![[0, 1, 2]],
        };
        // Two displays share `block.m2`; a third has its own model.
        let shared = models.push_mesh(mesh()).expect("first mesh");
        models.bind_display(10, shared);
        models.bind_display(11, shared);
        let own = models.push_mesh(mesh()).expect("second mesh");
        models.bind_display(12, own);
        models
    }

    #[test]
    fn displays_sharing_a_model_share_one_mesh() {
        let models = set();
        assert_eq!(models.display_count(), 3);
        assert_eq!(models.mesh_count(), 2, "the repeated path is stored once");
        assert!(models.get(10).is_some());
        assert!(models.get(99).is_none(), "an unmodelled display has none");
    }

    #[test]
    fn the_artifact_round_trips() {
        let models = set();
        let bytes = models.encode();
        let back = GameObjectModels::decode(&bytes).expect("decode");
        assert_eq!(back.display_count(), models.display_count());
        assert_eq!(back.mesh_count(), models.mesh_count());
        assert_eq!(back.get(11), models.get(11));
        // Encoding is stable, so a rebuilt artifact is byte-identical.
        assert_eq!(back.encode(), bytes);
    }

    #[test]
    fn a_corrupt_artifact_is_rejected_rather_than_indexing_out_of_range() {
        assert!(GameObjectModels::decode(b"not-an-artifact").is_err());
        let mut truncated = set().encode();
        truncated.truncate(20);
        assert!(GameObjectModels::decode(&truncated).is_err());
    }

    #[test]
    fn bounds_span_every_vertex() {
        let mesh = GameObjectMesh {
            verts: vec![Vec3::new(-2.0, 1.0, -4.0), Vec3::new(1.5, -1.0, 24.0)],
            tris: Vec::new(),
        };
        let (lo, hi) = mesh.bounds().expect("two vertices");
        assert_eq!(lo, Vec3::new(-2.0, -1.0, -4.0));
        assert_eq!(hi, Vec3::new(1.5, 1.0, 24.0));
        assert!(GameObjectMesh::default().bounds().is_none());
    }
}
