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
use parquet::basic::Compression;
use parquet::file::properties::WriterProperties;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs::{self, File};
use std::path::Path;
use std::sync::Arc;
use tiff::decoder::{Decoder, DecodingResult};
use tiff::encoder::{TiffEncoder, colortype};

/// Canonical inventory of every file written by `write_tile_rasters` + `write_tile_vectors`.
/// Kept next to the writers so cache validation cannot drift from serialized outputs.
pub const TILE_OUTPUT_FILES: &[&str] = &[
    "elevation.tif",
    "landcover.tif",
    "canopy.tif",
    "environment.tif",
    "elevation.f32",
    "landcover.u8",
    "environment.rgba",
    "roads.parquet",
    "junctions.parquet",
    "rails.parquet",
    "water.parquet",
    "buildings.parquet",
    "props.parquet",
    "economy_admin.parquet",
];

pub fn write_manifest(ir_root: &Path, manifest: &WorldManifest) -> Result<()> {
    fs::create_dir_all(ir_root)?;
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_path = ir_root.join(format!(
        "manifest.json.{}.{}.tmp",
        std::process::id(),
        unique
    ));
    let path = ir_root.join("manifest.json");
    let json = serde_json::to_string_pretty(manifest)?;
    fs::write(&tmp_path, json)?;
    fs::rename(&tmp_path, &path)?;
    Ok(())
}

pub fn read_manifest(ir_root: &Path) -> Result<WorldManifest> {
    let path = ir_root.join("manifest.json");
    let raw = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

pub fn write_tile_rasters(tile_dir: &Path, rasters: &TileRasters) -> Result<()> {
    fs::create_dir_all(tile_dir)?;
    write_f32_tiff(
        &tile_dir.join("elevation.tif"),
        rasters.width,
        rasters.height,
        &rasters.elevation_m,
    )?;
    write_u8_tiff(
        &tile_dir.join("landcover.tif"),
        rasters.width,
        rasters.height,
        &rasters.landcover,
    )?;
    write_u8_tiff(
        &tile_dir.join("canopy.tif"),
        rasters.width,
        rasters.height,
        &rasters.canopy_m,
    )?;
    write_rgba8_tiff(
        &tile_dir.join("environment.tif"),
        rasters.width,
        rasters.height,
        &rasters.environment_rgba,
    )?;
    let mut elev_bin = Vec::with_capacity(8 + rasters.elevation_m.len() * 4);
    elev_bin.extend_from_slice(&rasters.width.to_le_bytes());
    elev_bin.extend_from_slice(&rasters.height.to_le_bytes());
    for &v in &rasters.elevation_m {
        elev_bin.extend_from_slice(&v.to_le_bytes());
    }
    fs::write(tile_dir.join("elevation.f32"), elev_bin)?;
    let mut lc_bin = Vec::with_capacity(8 + rasters.landcover.len());
    lc_bin.extend_from_slice(&rasters.width.to_le_bytes());
    lc_bin.extend_from_slice(&rasters.height.to_le_bytes());
    lc_bin.extend_from_slice(&rasters.landcover);
    fs::write(tile_dir.join("landcover.u8"), lc_bin)?;
    let mut env_bin = Vec::with_capacity(8 + rasters.environment_rgba.len());
    env_bin.extend_from_slice(&rasters.width.to_le_bytes());
    env_bin.extend_from_slice(&rasters.height.to_le_bytes());
    env_bin.extend_from_slice(&rasters.environment_rgba);
    fs::write(tile_dir.join("environment.rgba"), env_bin)?;
    Ok(())
}

pub fn read_tile_elevation(tile_dir: &Path) -> Result<(u32, u32, Vec<f32>)> {
    read_f32_tiff(&tile_dir.join("elevation.tif"))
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

pub fn read_tile_roads(tile_dir: &Path) -> Result<Vec<RoadFeature>> {
    read_json_parquet::<RoadFeature>(&tile_dir.join("roads.parquet"))
}

pub fn read_tile_buildings_and_roads(
    tile_dir: &Path,
) -> Result<(Vec<BuildingFeature>, Vec<RoadFeature>)> {
    let buildings = read_json_parquet::<BuildingFeature>(&tile_dir.join("buildings.parquet"))?;
    let roads = read_json_parquet::<RoadFeature>(&tile_dir.join("roads.parquet"))?;
    Ok((buildings, roads))
}

pub fn write_tile_vectors(tile_dir: &Path, vectors: &TileVectors) -> Result<()> {
    fs::create_dir_all(tile_dir)?;
    write_json_parquet(&tile_dir.join("roads.parquet"), &vectors.roads)?;
    write_json_parquet(&tile_dir.join("junctions.parquet"), &vectors.junctions)?;
    write_json_parquet(&tile_dir.join("rails.parquet"), &vectors.rails)?;
    write_json_parquet(&tile_dir.join("water.parquet"), &vectors.water)?;
    write_json_parquet(&tile_dir.join("buildings.parquet"), &vectors.buildings)?;
    write_json_parquet(&tile_dir.join("props.parquet"), &vectors.props)?;
    write_json_parquet(
        &tile_dir.join("economy_admin.parquet"),
        &vectors.economy_admin,
    )?;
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
        economy_admin: read_json_parquet::<EconomyAdminFeature>(
            &tile_dir.join("economy_admin.parquet"),
        )?,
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
    let schema = Arc::new(Schema::new(vec![Field::new(
        "payload",
        DataType::Utf8,
        false,
    )]));
    let payloads: Vec<String> = items
        .iter()
        .map(serde_json::to_string)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let array = Arc::new(StringArray::from(payloads));
    let batch = RecordBatch::try_new(schema.clone(), vec![array])?;
    let file = File::create(path)?;
    let props = WriterProperties::builder()
        .set_compression(Compression::SNAPPY)
        .build();
    let mut writer = ArrowWriter::try_new(file, schema, Some(props))?;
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
