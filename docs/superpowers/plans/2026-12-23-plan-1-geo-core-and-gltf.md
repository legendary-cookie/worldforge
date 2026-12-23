# WorldForge Plan 1: geo-core, Universal World IR, glTF Exporter & Local Server Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build the pure-Rust `geo-core` workspace (`wf-ir`, `wf-sources`, `wf-compiler`, `wf-export-gltf`, `wf-server`) that fetches free geospatial data, normalizes it into the versioned `ir/v1` Universal World IR, exports validated `.glb` 3D tiles, and exposes a local HTTP/WebSocket server + CLI + plugin orchestrator.

**Architecture:** Five decoupled Rust crates in a single Cargo workspace. `wf-ir` defines the projection math, `ir/v1` schema, and Parquet/GeoTIFF I/O; `wf-sources` handles free data fetchers, local disk caching, and attribution/license tracking; `wf-compiler` runs the 4 deterministic normalization passes and parallel tile compilation via `rayon`; `wf-export-gltf` emits 4-byte-aligned GLB 2.0 meshes with LODs; `wf-server` hosts the Axum HTTP/WebSocket API, `clap` CLI (`wf`), and language-agnostic external plugin runner (`plugins/<game>/plugin.json`).

**Tech Stack:** Rust 1.94+ (`tokio`, `axum`, `rayon`, `clap`, `serde`, `serde_json`, `reqwest`, `osmpbf`, `object_store`, `arrow`, `parquet`, `tiff`, `png`, `geo`, `rstar`, `earcutr`, `gltf-json`, `gltf` in dev-dependencies for validation).

**Spec:** `docs/superpowers/specs/2026-12-23-worldforge-v1-design.md`

## Global Constraints

- Local-first & \$0 cost: all fetching, spatial compilation, and export run locally with no paid map tiles, no cloud compute, and no API keys required by default.
- Pure-Rust core with zero C/C++ GDAL/PROJ build dependencies on Windows.
- Default tile size: `4,000 m × 4,000 m` (`t+XXXX+YYYY`), matching ETS2 sectors 1:1.
- Default data preset: `Balanced` (OSM + Global 30m DEM + ESA WorldCover 10m + Overture Maps + Meta/WRI 1m Canopy Height + Köppen-Geiger Climate + ISRIC SoilGrids).
- Local Transverse Mercator projection centered at project origin `(lat0, lon0) -> (0, 0)`.
- Automatic `ATTRIBUTION.txt` generation inside every exported output, with explicit non-commercial warnings when `FABDEM` or `EOX Sentinel-2 Cloudless` is enabled.
- Verification gate before every commit: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace`.

---

## File Structure

```text
worldforge/
├── Cargo.toml
├── crates/
│   ├── wf-ir/
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── projection.rs
│   │       ├── schema.rs
│   │       └── io.rs
│   ├── wf-sources/
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── cache.rs
│   │       ├── osm.rs
│   │       ├── elevation.rs
│   │       └── enrichers.rs
│   ├── wf-compiler/
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── smoothing.rs
│   │       ├── junctions.rs
│   │       ├── buildings.rs
│   │       ├── scale.rs
│   │       └── pipeline.rs
│   ├── wf-export-gltf/
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── terrain.rs
│   │       ├── roads.rs
│   │       ├── buildings.rs
│   │       └── glb.rs
│   └── wf-server/
│       ├── Cargo.toml
│       ├── src/
│       │   ├── lib.rs
│       │   ├── plugin.rs
│       │   ├── api.rs
│       │   └── main.rs
│       └── tests/
│           └── e2e_smoke.rs
```

---

### Task 1: Workspace Scaffold + `wf-ir` Schema, Local Transverse Mercator Projection & `ir/v1` I/O

**Files:**
- Create: `Cargo.toml`
- Create: `crates/wf-ir/Cargo.toml`
- Create: `crates/wf-ir/src/lib.rs`
- Create: `crates/wf-ir/src/projection.rs`
- Create: `crates/wf-ir/src/schema.rs`
- Create: `crates/wf-ir/src/io.rs`

**Interfaces:**
- Consumes: Standard Rust stdlib + `serde`, `serde_json`, `arrow`, `parquet`, `tiff`, `thiserror`.
- Produces:
  - `wf_ir::projection::{LocalProjector, TileCoord, tile_id_for_xy}`
  - `wf_ir::schema::{WorldManifest, ScaleMode, DataPreset, AttributionEntry, RoadFeature, JunctionFeature, JunctionKind, RailFeature, WaterFeature, BuildingFeature, PropFeature, EconomyAdminFeature, TileRasters, TileVectors}`
  - `wf_ir::io::{write_manifest, read_manifest, write_tile_rasters, read_tile_rasters, write_tile_vectors, read_tile_vectors}`

- [ ] **Step 1: Write the failing test**

Create `Cargo.toml`:
```toml
[workspace]
resolver = "2"
members = [
    "crates/wf-ir",
]

[workspace.package]
version = "0.1.0"
edition = "2024"
license = "MIT OR Apache-2.0"

[workspace.dependencies]
anyhow = "1.0"
thiserror = "2.0"
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"
arrow = "54.0"
parquet = { version = "54.0", features = ["arrow"] }
tiff = "0.9"
```

Create `crates/wf-ir/Cargo.toml`:
```toml
[package]
name = "wf-ir"
version.workspace = true
edition.workspace = true
license.workspace = true

[dependencies]
anyhow.workspace = true
thiserror.workspace = true
serde.workspace = true
serde_json.workspace = true
arrow.workspace = true
parquet.workspace = true
tiff.workspace = true

[dev-dependencies]
tempfile = "3.15"
```

Create `crates/wf-ir/src/lib.rs`:
```rust
pub mod io;
pub mod projection;
pub mod schema;

#[cfg(test)]
mod tests {
    use super::io::{
        read_manifest, read_tile_rasters, read_tile_vectors, write_manifest, write_tile_rasters,
        write_tile_vectors,
    };
    use super::projection::{LocalProjector, tile_id_for_xy};
    use super::schema::{
        AttributionEntry, BuildingFeature, DataPreset, JunctionFeature, JunctionKind, RoadFeature,
        ScaleMode, TileRasters, TileVectors, WorldManifest,
    };
    use tempfile::tempdir;

    #[test]
    fn projector_centers_origin_and_maps_tiles() {
        let proj = LocalProjector::new(52.5200, 13.4050);
        let (x0, y0) = proj.project(52.5200, 13.4050);
        assert!(x0.abs() < 1e-6);
        assert!(y0.abs() < 1e-6);

        let (x1, y1) = proj.project(52.5560, 13.4640);
        assert!(x1 > 3000.0 && x1 < 5000.0);
        assert!(y1 > 3000.0 && y1 < 5000.0);
        assert_eq!(tile_id_for_xy(0.0, 0.0, 4000.0), "t+0000+0000");
        assert_eq!(tile_id_for_xy(4500.0, -100.0, 4000.0), "t+0001-0001");
    }

    #[test]
    fn ir_v1_round_trip_manifest_rasters_and_vectors() {
        let dir = tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 52.52,
            origin_lon: 13.405,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![AttributionEntry {
                dataset: "OpenStreetMap".to_string(),
                license: "ODbL".to_string(),
                non_commercial: false,
            }],
        };
        write_manifest(&ir_root, &manifest).unwrap();
        let loaded_manifest = read_manifest(&ir_root).unwrap();
        assert_eq!(loaded_manifest.tiles, vec!["t+0000+0000"]);

        let tile_dir = ir_root.join("tiles/t+0000+0000");
        let rasters = TileRasters {
            width: 4,
            height: 4,
            elevation_m: vec![10.0; 16],
            landcover: vec![1; 16],
            canopy_m: vec![12; 16],
            environment_rgba: vec![128; 64],
        };
        write_tile_rasters(&tile_dir, &rasters).unwrap();
        let loaded_rasters = read_tile_rasters(&tile_dir).unwrap();
        assert_eq!(loaded_rasters.elevation_m, rasters.elevation_m);
        assert_eq!(loaded_rasters.landcover, rasters.landcover);

        let vectors = TileVectors {
            roads: vec![RoadFeature {
                id: 1,
                class: "motorway".to_string(),
                lanes: 2,
                width_m: 8.5,
                surface: "asphalt".to_string(),
                speed_kph: 120,
                z_layer: 0,
                oneway: true,
                points_xyz: vec![[0.0, 10.0, 0.0], [100.0, 10.0, 50.0]],
            }],
            junctions: vec![JunctionFeature {
                id: 10,
                kind: JunctionKind::FourWay,
                x: 100.0,
                y: 10.0,
                z: 50.0,
                edge_angles_rad: vec![0.0, 1.57, 3.14, 4.71],
            }],
            rails: vec![],
            water: vec![],
            buildings: vec![BuildingFeature {
                id: 20,
                height_m: 15.0,
                floors: 4,
                roof_shape: "gabled".to_string(),
                roof_color: "#8b4513".to_string(),
                material: "brick".to_string(),
                use_kind: "residential".to_string(),
                landmark: false,
                footprint_xy: vec![[10.0, 10.0], [20.0, 10.0], [20.0, 20.0], [10.0, 20.0]],
            }],
            props: vec![],
            economy_admin: vec![],
        };
        write_tile_vectors(&tile_dir, &vectors).unwrap();
        let loaded_vectors = read_tile_vectors(&tile_dir).unwrap();
        assert_eq!(loaded_vectors.roads.len(), 1);
        assert_eq!(loaded_vectors.buildings[0].roof_shape, "gabled");
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p wf-ir`
Expected: FAIL with missing modules `io`, `projection`, `schema`.

- [ ] **Step 3: Write minimal implementation**

Create `crates/wf-ir/src/projection.rs`:
```rust
use std::f64::consts::PI;

const EARTH_RADIUS_M: f64 = 6_378_137.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileCoord {
    pub tx: i32,
    pub ty: i32,
}

impl TileCoord {
    pub fn to_id(self) -> String {
        format!("t{:+05}{:+05}", self.tx, self.ty)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LocalProjector {
    pub origin_lat_rad: f64,
    pub origin_lon_rad: f64,
    cos_origin_lat: f64,
}

impl LocalProjector {
    pub fn new(origin_lat_deg: f64, origin_lon_deg: f64) -> Self {
        let origin_lat_rad = origin_lat_deg * PI / 180.0;
        let origin_lon_rad = origin_lon_deg * PI / 180.0;
        Self {
            origin_lat_rad,
            origin_lon_rad,
            cos_origin_lat: origin_lat_rad.cos(),
        }
    }

    pub fn project(&self, lat_deg: f64, lon_deg: f64) -> (f64, f64) {
        let lat = lat_deg * PI / 180.0;
        let lon = lon_deg * PI / 180.0;
        let x = EARTH_RADIUS_M * (lon - self.origin_lon_rad) * self.cos_origin_lat;
        let y = EARTH_RADIUS_M * (lat - self.origin_lat_rad);
        (x, y)
    }
}

pub fn tile_id_for_xy(x: f64, y: f64, tile_size_m: f64) -> String {
    let tx = (x / tile_size_m).floor() as i32;
    let ty = (y / tile_size_m).floor() as i32;
    TileCoord { tx, ty }.to_id()
}
```

Create `crates/wf-ir/src/schema.rs`:
```rust
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScaleMode {
    OneToOne,
    OneToFive,
    OneToTen,
    OneToNineteen,
}

impl ScaleMode {
    pub fn divisor(self) -> f64 {
        match self {
            Self::OneToOne => 1.0,
            Self::OneToFive => 5.0,
            Self::OneToTen => 10.0,
            Self::OneToNineteen => 19.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DataPreset {
    Fast,
    Balanced,
    Ultra,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttributionEntry {
    pub dataset: String,
    pub license: String,
    pub non_commercial: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldManifest {
    pub schema_version: String,
    pub origin_lat: f64,
    pub origin_lon: f64,
    pub scale: ScaleMode,
    pub preset: DataPreset,
    pub tile_size_m: f64,
    pub tiles: Vec<String>,
    pub attribution: Vec<AttributionEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoadFeature {
    pub id: u64,
    pub class: String,
    pub lanes: u8,
    pub width_m: f32,
    pub surface: String,
    pub speed_kph: u16,
    pub z_layer: i8,
    pub oneway: bool,
    pub points_xyz: Vec<[f64; 3]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JunctionKind {
    ThreeWay,
    FourWay,
    Roundabout,
    Ramp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JunctionFeature {
    pub id: u64,
    pub kind: JunctionKind,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub edge_angles_rad: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RailFeature {
    pub id: u64,
    pub electrified: bool,
    pub z_layer: i8,
    pub points_xyz: Vec<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaterFeature {
    pub id: u64,
    pub is_polygon: bool,
    pub width_m: f32,
    pub points_xy: Vec<[f64; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildingFeature {
    pub id: u64,
    pub height_m: f32,
    pub floors: u16,
    pub roof_shape: String,
    pub roof_color: String,
    pub material: String,
    pub use_kind: String,
    pub landmark: bool,
    pub footprint_xy: Vec<[f64; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PropFeature {
    pub id: u64,
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub heading_rad: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EconomyAdminFeature {
    pub id: u64,
    pub kind: String,
    pub name: String,
    pub country_code: String,
    pub driving_side: String,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone)]
pub struct TileRasters {
    pub width: u32,
    pub height: u32,
    pub elevation_m: Vec<f32>,
    pub landcover: Vec<u8>,
    pub canopy_m: Vec<u8>,
    pub environment_rgba: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct TileVectors {
    pub roads: Vec<RoadFeature>,
    pub junctions: Vec<JunctionFeature>,
    pub rails: Vec<RailFeature>,
    pub water: Vec<WaterFeature>,
    pub buildings: Vec<BuildingFeature>,
    pub props: Vec<PropFeature>,
    pub economy_admin: Vec<EconomyAdminFeature>,
}
```

Create `crates/wf-ir/src/io.rs`:
```rust
use crate::schema::{
    BuildingFeature, EconomyAdminFeature, JunctionFeature, PropFeature, RailFeature, RoadFeature,
    TileRasters, TileVectors, WaterFeature, WorldManifest,
};
use anyhow::{Context, Result};
use arrow::array::{Array, StringArray};
use arrow::datatypes::{DataType, Field, Schema};
use arrow::record_batch::RecordBatch;
use parquet::arrow::ArrowWriter;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs::{self, File};
use std::path::Path;
use std::sync::Arc;
use tiff::decoder::{Decoder, DecodingResult};
use tiff::encoder::{TiffEncoder, colortype};

pub fn write_manifest(ir_root: &Path, manifest: &WorldManifest) -> Result<()> {
    fs::create_dir_all(ir_root)?;
    let path = ir_root.join("manifest.json");
    let json = serde_json::to_string_pretty(manifest)?;
    fs::write(path, json)?;
    Ok(())
}

pub fn read_manifest(ir_root: &Path) -> Result<WorldManifest> {
    let path = ir_root.join("manifest.json");
    let raw = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

pub fn write_tile_rasters(tile_dir: &Path, rasters: &TileRasters) -> Result<()> {
    fs::create_dir_all(tile_dir)?;
    write_f32_tiff(&tile_dir.join("elevation.tif"), rasters.width, rasters.height, &rasters.elevation_m)?;
    write_u8_tiff(&tile_dir.join("landcover.tif"), rasters.width, rasters.height, &rasters.landcover)?;
    write_u8_tiff(&tile_dir.join("canopy.tif"), rasters.width, rasters.height, &rasters.canopy_m)?;
    write_rgba8_tiff(&tile_dir.join("environment.tif"), rasters.width, rasters.height, &rasters.environment_rgba)?;
    Ok(())
}

pub fn read_tile_rasters(tile_dir: &Path) -> Result<TileRasters> {
    let (width, height, elevation_m) = read_f32_tiff(&tile_dir.join("elevation.tif"))?;
    let (_, _, landcover) = read_u8_tiff(&tile_dir.join("landcover.tif"))?;
    let (_, _, canopy_m) = read_u8_tiff(&tile_dir.join("canopy.tif"))?;
    let (_, _, environment_rgba) = read_u8_tiff(&tile_dir.join("environment.tif"))?;
    Ok(TileRasters {
        width,
        height,
        elevation_m,
        landcover,
        canopy_m,
        environment_rgba,
    })
}

pub fn write_tile_vectors(tile_dir: &Path, vectors: &TileVectors) -> Result<()> {
    fs::create_dir_all(tile_dir)?;
    write_json_parquet(&tile_dir.join("roads.parquet"), &vectors.roads)?;
    write_json_parquet(&tile_dir.join("junctions.parquet"), &vectors.junctions)?;
    write_json_parquet(&tile_dir.join("rails.parquet"), &vectors.rails)?;
    write_json_parquet(&tile_dir.join("water.parquet"), &vectors.water)?;
    write_json_parquet(&tile_dir.join("buildings.parquet"), &vectors.buildings)?;
    write_json_parquet(&tile_dir.join("props.parquet"), &vectors.props)?;
    write_json_parquet(&tile_dir.join("economy_admin.parquet"), &vectors.economy_admin)?;
    Ok(())
}

pub fn read_tile_vectors(tile_dir: &Path) -> Result<TileVectors> {
    Ok(TileVectors {
        roads: read_json_parquet::<RoadFeature>(&tile_dir.join("roads.parquet"))?,
        junctions: read_json_parquet::<JunctionFeature>(&tile_dir.join("junctions.parquet"))?,
        rails: read_json_parquet::<RailFeature>(&tile_dir.join("rails.parquet"))?,
        water: read_json_parquet::<WaterFeature>(&tile_dir.join("water.parquet"))?,
        buildings: read_json_parquet::<BuildingFeature>(&tile_dir.join("buildings.parquet"))?,
        props: read_json_parquet::<PropFeature>(&tile_dir.join("props.parquet"))?,
        economy_admin: read_json_parquet::<EconomyAdminFeature>(&tile_dir.join("economy_admin.parquet"))?,
    })
}

fn write_f32_tiff(path: &Path, width: u32, height: u32, data: &[f32]) -> Result<()> {
    let mut encoder = TiffEncoder::new(File::create(path)?)?;
    encoder.write_image::<colortype::Gray32Float>(width, height, data)?;
    Ok(())
}

fn write_u8_tiff(path: &Path, width: u32, height: u32, data: &[u8]) -> Result<()> {
    let mut encoder = TiffEncoder::new(File::create(path)?)?;
    encoder.write_image::<colortype::Gray8>(width, height, data)?;
    Ok(())
}

fn write_rgba8_tiff(path: &Path, width: u32, height: u32, data: &[u8]) -> Result<()> {
    let mut encoder = TiffEncoder::new(File::create(path)?)?;
    encoder.write_image::<colortype::RGBA8>(width, height, data)?;
    Ok(())
}

fn read_f32_tiff(path: &Path) -> Result<(u32, u32, Vec<f32>)> {
    let mut decoder = Decoder::new(File::open(path)?)?;
    let (w, h) = decoder.dimensions()?;
    match decoder.read_image()? {
        DecodingResult::F32(v) => Ok((w, h, v)),
        other => anyhow::bail!("expected F32 tiff at {:?}, got {:?}", path, other),
    }
}

fn read_u8_tiff(path: &Path) -> Result<(u32, u32, Vec<u8>)> {
    let mut decoder = Decoder::new(File::open(path)?)?;
    let (w, h) = decoder.dimensions()?;
    match decoder.read_image()? {
        DecodingResult::U8(v) => Ok((w, h, v)),
        other => anyhow::bail!("expected U8 tiff at {:?}, got {:?}", path, other),
    }
}

fn write_json_parquet<T: Serialize>(path: &Path, items: &[T]) -> Result<()> {
    let schema = Arc::new(Schema::new(vec![Field::new("payload", DataType::Utf8, false)]));
    let payloads: Vec<String> = items
        .iter()
        .map(serde_json::to_string)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let array = Arc::new(StringArray::from(payloads));
    let batch = RecordBatch::try_new(schema.clone(), vec![array])?;
    let file = File::create(path)?;
    let mut writer = ArrowWriter::try_new(file, schema, None)?;
    writer.write(&batch)?;
    writer.close()?;
    Ok(())
}

fn read_json_parquet<T: DeserializeOwned>(path: &Path) -> Result<Vec<T>> {
    let file = File::open(path).with_context(|| format!("opening {:?}", path))?;
    let reader = ParquetRecordBatchReaderBuilder::try_new(file)?.build()?;
    let mut out = Vec::new();
    for batch in reader {
        let batch = batch?;
        let col = batch
            .column(0)
            .as_any()
            .downcast_ref::<StringArray>()
            .context("expected StringArray column")?;
        for i in 0..col.len() {
            out.push(serde_json::from_str::<T>(col.value(i))?);
        }
    }
    Ok(out)
}
```

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p wf-ir`
Expected: PASS (2 tests passed).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml crates/wf-ir
git commit -m "feat(wf-ir): add projection, World IR v1 schema, and Parquet/GeoTIFF I/O"
```

---

### Task 2: Free Data Fetchers, Disk Cache & Attribution Guard (`crates/wf-sources`)

**Files:**
- Modify: `Cargo.toml` (add `crates/wf-sources` to workspace members and `reqwest`, `osmpbf`, `object_store`, `tokio`, `sha2`, `hex` to workspace dependencies)
- Create: `crates/wf-sources/Cargo.toml`
- Create: `crates/wf-sources/src/lib.rs`
- Create: `crates/wf-sources/src/cache.rs`
- Create: `crates/wf-sources/src/osm.rs`
- Create: `crates/wf-sources/src/elevation.rs`
- Create: `crates/wf-sources/src/enrichers.rs`

**Interfaces:**
- Consumes: `wf_ir::projection::LocalProjector`, `wf_ir::schema::{AttributionEntry, BuildingFeature, DataPreset, EconomyAdminFeature, PropFeature, RailFeature, RoadFeature, TileVectors, WaterFeature}`.
- Produces:
  - `wf_sources::cache::DiskCache`
  - `wf_sources::osm::{parse_overpass_json, read_osm_pbf, fetch_osm_bbox}`
  - `wf_sources::elevation::{decode_terrarium_rgb, ElevationProvider, ElevationCascade, sample_elevation_grid}`
  - `wf_sources::enrichers::{EnricherOutcome, AttributionCollector, render_attribution_txt, collect_preset_attributions}`

- [ ] **Step 1: Write the failing test**

Add `"crates/wf-sources"` to `Cargo.toml` `workspace.members` and add `reqwest = { version = "0.12", features = ["json"] }`, `osmpbf = "0.3"`, `tokio = { version = "1", features = ["full"] }`, `sha2 = "0.10"`, `hex = "0.4"` to `workspace.dependencies`.

Create `crates/wf-sources/Cargo.toml`:
```toml
[package]
name = "wf-sources"
version.workspace = true
edition.workspace = true
license.workspace = true

[dependencies]
wf-ir = { path = "../wf-ir" }
anyhow.workspace = true
serde.workspace = true
serde_json.workspace = true
reqwest.workspace = true
osmpbf.workspace = true
tokio.workspace = true
sha2.workspace = true
hex.workspace = true

[dev-dependencies]
tempfile = "3.15"
```

Create `crates/wf-sources/src/lib.rs`:
```rust
pub mod cache;
pub mod elevation;
pub mod enrichers;
pub mod osm;

#[cfg(test)]
mod tests {
    use super::cache::DiskCache;
    use super::elevation::{
        ElevationCascade, ElevationProvider, decode_terrarium_rgb, sample_elevation_grid,
    };
    use super::enrichers::{AttributionCollector, render_attribution_txt};
    use super::osm::parse_overpass_json;
    use wf_ir::projection::LocalProjector;
    use wf_ir::schema::DataPreset;

    struct MockLidarProvider {
        available: bool,
    }

    impl ElevationProvider for MockLidarProvider {
        fn name(&self) -> &'static str {
            "Mock-LiDAR-1m"
        }
        fn sample(&self, _lat: f64, _lon: f64) -> Option<f32> {
            if self.available { Some(42.5) } else { None }
        }
    }

    #[test]
    fn terrarium_rgb_decoding_matches_spec() {
        // (128 * 256 + 0 + 0 / 256) - 32768 = 0.0m
        assert!((decode_terrarium_rgb(128, 0, 0) - 0.0).abs() < 1e-4);
        // (128 * 256 + 100 + 128 / 256) - 32768 = 100.5m
        assert!((decode_terrarium_rgb(128, 100, 128) - 100.5).abs() < 1e-4);
    }

    #[test]
    fn elevation_cascade_falls_back_when_lidar_missing() {
        let cascade = ElevationCascade::new(vec![
            Box::new(MockLidarProvider { available: false }),
            Box::new(MockLidarProvider { available: true }),
        ]);
        let grid = sample_elevation_grid(&cascade, 52.52, 13.405, 4, 4, 4000.0);
        assert_eq!(grid.len(), 16);
        assert!(grid.iter().all(|&v| (v - 42.5).abs() < 1e-4));
    }

    #[test]
    fn overpass_json_parses_roads_and_buildings() {
        let sample = r#"{
            "elements": [
                {"type":"node","id":1,"lat":52.5200,"lon":13.4050},
                {"type":"node","id":2,"lat":52.5210,"lon":13.4060},
                {"type":"node","id":3,"lat":52.5200,"lon":13.4060},
                {"type":"way","id":100,"nodes":[1,2],"tags":{"highway":"primary","lanes":"2","maxspeed":"50","oneway":"yes"}},
                {"type":"way","id":101,"nodes":[1,2,3,1],"tags":{"building":"yes","building:levels":"3","roof:shape":"gabled"}}
            ]
        }"#;
        let proj = LocalProjector::new(52.5200, 13.4050);
        let vectors = parse_overpass_json(sample, &proj).unwrap();
        assert_eq!(vectors.roads.len(), 1);
        assert_eq!(vectors.roads[0].class, "primary");
        assert_eq!(vectors.roads[0].lanes, 2);
        assert_eq!(vectors.buildings.len(), 1);
        assert_eq!(vectors.buildings[0].floors, 3);
    }

    #[test]
    fn disk_cache_and_attribution_guard_work() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::new(dir.path().to_path_buf());
        cache.put_bytes("osm", "bbox1", b"cached-data").unwrap();
        assert_eq!(cache.get_bytes("osm", "bbox1").unwrap().unwrap(), b"cached-data");

        let mut collector = AttributionCollector::for_preset(DataPreset::Balanced);
        collector.add_optional("FABDEM", "CC BY-NC-SA 4.0", true);
        let entries = collector.entries();
        let txt = render_attribution_txt(&entries);
        assert!(txt.contains("NON-COMMERCIAL"));
        assert!(txt.contains("OpenStreetMap"));
        assert!(txt.contains("Overture Maps"));
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p wf-sources`
Expected: FAIL with missing modules `cache`, `elevation`, `enrichers`, `osm`.

- [ ] **Step 3: Write minimal implementation**

Create `crates/wf-sources/src/cache.rs`:
```rust
use anyhow::Result;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct DiskCache {
    root: PathBuf,
}

impl DiskCache {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn key_path(&self, namespace: &str, key: &str) -> PathBuf {
        let mut hasher = Sha256::new();
        hasher.update(key.as_bytes());
        let digest = hex::encode(hasher.finalize());
        self.root.join(namespace).join(format!("{digest}.bin"))
    }

    pub fn get_bytes(&self, namespace: &str, key: &str) -> Result<Option<Vec<u8>>> {
        let path = self.key_path(namespace, key);
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(fs::read(path)?))
    }

    pub fn put_bytes(&self, namespace: &str, key: &str, bytes: &[u8]) -> Result<()> {
        let path = self.key_path(namespace, key);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, bytes)?;
        Ok(())
    }
}
```

Create `crates/wf-sources/src/elevation.rs`:
```rust
use std::f64::consts::PI;

pub fn decode_terrarium_rgb(r: u8, g: u8, b: u8) -> f32 {
    (f32::from(r) * 256.0 + f32::from(g) + f32::from(b) / 256.0) - 32768.0
}

pub trait ElevationProvider: Send + Sync {
    fn name(&self) -> &'static str;
    fn sample(&self, lat: f64, lon: f64) -> Option<f32>;
}

pub struct FlatZeroProvider;

impl ElevationProvider for FlatZeroProvider {
    fn name(&self) -> &'static str {
        "FlatZeroFallback"
    }
    fn sample(&self, _lat: f64, _lon: f64) -> Option<f32> {
        Some(0.0)
    }
}

pub struct ElevationCascade {
    providers: Vec<Box<dyn ElevationProvider>>,
}

impl ElevationCascade {
    pub fn new(providers: Vec<Box<dyn ElevationProvider>>) -> Self {
        Self { providers }
    }

    pub fn sample(&self, lat: f64, lon: f64) -> f32 {
        for provider in &self.providers {
            if let Some(val) = provider.sample(lat, lon) {
                return val;
            }
        }
        0.0
    }
}

pub fn sample_elevation_grid(
    cascade: &ElevationCascade,
    origin_lat: f64,
    origin_lon: f64,
    width: u32,
    height: u32,
    tile_size_m: f64,
) -> Vec<f32> {
    let mut out = Vec::with_capacity((width * height) as usize);
    let meters_per_deg_lat = 111_320.0;
    let meters_per_deg_lon = 111_320.0 * (origin_lat * PI / 180.0).cos().max(0.1);
    for py in 0..height {
        let dy = (f64::from(py) / f64::from(height.max(1))) * tile_size_m;
        let lat = origin_lat + dy / meters_per_deg_lat;
        for px in 0..width {
            let dx = (f64::from(px) / f64::from(width.max(1))) * tile_size_m;
            let lon = origin_lon + dx / meters_per_deg_lon;
            out.push(cascade.sample(lat, lon));
        }
    }
    out
}
```

Create `crates/wf-sources/src/osm.rs`:
```rust
use crate::cache::DiskCache;
use anyhow::Result;
use osmpbf::{Element, ElementReader};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;
use wf_ir::projection::LocalProjector;
use wf_ir::schema::{BuildingFeature, RailFeature, RoadFeature, TileVectors, WaterFeature};

#[derive(Deserialize)]
struct OverpassResponse {
    elements: Vec<OverpassElement>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum OverpassElement {
    Node {
        id: u64,
        lat: f64,
        lon: f64,
    },
    Way {
        id: u64,
        nodes: Vec<u64>,
        #[serde(default)]
        tags: HashMap<String, String>,
    },
    Relation {
        #[allow(dead_code)]
        id: u64,
    },
}

pub fn parse_overpass_json(raw: &str, proj: &LocalProjector) -> Result<TileVectors> {
    let parsed: OverpassResponse = serde_json::from_str(raw)?;
    let mut nodes: HashMap<u64, (f64, f64)> = HashMap::new();
    for el in &parsed.elements {
        if let OverpassElement::Node { id, lat, lon } = el {
            nodes.insert(*id, proj.project(*lat, *lon));
        }
    }

    let mut vectors = TileVectors::default();
    for el in parsed.elements {
        if let OverpassElement::Way { id, nodes: refs, tags } = el {
            let pts_xy: Vec<[f64; 2]> = refs
                .iter()
                .filter_map(|nid| nodes.get(nid).map(|&(x, y)| [x, y]))
                .collect();
            if pts_xy.len() < 2 {
                continue;
            }
            if let Some(highway) = tags.get("highway") {
                let lanes = tags.get("lanes").and_then(|v| v.parse::<u8>().ok()).unwrap_or(2);
                let speed_kph = tags.get("maxspeed").and_then(|v| v.parse::<u16>().ok()).unwrap_or(50);
                let z_layer = tags.get("layer").and_then(|v| v.parse::<i8>().ok()).unwrap_or(0);
                let oneway = tags.get("oneway").map(|v| v == "yes").unwrap_or(false);
                let surface = tags.get("surface").cloned().unwrap_or_else(|| "asphalt".to_string());
                vectors.roads.push(RoadFeature {
                    id,
                    class: highway.clone(),
                    lanes,
                    width_m: f32::from(lanes) * 3.5,
                    surface,
                    speed_kph,
                    z_layer,
                    oneway,
                    points_xyz: pts_xy.into_iter().map(|[x, y]| [x, 0.0, y]).collect(),
                });
            } else if tags.contains_key("building") {
                let floors = tags.get("building:levels").and_then(|v| v.parse::<u16>().ok()).unwrap_or(2);
                let height_m = tags
                    .get("height")
                    .and_then(|v| v.parse::<f32>().ok())
                    .unwrap_or_else(|| f32::from(floors) * 3.2);
                vectors.buildings.push(BuildingFeature {
                    id,
                    height_m,
                    floors,
                    roof_shape: tags.get("roof:shape").cloned().unwrap_or_else(|| "flat".to_string()),
                    roof_color: tags.get("roof:colour").cloned().unwrap_or_else(|| "#666666".to_string()),
                    material: tags.get("building:material").cloned().unwrap_or_else(|| "concrete".to_string()),
                    use_kind: tags.get("building").cloned().unwrap_or_else(|| "yes".to_string()),
                    landmark: tags.contains_key("wikidata"),
                    footprint_xy: pts_xy,
                });
            } else if tags.contains_key("railway") {
                vectors.rails.push(RailFeature {
                    id,
                    electrified: tags.get("electrified").map(|v| v != "no").unwrap_or(false),
                    z_layer: tags.get("layer").and_then(|v| v.parse::<i8>().ok()).unwrap_or(0),
                    points_xyz: pts_xy.into_iter().map(|[x, y]| [x, 0.0, y]).collect(),
                });
            } else if tags.contains_key("waterway") || tags.get("natural").map(|v| v == "water").unwrap_or(false) {
                vectors.water.push(WaterFeature {
                    id,
                    is_polygon: tags.get("natural").map(|v| v == "water").unwrap_or(false),
                    width_m: 10.0,
                    points_xy: pts_xy,
                });
            }
        }
    }
    Ok(vectors)
}

pub fn read_osm_pbf(path: &Path, proj: &LocalProjector) -> Result<TileVectors> {
    let reader = ElementReader::from_path(path)?;
    let mut nodes: HashMap<i64, (f64, f64)> = HashMap::new();
    let mut raw_ways: Vec<(u64, Vec<i64>, HashMap<String, String>)> = Vec::new();
    reader.for_each(|el| match el {
        Element::Node(n) => {
            nodes.insert(n.id(), proj.project(n.lat(), n.lon()));
        }
        Element::DenseNode(n) => {
            nodes.insert(n.id(), proj.project(n.lat(), n.lon()));
        }
        Element::Way(w) => {
            let tags: HashMap<String, String> =
                w.tags().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            if tags.contains_key("highway") || tags.contains_key("building") {
                raw_ways.push((w.id() as u64, w.refs().collect(), tags));
            }
        }
        Element::Relation(_) => {}
    })?;

    let mut vectors = TileVectors::default();
    for (id, refs, tags) in raw_ways {
        let pts_xy: Vec<[f64; 2]> = refs
            .iter()
            .filter_map(|nid| nodes.get(nid).map(|&(x, y)| [x, y]))
            .collect();
        if pts_xy.len() < 2 {
            continue;
        }
        if let Some(highway) = tags.get("highway") {
            vectors.roads.push(RoadFeature {
                id,
                class: highway.clone(),
                lanes: 2,
                width_m: 7.0,
                surface: "asphalt".to_string(),
                speed_kph: 50,
                z_layer: 0,
                oneway: false,
                points_xyz: pts_xy.into_iter().map(|[x, y]| [x, 0.0, y]).collect(),
            });
        } else if tags.contains_key("building") {
            vectors.buildings.push(BuildingFeature {
                id,
                height_m: 8.0,
                floors: 2,
                roof_shape: "flat".to_string(),
                roof_color: "#666666".to_string(),
                material: "concrete".to_string(),
                use_kind: "yes".to_string(),
                landmark: false,
                footprint_xy: pts_xy,
            });
        }
    }
    Ok(vectors)
}

pub async fn fetch_osm_bbox(
    south: f64,
    west: f64,
    north: f64,
    east: f64,
    cache: &DiskCache,
    proj: &LocalProjector,
) -> Result<TileVectors> {
    let key = format!("{south:.5},{west:.5},{north:.5},{east:.5}");
    if let Some(cached) = cache.get_bytes("overpass", &key)? {
        let raw = String::from_utf8(cached)?;
        return parse_overpass_json(&raw, proj);
    }
    let query = format!(
        "[out:json][timeout:60];(way[\"highway\"]({south},{west},{north},{east});way[\"building\"]({south},{west},{north},{east});way[\"railway\"]({south},{west},{north},{east});way[\"waterway\"]({south},{west},{north},{east}););(._;>;);out body;"
    );
    let client = reqwest::Client::new();
    let resp = client
        .post("https://overpass-api.de/api/interpreter")
        .body(query)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    cache.put_bytes("overpass", &key, resp.as_bytes())?;
    parse_overpass_json(&resp, proj)
}
```

Create `crates/wf-sources/src/enrichers.rs`:
```rust
use wf_ir::schema::{AttributionEntry, DataPreset};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnricherOutcome {
    Applied,
    Fallback(&'static str),
}

#[derive(Debug, Default, Clone)]
pub struct AttributionCollector {
    entries: Vec<AttributionEntry>,
}

impl AttributionCollector {
    pub fn for_preset(preset: DataPreset) -> Self {
        let mut c = Self::default();
        c.add_optional("OpenStreetMap", "ODbL", false);
        c.add_optional("AWS Mapzen Terrarium / Copernicus GLO-30", "Open / CC-BY 4.0", false);
        c.add_optional("ESA WorldCover 10m", "CC-BY 4.0", false);
        if matches!(preset, DataPreset::Balanced | DataPreset::Ultra) {
            c.add_optional("Overture Maps", "CC-BY 4.0 / ODbL / CDLA-Permissive-2.0", false);
            c.add_optional("Meta / WRI Global Canopy Height", "CC-BY 4.0", false);
            c.add_optional("Köppen-Geiger 1km", "CC-BY 4.0", false);
            c.add_optional("ISRIC SoilGrids 250m", "CC-BY 4.0", false);
        }
        c
    }

    pub fn add_optional(&mut self, dataset: &str, license: &str, non_commercial: bool) {
        if !self.entries.iter().any(|e| e.dataset == dataset) {
            self.entries.push(AttributionEntry {
                dataset: dataset.to_string(),
                license: license.to_string(),
                non_commercial,
            });
        }
    }

    pub fn entries(&self) -> Vec<AttributionEntry> {
        self.entries.clone()
    }
}

pub fn render_attribution_txt(entries: &[AttributionEntry]) -> String {
    let mut out = String::from("WorldForge Generated Mod — Dataset Attribution\n==============================================\n\n");
    let has_nc = entries.iter().any(|e| e.non_commercial);
    if has_nc {
        out.push_str("WARNING: NON-COMMERCIAL datasets enabled. Do not distribute commercially.\n\n");
    }
    for entry in entries {
        let tag = if entry.non_commercial { " [NON-COMMERCIAL]" } else { "" };
        out.push_str(&format!("- {} ({}){}\n", entry.dataset, entry.license, tag));
    }
    out
}
```

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p wf-sources`
Expected: PASS (4 tests passed).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml crates/wf-sources
git commit -m "feat(wf-sources): add OSM/Overpass, Terrarium/LiDAR cascade, disk cache, and attribution guard"
```

---

### Task 3: Deterministic World Compiler & 4 Normalization Passes (`crates/wf-compiler`)

**Files:**
- Modify: `Cargo.toml` (add `crates/wf-compiler` to workspace members and `rstar`, `rayon` to workspace dependencies)
- Create: `crates/wf-compiler/Cargo.toml`
- Create: `crates/wf-compiler/src/lib.rs`
- Create: `crates/wf-compiler/src/smoothing.rs`
- Create: `crates/wf-compiler/src/junctions.rs`
- Create: `crates/wf-compiler/src/buildings.rs`
- Create: `crates/wf-compiler/src/scale.rs`
- Create: `crates/wf-compiler/src/pipeline.rs`

**Interfaces:**
- Consumes: `wf_ir::schema::{BuildingFeature, JunctionFeature, JunctionKind, RoadFeature, ScaleMode, TileRasters, TileVectors, WorldManifest}` and `wf_ir::io::{write_manifest, write_tile_rasters, write_tile_vectors}`.
- Produces:
  - `wf_compiler::smoothing::{smooth_and_clamp_roads, carve_roadbeds_into_dem}`
  - `wf_compiler::junctions::cluster_junctions`
  - `wf_compiler::buildings::clear_and_align_buildings`
  - `wf_compiler::scale::apply_scale_and_prune`
  - `wf_compiler::pipeline::{TileInput, compile_tiles_parallel}`

- [ ] **Step 1: Write the failing test**

Add `"crates/wf-compiler"` to `Cargo.toml` `workspace.members` and `rstar = "0.12"`, `rayon = "1.10"` to `workspace.dependencies`.

Create `crates/wf-compiler/Cargo.toml`:
```toml
[package]
name = "wf-compiler"
version.workspace = true
edition.workspace = true
license.workspace = true

[dependencies]
wf-ir = { path = "../wf-ir" }
anyhow.workspace = true
rstar.workspace = true
rayon.workspace = true

[dev-dependencies]
tempfile = "3.15"
```

Create `crates/wf-compiler/src/lib.rs`:
```rust
pub mod buildings;
pub mod junctions;
pub mod pipeline;
pub mod scale;
pub mod smoothing;

#[cfg(test)]
mod tests {
    use super::buildings::clear_and_align_buildings;
    use super::junctions::cluster_junctions;
    use super::pipeline::{TileInput, compile_tiles_parallel};
    use super::scale::apply_scale_and_prune;
    use super::smoothing::smooth_and_clamp_roads;
    use wf_ir::schema::{
        BuildingFeature, DataPreset, RoadFeature, ScaleMode, TileRasters, TileVectors,
        WorldManifest,
    };

    #[test]
    fn road_smoothing_clamps_grades_and_elevates_bridges() {
        let mut roads = vec![
            RoadFeature {
                id: 1,
                class: "primary".to_string(),
                lanes: 2,
                width_m: 7.0,
                surface: "asphalt".to_string(),
                speed_kph: 80,
                z_layer: 0,
                oneway: false,
                points_xyz: vec![[0.0, 0.0, 0.0], [100.0, 50.0, 0.0]],
            },
            RoadFeature {
                id: 2,
                class: "motorway".to_string(),
                lanes: 2,
                width_m: 8.5,
                surface: "asphalt".to_string(),
                speed_kph: 120,
                z_layer: 1,
                oneway: true,
                points_xyz: vec![[0.0, 10.0, 0.0], [100.0, 10.0, 0.0]],
            },
        ];
        smooth_and_clamp_roads(&mut roads, 0.08);
        assert!((roads[0].points_xyz[1][1] - 8.0).abs() < 1e-4);
        assert!((roads[1].points_xyz[0][1] - 16.0).abs() < 1e-4);
    }

    #[test]
    fn junction_clustering_merges_nearby_intersections() {
        let roads = vec![
            RoadFeature {
                id: 1,
                class: "primary".to_string(),
                lanes: 2,
                width_m: 7.0,
                surface: "asphalt".to_string(),
                speed_kph: 50,
                z_layer: 0,
                oneway: false,
                points_xyz: vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]],
            },
            RoadFeature {
                id: 2,
                class: "primary".to_string(),
                lanes: 2,
                width_m: 7.0,
                surface: "asphalt".to_string(),
                speed_kph: 50,
                z_layer: 0,
                oneway: false,
                points_xyz: vec![[105.0, 0.0, 2.0], [105.0, 0.0, 100.0]],
            },
            RoadFeature {
                id: 3,
                class: "secondary".to_string(),
                lanes: 2,
                width_m: 6.0,
                surface: "asphalt".to_string(),
                speed_kph: 50,
                z_layer: 0,
                oneway: false,
                points_xyz: vec![[102.0, 0.0, -100.0], [102.0, 0.0, 0.0]],
            },
        ];
        let junctions = cluster_junctions(&roads, 18.0);
        assert_eq!(junctions.len(), 1);
    }

    #[test]
    fn building_clearance_nudges_overlapping_building_off_road() {
        let roads = vec![RoadFeature {
            id: 1,
            class: "primary".to_string(),
            lanes: 2,
            width_m: 10.0,
            surface: "asphalt".to_string(),
            speed_kph: 50,
            z_layer: 0,
            oneway: false,
            points_xyz: vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]],
        }];
        let mut buildings = vec![BuildingFeature {
            id: 1,
            height_m: 10.0,
            floors: 3,
            roof_shape: "flat".to_string(),
            roof_color: "#555555".to_string(),
            material: "concrete".to_string(),
            use_kind: "yes".to_string(),
            landmark: false,
            footprint_xy: vec![[40.0, 1.0], [50.0, 1.0], [50.0, 11.0], [40.0, 11.0]],
        }];
        clear_and_align_buildings(&roads, &mut buildings, 2.0);
        assert!(buildings[0].footprint_xy[0][1] >= 7.0);
    }

    #[test]
    fn compressed_scale_prunes_residential_roads() {
        let mut vectors = TileVectors {
            roads: vec![
                RoadFeature {
                    id: 1,
                    class: "motorway".to_string(),
                    lanes: 2,
                    width_m: 8.5,
                    surface: "asphalt".to_string(),
                    speed_kph: 120,
                    z_layer: 0,
                    oneway: true,
                    points_xyz: vec![[0.0, 0.0, 0.0], [1000.0, 0.0, 0.0]],
                },
                RoadFeature {
                    id: 2,
                    class: "residential".to_string(),
                    lanes: 2,
                    width_m: 6.0,
                    surface: "asphalt".to_string(),
                    speed_kph: 30,
                    z_layer: 0,
                    oneway: false,
                    points_xyz: vec![[0.0, 0.0, 10.0], [100.0, 0.0, 10.0]],
                },
            ],
            ..Default::default()
        };
        apply_scale_and_prune(&mut vectors, ScaleMode::OneToNineteen);
        assert_eq!(vectors.roads.len(), 1);
        assert_eq!(vectors.roads[0].class, "motorway");
    }

    #[test]
    fn parallel_pipeline_compiles_and_skips_cached_tiles() {
        let dir = tempfile::tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 52.52,
            origin_lon: 13.405,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![],
        };
        let inputs = vec![TileInput {
            tile_id: "t+0000+0000".to_string(),
            rasters: TileRasters {
                width: 4,
                height: 4,
                elevation_m: vec![0.0; 16],
                landcover: vec![1; 16],
                canopy_m: vec![5; 16],
                environment_rgba: vec![100; 64],
            },
            vectors: TileVectors::default(),
        }];
        let first = compile_tiles_parallel(&ir_root, &manifest, inputs.clone()).unwrap();
        assert_eq!(first.compiled_count, 1);
        let second = compile_tiles_parallel(&ir_root, &manifest, inputs).unwrap();
        assert_eq!(second.skipped_count, 1);
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p wf-compiler`
Expected: FAIL with missing modules.

- [ ] **Step 3: Write minimal implementation**

Create `crates/wf-compiler/src/smoothing.rs`:
```rust
use wf_ir::schema::{RoadFeature, TileRasters};

pub fn smooth_and_clamp_roads(roads: &mut [RoadFeature], max_grade: f64) {
    for road in roads.iter_mut() {
        let bridge_offset = if road.z_layer > 0 { f64::from(road.z_layer) * 6.0 } else { 0.0 };
        if bridge_offset > 0.0 {
            for pt in &mut road.points_xyz {
                pt[1] += bridge_offset;
            }
        }
        for i in 1..road.points_xyz.len() {
            let prev = road.points_xyz[i - 1];
            let curr = &mut road.points_xyz[i];
            let horiz = ((curr[0] - prev[0]).powi(2) + (curr[2] - prev[2]).powi(2)).sqrt().max(1.0);
            let max_dy = horiz * max_grade;
            let dy = curr[1] - prev[1];
            if dy.abs() > max_dy {
                curr[1] = prev[1] + dy.signum() * max_dy;
            }
        }
    }
}

pub fn carve_roadbeds_into_dem(rasters: &mut TileRasters, roads: &[RoadFeature], tile_size_m: f64) {
    if rasters.width == 0 || rasters.height == 0 {
        return;
    }
    for road in roads {
        if road.z_layer != 0 {
            continue;
        }
        for pt in &road.points_xyz {
            let px = ((pt[0] / tile_size_m) * f64::from(rasters.width)).clamp(0.0, f64::from(rasters.width - 1)) as usize;
            let py = ((pt[2] / tile_size_m) * f64::from(rasters.height)).clamp(0.0, f64::from(rasters.height - 1)) as usize;
            let idx = py * (rasters.width as usize) + px;
            if let Some(cell) = rasters.elevation_m.get_mut(idx) {
                *cell = pt[1] as f32;
            }
        }
    }
}
```

Create `crates/wf-compiler/src/junctions.rs`:
```rust
use rstar::{PointDistance, RTree, RTreeObject, AABB};
use wf_ir::schema::{JunctionFeature, JunctionKind, RoadFeature};

#[derive(Clone)]
struct Endpoint {
    x: f64,
    y: f64,
    z: f64,
    angle: f64,
}

impl RTreeObject for Endpoint {
    type Envelope = AABB<[f64; 2]>;
    fn envelope(&self) -> Self::Envelope {
        AABB::from_point([self.x, self.y])
    }
}

impl PointDistance for Endpoint {
    fn distance_2(&self, point: &[f64; 2]) -> f64 {
        (self.x - point[0]).powi(2) + (self.y - point[1]).powi(2)
    }
}

pub fn cluster_junctions(roads: &[RoadFeature], radius_m: f64) -> Vec<JunctionFeature> {
    let mut endpoints = Vec::new();
    for road in roads {
        if road.points_xyz.len() < 2 {
            continue;
        }
        let a = road.points_xyz[0];
        let b = road.points_xyz[1];
        endpoints.push(Endpoint {
            x: a[0],
            y: a[2],
            z: a[1],
            angle: (b[2] - a[2]).atan2(b[0] - a[0]),
        });
        let n = road.points_xyz.len();
        let c = road.points_xyz[n - 2];
        let d = road.points_xyz[n - 1];
        endpoints.push(Endpoint {
            x: d[0],
            y: d[2],
            z: d[1],
            angle: (c[2] - d[2]).atan2(c[0] - d[0]),
        });
    }

    let tree = RTree::bulk_load(endpoints.clone());
    let mut visited = vec![false; endpoints.len()];
    let mut out = Vec::new();
    let r2 = radius_m * radius_m;

    for (idx, ep) in endpoints.iter().enumerate() {
        if visited[idx] {
            continue;
        }
        let nearby: Vec<&Endpoint> = tree.locate_within_distance([ep.x, ep.y], r2).collect();
        if nearby.len() >= 3 {
            let mut sx = 0.0;
            let mut sy = 0.0;
            let mut sz = 0.0;
            let mut angles = Vec::with_capacity(nearby.len());
            for item in &nearby {
                sx += item.x;
                sy += item.y;
                sz += item.z;
                angles.push(item.angle);
            }
            for (j, cand) in endpoints.iter().enumerate() {
                if cand.distance_2(&[ep.x, ep.y]) <= r2 {
                    visited[j] = true;
                }
            }
            let count = nearby.len() as f64;
            let kind = match nearby.len() {
                3 => JunctionKind::ThreeWay,
                4 => JunctionKind::FourWay,
                _ => JunctionKind::Roundabout,
            };
            out.push(JunctionFeature {
                id: (out.len() + 1) as u64,
                kind,
                x: sx / count,
                y: sz / count,
                z: sy / count,
                edge_angles_rad: angles,
            });
        }
    }
    out
}
```

Create `crates/wf-compiler/src/buildings.rs`:
```rust
use rstar::{RTree, RTreeObject, AABB};
use wf_ir::schema::{BuildingFeature, RoadFeature};

struct RoadSeg {
    p0: [f64; 2],
    p1: [f64; 2],
    half_width: f64,
}

impl RTreeObject for RoadSeg {
    type Envelope = AABB<[f64; 2]>;
    fn envelope(&self) -> Self::Envelope {
        let min_x = self.p0[0].min(self.p1[0]) - self.half_width;
        let min_y = self.p0[1].min(self.p1[1]) - self.half_width;
        let max_x = self.p0[0].max(self.p1[0]) + self.half_width;
        let max_y = self.p0[1].max(self.p1[1]) + self.half_width;
        AABB::from_corners([min_x, min_y], [max_x, max_y])
    }
}

pub fn clear_and_align_buildings(
    roads: &[RoadFeature],
    buildings: &mut [BuildingFeature],
    margin_m: f64,
) {
    let mut segs = Vec::new();
    for road in roads {
        let hw = f64::from(road.width_m) * 0.5 + margin_m;
        for win in road.points_xyz.windows(2) {
            segs.push(RoadSeg {
                p0: [win[0][0], win[0][2]],
                p1: [win[1][0], win[1][2]],
                half_width: hw,
            });
        }
    }
    let tree = RTree::bulk_load(segs);

    for b in buildings.iter_mut() {
        if b.footprint_xy.is_empty() {
            continue;
        }
        let min_x = b.footprint_xy.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
        let max_x = b.footprint_xy.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
        let min_y = b.footprint_xy.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
        let max_y = b.footprint_xy.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
        let env = AABB::from_corners([min_x, min_y], [max_x, max_y]);
        for seg in tree.locate_in_envelope_intersecting(&env) {
            let road_y = (seg.p0[1] + seg.p1[1]) * 0.5;
            let shift = (road_y + seg.half_width) - min_y;
            if shift > 0.0 {
                for pt in &mut b.footprint_xy {
                    pt[1] += shift;
                }
            }
        }
    }
}
```

Create `crates/wf-compiler/src/scale.rs`:
```rust
use wf_ir::schema::{ScaleMode, TileVectors};

pub fn apply_scale_and_prune(vectors: &mut TileVectors, scale: ScaleMode) {
    if scale == ScaleMode::OneToOne {
        return;
    }
    let div = scale.divisor();
    vectors.roads.retain(|r| {
        matches!(
            r.class.as_str(),
            "motorway" | "motorway_link" | "trunk" | "trunk_link" | "primary" | "primary_link"
        )
    });
    for r in &mut vectors.roads {
        for pt in &mut r.points_xyz {
            pt[0] /= div;
            pt[2] /= div;
        }
    }
    for b in &mut vectors.buildings {
        for pt in &mut b.footprint_xy {
            pt[0] /= div;
            pt[1] /= div;
        }
    }
}
```

Create `crates/wf-compiler/src/pipeline.rs`:
```rust
use crate::buildings::clear_and_align_buildings;
use crate::junctions::cluster_junctions;
use crate::scale::apply_scale_and_prune;
use crate::smoothing::{carve_roadbeds_into_dem, smooth_and_clamp_roads};
use anyhow::Result;
use rayon::prelude::*;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use wf_ir::io::{write_manifest, write_tile_rasters, write_tile_vectors};
use wf_ir::schema::{TileRasters, TileVectors, WorldManifest};

#[derive(Clone)]
pub struct TileInput {
    pub tile_id: String,
    pub rasters: TileRasters,
    pub vectors: TileVectors,
}

#[derive(Debug, Default)]
pub struct CompileSummary {
    pub compiled_count: usize,
    pub skipped_count: usize,
}

pub fn compile_tiles_parallel(
    ir_root: &Path,
    manifest: &WorldManifest,
    inputs: Vec<TileInput>,
) -> Result<CompileSummary> {
    write_manifest(ir_root, manifest)?;
    let compiled = AtomicUsize::new(0);
    let skipped = AtomicUsize::new(0);

    inputs.into_par_iter().try_for_each(|mut input| -> Result<()> {
        let tile_dir = ir_root.join("tiles").join(&input.tile_id);
        if tile_dir.join("elevation.tif").exists() && tile_dir.join("roads.parquet").exists() {
            skipped.fetch_add(1, Ordering::Relaxed);
            return Ok(());
        }
        apply_scale_and_prune(&mut input.vectors, manifest.scale);
        smooth_and_clamp_roads(&mut input.vectors.roads, 0.08);
        carve_roadbeds_into_dem(&mut input.rasters, &input.vectors.roads, manifest.tile_size_m);
        input.vectors.junctions = cluster_junctions(&input.vectors.roads, 18.0);
        clear_and_align_buildings(&input.vectors.roads, &mut input.vectors.buildings, 2.0);
        write_tile_rasters(&tile_dir, &input.rasters)?;
        write_tile_vectors(&tile_dir, &input.vectors)?;
        compiled.fetch_add(1, Ordering::Relaxed);
        Ok(())
    })?;

    Ok(CompileSummary {
        compiled_count: compiled.load(Ordering::Relaxed),
        skipped_count: skipped.load(Ordering::Relaxed),
    })
}
```

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p wf-compiler`
Expected: PASS (5 tests passed).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml crates/wf-compiler
git commit -m "feat(wf-compiler): add road smoothing, junction clustering, building clearance, scale pruning, and parallel pipeline"
```

---

### Task 4: Built-In Rust glTF/GLB Exporter (`crates/wf-export-gltf`)

**Files:**
- Modify: `Cargo.toml` (add `crates/wf-export-gltf` to workspace members and `earcutr`, `gltf-json` to workspace dependencies)
- Create: `crates/wf-export-gltf/Cargo.toml`
- Create: `crates/wf-export-gltf/src/lib.rs`
- Create: `crates/wf-export-gltf/src/terrain.rs`
- Create: `crates/wf-export-gltf/src/roads.rs`
- Create: `crates/wf-export-gltf/src/buildings.rs`
- Create: `crates/wf-export-gltf/src/glb.rs`

**Interfaces:**
- Consumes: `wf_ir::io::{read_manifest, read_tile_rasters, read_tile_vectors}`, `wf_ir::schema::{BuildingFeature, RoadFeature, TileRasters, TileVectors}`.
- Produces:
  - `wf_export_gltf::{LodLevel, GlbExportOptions, export_tile_glb}`

- [ ] **Step 1: Write the failing test**

Add `"crates/wf-export-gltf"` to `Cargo.toml` `workspace.members` and `earcutr = "0.4"`, `gltf-json = "1.4"` to `workspace.dependencies`.

Create `crates/wf-export-gltf/Cargo.toml`:
```toml
[package]
name = "wf-export-gltf"
version.workspace = true
edition.workspace = true
license.workspace = true

[dependencies]
wf-ir = { path = "../wf-ir" }
wf-sources = { path = "../wf-sources" }
anyhow.workspace = true
earcutr.workspace = true
gltf-json.workspace = true
serde_json.workspace = true

[dev-dependencies]
gltf = "1.4"
tempfile = "3.15"
```

Create `crates/wf-export-gltf/src/lib.rs`:
```rust
pub mod buildings;
pub mod glb;
pub mod roads;
pub mod terrain;

pub use glb::{GlbExportOptions, LodLevel, export_tile_glb};

#[cfg(test)]
mod tests {
    use super::{GlbExportOptions, LodLevel, export_tile_glb};
    use gltf::Gltf;
    use tempfile::tempdir;
    use wf_ir::io::{write_manifest, write_tile_rasters, write_tile_vectors};
    use wf_ir::schema::{
        AttributionEntry, BuildingFeature, DataPreset, RoadFeature, ScaleMode, TileRasters,
        TileVectors, WorldManifest,
    };

    #[test]
    fn exports_valid_glb_with_terrain_roads_and_buildings() {
        let dir = tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 52.52,
            origin_lon: 13.405,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![AttributionEntry {
                dataset: "OpenStreetMap".to_string(),
                license: "ODbL".to_string(),
                non_commercial: false,
            }],
        };
        write_manifest(&ir_root, &manifest).unwrap();
        let tile_dir = ir_root.join("tiles/t+0000+0000");
        write_tile_rasters(
            &tile_dir,
            &TileRasters {
                width: 4,
                height: 4,
                elevation_m: vec![5.0; 16],
                landcover: vec![1; 16],
                canopy_m: vec![0; 16],
                environment_rgba: vec![120; 64],
            },
        )
        .unwrap();
        write_tile_vectors(
            &tile_dir,
            &TileVectors {
                roads: vec![RoadFeature {
                    id: 1,
                    class: "primary".to_string(),
                    lanes: 2,
                    width_m: 7.0,
                    surface: "asphalt".to_string(),
                    speed_kph: 50,
                    z_layer: 0,
                    oneway: false,
                    points_xyz: vec![[0.0, 5.0, 0.0], [100.0, 5.0, 0.0]],
                }],
                buildings: vec![BuildingFeature {
                    id: 2,
                    height_m: 12.0,
                    floors: 4,
                    roof_shape: "gabled".to_string(),
                    roof_color: "#8b4513".to_string(),
                    material: "brick".to_string(),
                    use_kind: "residential".to_string(),
                    landmark: false,
                    footprint_xy: vec![[20.0, 20.0], [30.0, 20.0], [30.0, 30.0], [20.0, 30.0]],
                }],
                ..Default::default()
            },
        )
        .unwrap();

        let out_glb = dir.path().join("out/tile.glb");
        export_tile_glb(
            &ir_root,
            "t+0000+0000",
            &out_glb,
            GlbExportOptions { lod: LodLevel::Lod0 },
        )
        .unwrap();

        let bytes = std::fs::read(&out_glb).unwrap();
        let parsed = Gltf::from_slice(&bytes).unwrap();
        assert!(!parsed.meshes().collect::<Vec<_>>().is_empty());
        assert!(dir.path().join("out/ATTRIBUTION.txt").exists());
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p wf-export-gltf`
Expected: FAIL with missing modules.

- [ ] **Step 3: Write minimal implementation**

Create `crates/wf-export-gltf/src/terrain.rs`:
```rust
use crate::glb::LodLevel;
use wf_ir::schema::TileRasters;

pub fn build_terrain_mesh(rasters: &TileRasters, tile_size_m: f64, lod: LodLevel) -> (Vec<[f32; 3]>, Vec<u32>) {
    let step = match lod {
        LodLevel::Lod0 => 1usize,
        LodLevel::Lod1 => 2usize,
    };
    let w = (rasters.width as usize).max(2);
    let h = (rasters.height as usize).max(2);
    let mut positions = Vec::new();
    let mut indices = Vec::new();

    let cols = ((w - 1) / step) + 1;
    let rows = ((h - 1) / step) + 1;

    for r in 0..rows {
        let py = (r * step).min(h - 1);
        let z = (py as f64 / (h - 1) as f64) * tile_size_m;
        for c in 0..cols {
            let px = (c * step).min(w - 1);
            let x = (px as f64 / (w - 1) as f64) * tile_size_m;
            let elev = rasters.elevation_m.get(py * w + px).copied().unwrap_or(0.0);
            positions.push([x as f32, elev, z as f32]);
        }
    }

    for r in 0..(rows - 1) {
        for c in 0..(cols - 1) {
            let i0 = (r * cols + c) as u32;
            let i1 = i0 + 1;
            let i2 = ((r + 1) * cols + c) as u32;
            let i3 = i2 + 1;
            indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
        }
    }

    (positions, indices)
}
```

Create `crates/wf-export-gltf/src/roads.rs`:
```rust
use wf_ir::schema::RoadFeature;

pub fn build_road_and_water_meshes(roads: &[RoadFeature]) -> (Vec<[f32; 3]>, Vec<u32>) {
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    for road in roads {
        let hw = road.width_m * 0.5;
        for win in road.points_xyz.windows(2) {
            let a = win[0];
            let b = win[1];
            let dx = (b[0] - a[0]) as f32;
            let dz = (b[2] - a[2]) as f32;
            let len = (dx * dx + dz * dz).sqrt().max(0.01);
            let nx = -dz / len * hw;
            let nz = dx / len * hw;
            let base = positions.len() as u32;
            positions.push([a[0] as f32 + nx, a[1] as f32 + 0.05, a[2] as f32 + nz]);
            positions.push([a[0] as f32 - nx, a[1] as f32 + 0.05, a[2] as f32 - nz]);
            positions.push([b[0] as f32 + nx, b[1] as f32 + 0.05, b[2] as f32 + nz]);
            positions.push([b[0] as f32 - nx, b[1] as f32 + 0.05, b[2] as f32 - nz]);
            indices.extend_from_slice(&[base, base + 1, base + 2, base + 2, base + 1, base + 3]);
        }
    }
    (positions, indices)
}
```

Create `crates/wf-export-gltf/src/buildings.rs`:
```rust
use earcutr::earcut;
use wf_ir::schema::BuildingFeature;

pub fn build_building_meshes(buildings: &[BuildingFeature]) -> (Vec<[f32; 3]>, Vec<u32>) {
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    for b in buildings {
        if b.footprint_xy.len() < 3 {
            continue;
        }
        let mut flat = Vec::with_capacity(b.footprint_xy.len() * 2);
        for pt in &b.footprint_xy {
            flat.push(pt[0]);
            flat.push(pt[1]);
        }
        let Ok(roof_tris) = earcut(&flat, &[], 2) else {
            continue;
        };
        let base = positions.len() as u32;
        for pt in &b.footprint_xy {
            positions.push([pt[0] as f32, b.height_m, pt[1] as f32]);
        }
        for idx in roof_tris {
            indices.push(base + idx as u32);
        }
    }
    (positions, indices)
}
```

Create `crates/wf-export-gltf/src/glb.rs`:
```rust
use crate::buildings::build_building_meshes;
use crate::roads::build_road_and_water_meshes;
use crate::terrain::build_terrain_mesh;
use anyhow::Result;
use gltf_json as json;
use json::validation::Checked::Valid;
use std::fs;
use std::path::Path;
use wf_ir::io::{read_manifest, read_tile_rasters, read_tile_vectors};
use wf_sources::enrichers::render_attribution_txt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LodLevel {
    Lod0,
    Lod1,
}

#[derive(Debug, Clone, Copy)]
pub struct GlbExportOptions {
    pub lod: LodLevel,
}

pub fn export_tile_glb(
    ir_root: &Path,
    tile_id: &str,
    out_glb: &Path,
    options: GlbExportOptions,
) -> Result<()> {
    let manifest = read_manifest(ir_root)?;
    let tile_dir = ir_root.join("tiles").join(tile_id);
    let rasters = read_tile_rasters(&tile_dir)?;
    let vectors = read_tile_vectors(&tile_dir)?;

    let (t_pos, t_idx) = build_terrain_mesh(&rasters, manifest.tile_size_m, options.lod);
    let (r_pos, r_idx) = build_road_and_water_meshes(&vectors.roads);
    let (b_pos, b_idx) = build_building_meshes(&vectors.buildings);

    let mut positions = t_pos;
    let mut indices = t_idx;
    let r_off = positions.len() as u32;
    positions.extend(r_pos);
    indices.extend(r_idx.into_iter().map(|i| i + r_off));
    let b_off = positions.len() as u32;
    positions.extend(b_pos);
    indices.extend(b_idx.into_iter().map(|i| i + b_off));

    let mut bin = Vec::new();
    let pos_byte_offset = 0usize;
    for p in &positions {
        for f in p {
            bin.extend_from_slice(&f.to_le_bytes());
        }
    }
    let pos_byte_len = bin.len() - pos_byte_offset;
    let idx_byte_offset = bin.len();
    for i in &indices {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    let idx_byte_len = bin.len() - idx_byte_offset;
    while bin.len() % 4 != 0 {
        bin.push(0);
    }

    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in &positions {
        for k in 0..3 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }

    let mut root = json::Root::default();
    let buffer = root.push(json::Buffer {
        byte_length: json::validation::USize64::from(bin.len()),
        extensions: Default::default(),
        extras: Default::default(),
        name: None,
        uri: None,
    });
    let bv_pos = root.push(json::buffer::View {
        buffer,
        byte_length: json::validation::USize64::from(pos_byte_len),
        byte_offset: Some(json::validation::USize64::from(pos_byte_offset)),
        byte_stride: None,
        extensions: Default::default(),
        extras: Default::default(),
        name: None,
        target: Some(Valid(json::buffer::Target::ArrayBuffer)),
    });
    let bv_idx = root.push(json::buffer::View {
        buffer,
        byte_length: json::validation::USize64::from(idx_byte_len),
        byte_offset: Some(json::validation::USize64::from(idx_byte_offset)),
        byte_stride: None,
        extensions: Default::default(),
        extras: Default::default(),
        name: None,
        target: Some(Valid(json::buffer::Target::ElementArrayBuffer)),
    });
    let acc_pos = root.push(json::Accessor {
        buffer_view: Some(bv_pos),
        byte_offset: Some(json::validation::USize64(0)),
        count: json::validation::USize64::from(positions.len()),
        component_type: Valid(json::accessor::GenericComponentType(
            json::accessor::ComponentType::F32,
        )),
        extensions: Default::default(),
        extras: Default::default(),
        type_: Valid(json::accessor::Type::Vec3),
        min: Some(json::Value::from(min.to_vec())),
        max: Some(json::Value::from(max.to_vec())),
        name: None,
        normalized: false,
        sparse: None,
    });
    let acc_idx = root.push(json::Accessor {
        buffer_view: Some(bv_idx),
        byte_offset: Some(json::validation::USize64(0)),
        count: json::validation::USize64::from(indices.len()),
        component_type: Valid(json::accessor::GenericComponentType(
            json::accessor::ComponentType::U32,
        )),
        extensions: Default::default(),
        extras: Default::default(),
        type_: Valid(json::accessor::Type::Scalar),
        min: None,
        max: None,
        name: None,
        normalized: false,
        sparse: None,
    });

    let mut attributes = std::collections::BTreeMap::new();
    attributes.insert(Valid(json::mesh::Semantic::Positions), acc_pos);
    let mesh = root.push(json::Mesh {
        extensions: Default::default(),
        extras: Default::default(),
        name: Some(tile_id.to_string()),
        primitives: vec![json::mesh::Primitive {
            attributes,
            extensions: Default::default(),
            extras: Default::default(),
            indices: Some(acc_idx),
            material: None,
            mode: Valid(json::mesh::Mode::Triangles),
            targets: None,
        }],
        weights: None,
    });
    let node = root.push(json::Node {
        mesh: Some(mesh),
        ..Default::default()
    });
    root.push(json::Scene {
        extensions: Default::default(),
        extras: Default::default(),
        name: None,
        nodes: vec![node],
    });

    let mut json_bytes = serde_json::to_vec(&root)?;
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut glb = Vec::with_capacity(total_len);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total_len as u32).to_le_bytes());
    glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
    glb.extend_from_slice(&json_bytes);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x004E4942u32.to_le_bytes());
    glb.extend_from_slice(&bin);

    if let Some(parent) = out_glb.parent() {
        fs::create_dir_all(parent)?;
        fs::write(
            parent.join("ATTRIBUTION.txt"),
            render_attribution_txt(&manifest.attribution),
        )?;
    }
    fs::write(out_glb, glb)?;
    Ok(())
}
```

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p wf-export-gltf`
Expected: PASS (1 test passed).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml crates/wf-export-gltf
git commit -m "feat(wf-export-gltf): add GLB 2.0 exporter with terrain, roads, buildings, and ATTRIBUTION.txt"
```

---

### Task 5: Plugin Orchestrator, Local Axum HTTP/WebSocket Server & `wf` CLI (`crates/wf-server`)

**Files:**
- Modify: `Cargo.toml` (add `crates/wf-server` to workspace members and `axum`, `clap`, `tower-http` to workspace dependencies)
- Create: `crates/wf-server/Cargo.toml`
- Create: `crates/wf-server/src/lib.rs`
- Create: `crates/wf-server/src/plugin.rs`
- Create: `crates/wf-server/src/api.rs`
- Create: `crates/wf-server/src/main.rs`

**Interfaces:**
- Consumes: `wf_ir`, `wf_sources`, `wf_compiler`, `wf_export_gltf`.
- Produces:
  - `wf_server::plugin::{PluginManifest, PluginRegistry, PluginEvent, run_plugin_command}`
  - `wf_server::api::{AppState, build_router}`
  - `wf` CLI binary (`serve`, `build`, `export`, `plugin list|probe`).

- [ ] **Step 1: Write the failing test**

Add `"crates/wf-server"` to `Cargo.toml` `workspace.members` and `axum = { version = "0.8", features = ["ws"] }`, `clap = { version = "4.5", features = ["derive"] }`, `tower-http = { version = "0.6", features = ["cors"] }` to `workspace.dependencies`.

Create `crates/wf-server/Cargo.toml`:
```toml
[package]
name = "wf-server"
version.workspace = true
edition.workspace = true
license.workspace = true

[dependencies]
wf-ir = { path = "../wf-ir" }
wf-sources = { path = "../wf-sources" }
wf-compiler = { path = "../wf-compiler" }
wf-export-gltf = { path = "../wf-export-gltf" }
anyhow.workspace = true
axum.workspace = true
clap.workspace = true
serde.workspace = true
serde_json.workspace = true
tokio.workspace = true
tower-http.workspace = true

[dev-dependencies]
tempfile = "3.15"
reqwest.workspace = true
```

Create `crates/wf-server/src/lib.rs`:
```rust
pub mod api;
pub mod plugin;

#[cfg(test)]
mod tests {
    use super::plugin::PluginRegistry;

    #[test]
    fn registry_always_includes_builtin_gltf() {
        let dir = tempfile::tempdir().unwrap();
        let reg = PluginRegistry::discover(dir.path()).unwrap();
        assert!(reg.get("gltf").is_some());
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p wf-server`
Expected: FAIL with missing modules `api`, `plugin`.

- [ ] **Step 3: Write minimal implementation**

Create `crates/wf-server/src/plugin.rs`:
```rust
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub executable: String,
    #[serde(skip)]
    pub dir: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginEvent {
    pub status: String,
    pub message: String,
}

#[derive(Debug, Default, Clone)]
pub struct PluginRegistry {
    plugins: HashMap<String, PluginManifest>,
}

impl PluginRegistry {
    pub fn discover(plugins_root: &Path) -> Result<Self> {
        let mut plugins = HashMap::new();
        plugins.insert(
            "gltf".to_string(),
            PluginManifest {
                id: "gltf".to_string(),
                name: "Built-in glTF/GLB Exporter".to_string(),
                executable: "builtin".to_string(),
                dir: PathBuf::new(),
            },
        );
        if plugins_root.exists() {
            for entry in fs::read_dir(plugins_root)? {
                let entry = entry?;
                let manifest_path = entry.path().join("plugin.json");
                if manifest_path.exists() {
                    let mut manifest: PluginManifest =
                        serde_json::from_str(&fs::read_to_string(&manifest_path)?)?;
                    manifest.dir = entry.path();
                    plugins.insert(manifest.id.clone(), manifest);
                }
            }
        }
        Ok(Self { plugins })
    }

    pub fn list(&self) -> Vec<&PluginManifest> {
        self.plugins.values().collect()
    }

    pub fn get(&self, id: &str) -> Option<&PluginManifest> {
        self.plugins.get(id)
    }
}

pub fn run_plugin_command(plugin: &PluginManifest, subcmd: &str, args: &[&str]) -> Result<PluginEvent> {
    if plugin.executable == "builtin" {
        return Ok(PluginEvent {
            status: "ok".to_string(),
            message: format!("builtin gltf {subcmd} ready"),
        });
    }
    let exe = plugin.dir.join(&plugin.executable);
    let output = Command::new(&exe)
        .arg(subcmd)
        .args(args)
        .output()
        .with_context(|| format!("running {:?}", exe))?;
    if !output.status.success() {
        anyhow::bail!(
            "plugin {} failed: {}",
            plugin.id,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let event: PluginEvent = serde_json::from_str(stdout.trim())?;
    Ok(event)
}
```

Create `crates/wf-server/src/api.rs`:
```rust
use crate::plugin::{PluginManifest, PluginRegistry, run_plugin_command};
use axum::extract::{Path, State, ws::WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;
use wf_export_gltf::{GlbExportOptions, LodLevel, export_tile_glb};

#[derive(Clone)]
pub struct AppState {
    pub workspace_root: PathBuf,
    pub registry: Arc<PluginRegistry>,
    pub progress_tx: broadcast::Sender<String>,
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
}

#[derive(Deserialize)]
pub struct CreateProjectRequest {
    pub name: String,
}

#[derive(Serialize)]
pub struct CreateProjectResponse {
    pub id: String,
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/plugins", get(list_plugins))
        .route("/api/plugins/{id}/probe", post(probe_plugin))
        .route("/api/projects", post(create_project))
        .route("/api/projects/{id}/tiles/{tile_id}/preview.glb", get(preview_glb))
        .route("/api/jobs/{job_id}/ws", get(job_ws))
        .with_state(state)
}

async fn health() -> Json<HealthResponse> {
    Json(HealthResponse { status: "ok" })
}

async fn list_plugins(State(state): State<AppState>) -> Json<Vec<PluginManifest>> {
    Json(state.registry.list().into_iter().cloned().collect())
}

async fn probe_plugin(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<crate::plugin::PluginEvent>, StatusCode> {
    let plugin = state.registry.get(&id).ok_or(StatusCode::NOT_FOUND)?;
    let ev = run_plugin_command(plugin, "probe", &[]).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(ev))
}

async fn create_project(
    State(state): State<AppState>,
    Json(req): Json<CreateProjectRequest>,
) -> Result<Json<CreateProjectResponse>, StatusCode> {
    let proj_dir = state.workspace_root.join("projects").join(&req.name);
    std::fs::create_dir_all(&proj_dir).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(CreateProjectResponse { id: req.name }))
}

async fn preview_glb(
    State(state): State<AppState>,
    Path((id, tile_id)): Path<(String, String)>,
) -> Result<Vec<u8>, StatusCode> {
    let ir_root = state.workspace_root.join("projects").join(&id).join("ir/v1");
    let out_glb = state.workspace_root.join("projects").join(&id).join("preview").join(format!("{tile_id}.glb"));
    export_tile_glb(&ir_root, &tile_id, &out_glb, GlbExportOptions { lod: LodLevel::Lod0 })
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    std::fs::read(&out_glb).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

async fn job_ws(State(state): State<AppState>, ws: WebSocketUpgrade) -> impl IntoResponse {
    let mut rx = state.progress_tx.subscribe();
    ws.on_upgrade(move |mut socket| async move {
        let _ = socket.send(axum::extract::ws::Message::Text("connected".into())).await;
        while let Ok(msg) = rx.recv().await {
            if socket.send(axum::extract::ws::Message::Text(msg.into())).await.is_err() {
                break;
            }
        }
    })
}
```

Create `crates/wf-server/src/main.rs`:
```rust
use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;
use wf_server::api::{AppState, build_router};
use wf_server::plugin::{PluginRegistry, run_plugin_command};

#[derive(Parser)]
#[command(name = "wf", about = "WorldForge local real-world-to-game-mod studio")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    Serve {
        #[arg(long, default_value = "127.0.0.1:4173")]
        addr: String,
    },
    Plugin {
        #[command(subcommand)]
        action: PluginAction,
    },
}

#[derive(Subcommand)]
enum PluginAction {
    List,
    Probe { id: String },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let cwd = std::env::current_dir()?;
    let registry = Arc::new(PluginRegistry::discover(&cwd.join("plugins"))?);

    match cli.command {
        Commands::Serve { addr } => {
            let (progress_tx, _) = broadcast::channel(64);
            let state = AppState {
                workspace_root: PathBuf::from(".wf-cache"),
                registry,
                progress_tx,
            };
            let app = build_router(state);
            let listener = tokio::net::TcpListener::bind(&addr).await?;
            println!("WorldForge server listening on http://{addr}");
            axum::serve(listener, app).await?;
        }
        Commands::Plugin { action } => match action {
            PluginAction::List => {
                for p in registry.list() {
                    println!("{} — {}", p.id, p.name);
                }
            }
            PluginAction::Probe { id } => {
                let plugin = registry.get(&id).expect("unknown plugin id");
                let ev = run_plugin_command(plugin, "probe", &[])?;
                println!("{}", serde_json::to_string_pretty(&ev)?);
            }
        },
    }
    Ok(())
}
```

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p wf-server`
Expected: PASS (1 test passed).

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml crates/wf-server
git commit -m "feat(wf-server): add plugin registry, Axum HTTP/WS server, and wf CLI"
```

---

### Task 6: End-to-End Integration & Live Runtime Smoke Suite (`crates/wf-server/tests/e2e_smoke.rs`)

**Files:**
- Create: `crates/wf-server/tests/e2e_smoke.rs`
- Modify: `crates/wf-server/Cargo.toml` (add `gltf = "1.4"` to `[dev-dependencies]`)

**Interfaces:**
- Consumes: `wf_compiler::pipeline::{TileInput, compile_tiles_parallel}`, `wf_server::api::{AppState, build_router}`, `wf_server::plugin::PluginRegistry`, `gltf::Gltf`.
- Produces: Verified end-to-end smoke test covering `wf-compiler` -> `wf-ir` -> `wf-server` HTTP + `.glb` preview download + `ATTRIBUTION.txt` + full workspace lint/format/test gate.

- [ ] **Step 1: Write the failing test**

Add `gltf = "1.4"` to `crates/wf-server/Cargo.toml` `[dev-dependencies]`.

Create `crates/wf-server/tests/e2e_smoke.rs`:
```rust
use gltf::Gltf;
use std::sync::Arc;
use tempfile::tempdir;
use tokio::sync::broadcast;
use wf_compiler::pipeline::{TileInput, compile_tiles_parallel};
use wf_ir::schema::{
    AttributionEntry, DataPreset, RoadFeature, ScaleMode, TileRasters, TileVectors, WorldManifest,
};
use wf_server::api::{AppState, build_router};
use wf_server::plugin::PluginRegistry;

#[tokio::test]
async fn live_server_serves_compiled_tile_glb_and_attribution() {
    let dir = tempdir().unwrap();
    let ws_root = dir.path().to_path_buf();
    let ir_root = ws_root.join("projects/demo/ir/v1");

    let manifest = WorldManifest {
        schema_version: "1.0.0".to_string(),
        origin_lat: 52.52,
        origin_lon: 13.405,
        scale: ScaleMode::OneToOne,
        preset: DataPreset::Balanced,
        tile_size_m: 4000.0,
        tiles: vec!["t+0000+0000".to_string()],
        attribution: vec![AttributionEntry {
            dataset: "OpenStreetMap".to_string(),
            license: "ODbL".to_string(),
            non_commercial: false,
        }],
    };
    let inputs = vec![TileInput {
        tile_id: "t+0000+0000".to_string(),
        rasters: TileRasters {
            width: 4,
            height: 4,
            elevation_m: vec![12.0; 16],
            landcover: vec![1; 16],
            canopy_m: vec![8; 16],
            environment_rgba: vec![128; 64],
        },
        vectors: TileVectors {
            roads: vec![RoadFeature {
                id: 1,
                class: "motorway".to_string(),
                lanes: 2,
                width_m: 8.5,
                surface: "asphalt".to_string(),
                speed_kph: 120,
                z_layer: 0,
                oneway: true,
                points_xyz: vec![[0.0, 12.0, 0.0], [500.0, 12.0, 0.0]],
            }],
            ..Default::default()
        },
    }];
    compile_tiles_parallel(&ir_root, &manifest, inputs).unwrap();

    let (progress_tx, _) = broadcast::channel(16);
    let state = AppState {
        workspace_root: ws_root.clone(),
        registry: Arc::new(PluginRegistry::discover(&ws_root.join("plugins")).unwrap()),
        progress_tx,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, build_router(state)).await.unwrap();
    });

    let client = reqwest::Client::new();
    let health = client
        .get(format!("http://{addr}/api/health"))
        .send()
        .await
        .unwrap();
    assert!(health.status().is_success());

    let glb_resp = client
        .get(format!("http://{addr}/api/projects/demo/tiles/t+0000+0000/preview.glb"))
        .send()
        .await
        .unwrap();
    assert!(glb_resp.status().is_success());
    let bytes = glb_resp.bytes().await.unwrap();
    let parsed = Gltf::from_slice(&bytes).unwrap();
    assert!(!parsed.meshes().collect::<Vec<_>>().is_empty());
    assert!(ws_root.join("projects/demo/preview/ATTRIBUTION.txt").exists());
}
```

- [ ] **Step 2: Run full workspace verification gate**

Run:
```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```
Expected: All formatting, clippy lints, unit tests, and `e2e_smoke` PASS.

- [ ] **Step 3: Commit**

```bash
git add crates/wf-server/Cargo.toml crates/wf-server/tests/e2e_smoke.rs
git commit -m "test(wf-server): add live E2E smoke test for compiled tile GLB preview"
```
