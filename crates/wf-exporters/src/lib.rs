use anyhow::{Context, Result};
use std::io::{Cursor, Write};
use std::path::Path;
use wf_ir::io::{read_manifest, read_tile_rasters, read_tile_vectors};
use wf_ir::schema::TileRasters;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

pub mod beamng;
pub mod fs25;
pub mod minecraft;

pub use beamng::{BeamNgSummary, export_beamng_zip};
pub use fs25::{Fs25Summary, export_fs25_zip};
pub use minecraft::{MinecraftSummary, export_minecraft_zip, export_minecraft_zip_with_scale};

pub(crate) fn encode_16bit_gray_png(
    rasters: &TileRasters,
    out_w: u32,
    out_h: u32,
) -> Result<Vec<u8>> {
    let min_e = rasters
        .elevation_m
        .iter()
        .copied()
        .fold(f32::INFINITY, f32::min);
    let max_e = rasters
        .elevation_m
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max);
    let min_e = if min_e.is_finite() { min_e } else { 0.0 };
    let span = (max_e - min_e).max(1.0);

    let mut raw = Vec::with_capacity((out_w as usize) * (out_h as usize) * 2);
    for y in 0..out_h {
        let v = if out_h > 1 {
            f64::from(y) / f64::from(out_h - 1)
        } else {
            0.0
        };
        for x in 0..out_w {
            let u = if out_w > 1 {
                f64::from(x) / f64::from(out_w - 1)
            } else {
                0.0
            };
            let elev = sample_bilinear(rasters, u, v);
            let norm = ((elev - min_e) / span).clamp(0.0, 1.0);
            let val = (norm * 65535.0).round() as u16;
            raw.extend_from_slice(&val.to_be_bytes());
        }
    }

    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(Cursor::new(&mut buf), out_w, out_h);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Sixteen);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&raw)?;
    }
    Ok(buf)
}

pub(crate) fn sample_bilinear(rasters: &TileRasters, u: f64, v: f64) -> f32 {
    if rasters.elevation_m.is_empty() || rasters.width == 0 || rasters.height == 0 {
        return 0.0;
    }
    let fx = u.clamp(0.0, 1.0) * f64::from(rasters.width.saturating_sub(1));
    let fy = v.clamp(0.0, 1.0) * f64::from(rasters.height.saturating_sub(1));
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(rasters.width as usize - 1);
    let y1 = (y0 + 1).min(rasters.height as usize - 1);
    let tx = (fx - x0 as f64) as f32;
    let ty = (fy - y0 as f64) as f32;
    let w = rasters.width as usize;
    let e00 = rasters.elevation_m[y0 * w + x0];
    let e10 = rasters.elevation_m[y0 * w + x1];
    let e01 = rasters.elevation_m[y1 * w + x0];
    let e11 = rasters.elevation_m[y1 * w + x1];
    let e0 = e00 + (e10 - e00) * tx;
    let e1 = e01 + (e11 - e01) * tx;
    e0 + (e1 - e0) * ty
}

pub(crate) fn build_attribution_txt(ir_root: &Path) -> Result<String> {
    let manifest = read_manifest(ir_root)?;
    let mut out = String::from("WorldForge Generated Mod — Dataset Attribution\n");
    out.push_str("==============================================\n");
    if manifest.attribution.iter().any(|a| a.non_commercial) {
        out.push_str("WARNING: NON-COMMERCIAL datasets enabled. Do not distribute commercially.\n");
    }
    for a in &manifest.attribution {
        out.push_str(&format!("- {} ({})\n", a.dataset, a.license));
    }
    Ok(out)
}

pub(crate) fn write_zip_entry(
    zip: &mut ZipWriter<std::fs::File>,
    path: &str,
    bytes: &[u8],
) -> Result<()> {
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    zip.start_file(path, opts)?;
    zip.write_all(bytes)?;
    Ok(())
}

pub(crate) fn load_first_tile(
    ir_root: &Path,
) -> Result<(String, TileRasters, wf_ir::schema::TileVectors)> {
    let manifest = read_manifest(ir_root)?;
    let tile_id = manifest
        .tiles
        .first()
        .cloned()
        .context("manifest has no tiles")?;
    let tile_dir = ir_root.join("tiles").join(&tile_id);
    let rasters = read_tile_rasters(&tile_dir)?;
    let vectors = read_tile_vectors(&tile_dir)?;
    Ok((tile_id, rasters, vectors))
}

pub(crate) struct StitchedWorld {
    pub rasters: TileRasters,
    pub vectors: wf_ir::schema::TileVectors,
    pub world_width_m: f64,
    pub world_depth_m: f64,
}

/// Maximum dense raster samples (4096 × 4096 = ~160 MiB across elev+lc+canopy+env) permitted
/// in `load_stitched_world` so sparse multi-island polygon selections can never OOM on export (P0-A).
const MAX_STITCHED_RASTER_SAMPLES: u64 = 16_777_216;

pub(crate) fn load_stitched_world(ir_root: &Path) -> Result<StitchedWorld> {
    let manifest = read_manifest(ir_root)?;
    let first_tile_id = manifest
        .tiles
        .first()
        .cloned()
        .context("manifest has no tiles")?;
    if manifest.tiles.len() <= 1 {
        let (_, rasters, vectors) = load_first_tile(ir_root)?;
        return Ok(StitchedWorld {
            rasters,
            vectors,
            world_width_m: manifest.tile_size_m,
            world_depth_m: manifest.tile_size_m,
        });
    }

    // Validate all tile coordinates & dense raster extent BEFORE reading/allocating huge rasters (P0-A)
    let mut coords = Vec::with_capacity(manifest.tiles.len());
    let mut min_tx = i64::MAX;
    let mut max_tx = i64::MIN;
    let mut min_ty = i64::MAX;
    let mut max_ty = i64::MIN;
    for tid in &manifest.tiles {
        let (tx, ty) = wf_ir::projection::parse_tile_id(tid)
            .ok_or_else(|| anyhow::anyhow!("Malformed tile identifier in manifest: '{tid}'"))?;
        let tx64 = i64::from(tx);
        let ty64 = i64::from(ty);
        min_tx = min_tx.min(tx64);
        max_tx = max_tx.max(tx64);
        min_ty = min_ty.min(ty64);
        max_ty = max_ty.max(ty64);
        coords.push((tid.as_str(), tx64, ty64));
    }

    let cols_u64 = u64::try_from(max_tx.saturating_sub(min_tx).saturating_add(1))
        .context("stitched tile column span overflow")?;
    let rows_u64 = u64::try_from(max_ty.saturating_sub(min_ty).saturating_add(1))
        .context("stitched tile row span overflow")?;

    // Inspect first tile raster dimensions before full multi-tile load & allocation
    let first_rasters = read_tile_rasters(&ir_root.join("tiles").join(&first_tile_id))?;
    let tw_u64 = u64::from(first_rasters.width.max(1));
    let th_u64 = u64::from(first_rasters.height.max(1));
    let full_w_u64 = cols_u64
        .checked_mul(tw_u64)
        .ok_or_else(|| anyhow::anyhow!("Stitched dense raster width overflow"))?;
    let full_h_u64 = rows_u64
        .checked_mul(th_u64)
        .ok_or_else(|| anyhow::anyhow!("Stitched dense raster height overflow"))?;
    let total_samples = full_w_u64
        .checked_mul(full_h_u64)
        .ok_or_else(|| anyhow::anyhow!("Stitched dense raster sample count overflow"))?;
    if total_samples > MAX_STITCHED_RASTER_SAMPLES {
        anyhow::bail!(
            "Sparse selection spans {cols_u64}×{rows_u64} sectors ({full_w_u64}×{full_h_u64} = {total_samples} dense raster samples), exceeding the safe {MAX_STITCHED_RASTER_SAMPLES}-sample ceiling for dense stitched exports (BeamNG/FS25/Minecraft). Export individual sectors, select a contiguous region, use a coarser scale, or export to ETS2/ATS (which writes sparse sectors)."
        );
    }

    let mut parsed = Vec::with_capacity(coords.len());
    for (idx, (tid, tx, ty)) in coords.into_iter().enumerate() {
        let tile_dir = ir_root.join("tiles").join(tid);
        let r = if idx == 0 {
            first_rasters.clone()
        } else {
            read_tile_rasters(&tile_dir)?
        };
        let v = read_tile_vectors(&tile_dir)?;
        parsed.push((tx, ty, r, v));
    }

    let cols = cols_u64 as usize;
    let rows = rows_u64 as usize;
    let tw = tw_u64 as usize;
    let th = th_u64 as usize;
    let full_w = full_w_u64 as usize;
    let full_h = full_h_u64 as usize;
    let mut elevation_m = vec![0.0f32; full_w * full_h];
    let mut landcover = vec![1u8; full_w * full_h];
    let mut merged = wf_ir::schema::TileVectors::default();
    let mut seen_buildings = std::collections::HashSet::new();

    for (tx, ty, r, v) in parsed {
        let gx = (tx - min_tx) as usize;
        let gy = (max_ty - ty) as usize;
        for row in 0..th.min(r.height as usize) {
            for col in 0..tw.min(r.width as usize) {
                let src = row * (r.width as usize) + col;
                let dst = (gy * th + row) * full_w + (gx * tw + col);
                if let Some(&e) = r.elevation_m.get(src) {
                    elevation_m[dst] = e;
                }
                if let Some(&lc) = r.landcover.get(src) {
                    landcover[dst] = lc;
                }
            }
        }
        let off_x = (gx as f64) * manifest.tile_size_m;
        let off_z = (gy as f64) * manifest.tile_size_m;
        for mut road in v.roads {
            for pt in &mut road.points_xyz {
                pt[0] += off_x;
                pt[2] += off_z;
            }
            merged.roads.push(road);
        }
        for mut b in v.buildings {
            if !seen_buildings.insert(b.id) {
                continue;
            }
            for pt in &mut b.footprint_xy {
                pt[0] += off_x;
                pt[1] += off_z;
            }
            merged.buildings.push(b);
        }
        for mut rail in v.rails {
            for pt in &mut rail.points_xyz {
                pt[0] += off_x;
                pt[2] += off_z;
            }
            merged.rails.push(rail);
        }
        for mut w in v.water {
            for pt in &mut w.points_xy {
                pt[0] += off_x;
                pt[1] += off_z;
            }
            merged.water.push(w);
        }
        for mut ea in v.economy_admin {
            ea.x += off_x;
            ea.y += off_z;
            merged.economy_admin.push(ea);
        }
    }

    let world_width_m = (cols as f64) * manifest.tile_size_m;
    let world_depth_m = (rows as f64) * manifest.tile_size_m;
    let _ = first_tile_id;
    Ok(StitchedWorld {
        rasters: TileRasters {
            width: full_w as u32,
            height: full_h as u32,
            elevation_m,
            landcover,
            canopy_m: vec![6; full_w * full_h],
            environment_rgba: vec![128; full_w * full_h * 4],
        },
        vectors: merged,
        world_width_m,
        world_depth_m,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use tempfile::tempdir;
    use wf_ir::io::{write_manifest, write_tile_rasters, write_tile_vectors};
    use wf_ir::schema::{
        AttributionEntry, BuildingFeature, DataPreset, RoadFeature, ScaleMode, TileVectors,
        WorldManifest,
    };

    fn make_test_ir(dir: &Path) -> std::path::PathBuf {
        let ir_root = dir.join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 47.16,
            origin_lon: 9.555,
            origin_sw_lat: None,
            origin_sw_lon: None,
            projection_span_lon_deg: None,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![AttributionEntry {
                dataset: "OpenStreetMap".to_string(),
                license: "ODbL".to_string(),
                non_commercial: false,
            }],
            build_generation_id: None,
        };
        write_manifest(&ir_root, &manifest).unwrap();
        let tile_dir = ir_root.join("tiles/t+0000+0000");
        let rasters = TileRasters {
            width: 8,
            height: 8,
            elevation_m: (0..64).map(|i| (i as f32) * 1.5).collect(),
            landcover: vec![1; 64],
            canopy_m: vec![4; 64],
            environment_rgba: vec![128; 64 * 4],
        };
        write_tile_rasters(&tile_dir, &rasters).unwrap();
        write_tile_vectors(
            &tile_dir,
            &TileVectors {
                roads: vec![RoadFeature {
                    id: 1,
                    class: "primary".to_string(),
                    lanes: 2,
                    width_m: 7.0,
                    surface: "asphalt".to_string(),
                    speed_kph: 60,
                    z_layer: 0,
                    oneway: false,
                    points_xyz: vec![[100.0, 5.0, 100.0], [900.0, 15.0, 900.0]],
                    ..Default::default()
                }],
                buildings: vec![BuildingFeature {
                    id: 2,
                    height_m: 12.0,
                    min_height_m: 0.0,
                    ground_y: 8.0,
                    floors: 3,
                    roof_shape: "flat".to_string(),
                    roof_color: "#666666".to_string(),
                    material: "brick".to_string(),
                    use_kind: "residential".to_string(),
                    landmark: false,
                    footprint_xy: vec![
                        [200.0, 200.0],
                        [240.0, 200.0],
                        [240.0, 240.0],
                        [200.0, 240.0],
                    ],
                    ..Default::default()
                }],
                ..Default::default()
            },
        )
        .unwrap();
        ir_root
    }

    #[test]
    fn exports_valid_beamng_fs25_and_minecraft_zips() {
        let dir = tempdir().unwrap();
        let ir_root = make_test_ir(dir.path());

        let beamng_zip = dir.path().join("beamng.zip");
        let b_res = export_beamng_zip(&ir_root, &beamng_zip, "demo").unwrap();
        assert_eq!(b_res.road_count, 1);
        let mut z1 = zip::ZipArchive::new(std::fs::File::open(&beamng_zip).unwrap()).unwrap();
        assert!(z1.by_name("levels/demo/info.json").is_ok());
        // Verify genuine binary .ter v9 header
        let mut ter_bytes = Vec::new();
        z1.by_name("levels/demo/demo.ter")
            .unwrap()
            .read_to_end(&mut ter_bytes)
            .unwrap();
        assert_eq!(ter_bytes[0], 9u8, "BeamNG .ter must be version 9");
        assert_eq!(
            u32::from_le_bytes([ter_bytes[1], ter_bytes[2], ter_bytes[3], ter_bytes[4]]),
            512u32
        );
        // Verify MissionGroup + Sun + ScatterSky + Forest + TSStatic buildings + WaterPlane/dae
        let mut items_str = String::new();
        z1.by_name("levels/demo/main/items.level.json")
            .unwrap()
            .read_to_string(&mut items_str)
            .unwrap();
        assert!(items_str.contains("MissionGroup"));
        assert!(items_str.contains("\"class\":\"Sun\""));
        assert!(items_str.contains("\"class\":\"ScatterSky\""));
        assert!(items_str.contains("\"class\":\"Forest\""));
        assert!(items_str.contains("\"class\":\"TSStatic\""));
        assert!(items_str.contains("/levels/demo/art/shapes/buildings.dae"));
        assert!(items_str.contains("/levels/demo/demo.ter"));
        // Verify squareSize aligns 1:1 with TER_SIZE - 1 (511)
        let ter_line = items_str
            .lines()
            .find(|l| l.contains("\"class\":\"TerrainBlock\""))
            .unwrap();
        let ter_val: serde_json::Value = serde_json::from_str(ter_line).unwrap();
        assert!((ter_val["squareSize"].as_f64().unwrap() - 4000.0 / 511.0).abs() < 1e-6);
        // Verify buildings.dae exists and is valid Collada XML
        let mut dae_str = String::new();
        z1.by_name("levels/demo/art/shapes/buildings.dae")
            .unwrap()
            .read_to_string(&mut dae_str)
            .unwrap();
        assert!(dae_str.contains("<COLLADA"));
        assert!(dae_str.contains("<up_axis>Z_UP</up_axis>"));
        // Verify north-south orientation: northern road point (z=100 < half_d=2000) maps to positive BeamNG Y=+1900
        let road_line = items_str
            .lines()
            .find(|l| l.contains("\"class\":\"DecalRoad\""))
            .unwrap();
        let road_val: serde_json::Value = serde_json::from_str(road_line).unwrap();
        assert!(
            road_val["nodes"][0][1].as_f64().unwrap() > 0.0,
            "northern road node must map to positive BeamNG Y"
        );
        // Verify .ter row 511 (NORTH) has lower elevation than row 0 (SOUTH) for make_test_ir (row 0=0.0, row 7=84.0)
        let south_sample = u16::from_le_bytes([ter_bytes[5], ter_bytes[6]]);
        let north_off = 5 + (511 * 512) * 2;
        let north_sample = u16::from_le_bytes([ter_bytes[north_off], ter_bytes[north_off + 1]]);
        assert!(
            south_sample > north_sample,
            "flipped .ter must place higher southern raster row at row 0 (south={south_sample}, north={north_sample})"
        );
        let mut mats_str = String::new();
        z1.by_name("levels/demo/art/terrains/main.materials.json")
            .unwrap()
            .read_to_string(&mut mats_str)
            .unwrap();
        assert!(mats_str.contains("road_asphalt_2lane"));
        assert!(mats_str.contains("baseColorBaseTex"));
        // Verify self-contained PNG textures + building walls/roof materials + oak & pine forest
        assert!(
            z1.by_name("levels/demo/art/shapes/road_2lane_d.png")
                .is_ok()
        );
        assert!(
            z1.by_name("levels/demo/art/shapes/building_facade_d.png")
                .is_ok()
        );
        assert!(
            z1.by_name("levels/demo/art/shapes/building_roof_d.png")
                .is_ok()
        );
        assert!(
            z1.by_name("levels/demo/art/terrains/wf_grass_d.png")
                .is_ok()
        );
        assert!(mats_str.contains("wf_building_walls"));
        assert!(mats_str.contains("wf_building_roof"));
        let mut managed_str = String::new();
        z1.by_name("levels/demo/art/forest/managedItemData.json")
            .unwrap()
            .read_to_string(&mut managed_str)
            .unwrap();
        assert!(managed_str.contains("east_coast_usa/art/shapes/trees/trees_spruce/spruce_01.dae"));
        assert!(managed_str.contains("oak_tree"));
        assert!(
            z1.by_name("levels/demo/forest/pine_tree.forest4.json")
                .is_ok()
        );
        assert!(z1.by_name("levels/demo/art/shapes/tile.glb").is_err());

        let fs25_zip = dir.path().join("fs25.zip");
        let f_res = export_fs25_zip(&ir_root, &fs25_zip, "demo").unwrap();
        assert_eq!(f_res.dem_size, 1025);
        let mut z2 = zip::ZipArchive::new(std::fs::File::open(&fs25_zip).unwrap()).unwrap();
        let mut desc_str = String::new();
        z2.by_name("modDesc.xml")
            .unwrap()
            .read_to_string(&mut desc_str)
            .unwrap();
        assert!(desc_str.contains("descVersion=\"95\""));
        assert!(desc_str.contains("className=\"FSBaseMission\""));
        assert!(desc_str.contains("icon.png"));
        assert!(z2.by_name("icon.png").is_ok());
        assert!(z2.by_name("maps/map_dem.png").is_ok());
        let mut i3d_str = String::new();
        z2.by_name("maps/map.i3d")
            .unwrap()
            .read_to_string(&mut i3d_str)
            .unwrap();
        assert!(i3d_str.contains("TerrainTransformGroup"));
        assert!(i3d_str.contains("filename=\"map_dem.png\""));
        assert!(!i3d_str.contains("filename=\"maps/map_dem.png\""));
        assert!(i3d_str.contains("filename=\"data/forest01_weight.png\""));
        assert!(i3d_str.contains("filename=\"data/farmland01_weight.png\""));
        let mut map_xml_str = String::new();
        z2.by_name("maps/map.xml")
            .unwrap()
            .read_to_string(&mut map_xml_str)
            .unwrap();
        assert!(map_xml_str.contains("<base>"));
        assert!(map_xml_str.contains("<hotspots>"));
        assert!(map_xml_str.contains("placeableHotspot"));
        assert!(map_xml_str.contains("farmlands.xml"));
        assert!(i3d_str.contains("<IndexedTriangleSet name=\"wfBuildingsWalls\""));
        assert!(i3d_str.contains("<IndexedTriangleSet name=\"wfBuildingsRoofs\""));
        assert!(i3d_str.contains("<IndexedTriangleSet name=\"wfRoadNetwork\""));
        assert!(i3d_str.contains("careerStartPoint"));
        assert!(z2.by_name("maps/farmlands.xml").is_ok());
        assert!(z2.by_name("maps/data/grass01_weight.png").is_ok());
        assert!(z2.by_name("maps/data/forest01_weight.png").is_ok());
        assert!(z2.by_name("maps/data/farmland01_weight.png").is_ok());
        assert!(z2.by_name("maps/data/infoLayer_farmland.png").is_ok());

        let mc_zip = dir.path().join("minecraft.zip");
        let m_res = export_minecraft_zip(&ir_root, &mc_zip, "demo").unwrap();
        assert_eq!(m_res.size_blocks, 1024);
        assert_eq!(m_res.region_count, 4);
        assert_eq!(m_res.chunk_count, 4096);
        let mut z3 = zip::ZipArchive::new(std::fs::File::open(&mc_zip).unwrap()).unwrap();
        assert!(z3.by_name("demo/region/r.1.1.mca").is_ok());
        let mut lvl_gz = Vec::new();
        z3.by_name("demo/level.dat")
            .unwrap()
            .read_to_end(&mut lvl_gz)
            .unwrap();
        let mut lvl_dec = flate2::read::GzDecoder::new(&lvl_gz[..]);
        let mut lvl_nbt = Vec::new();
        lvl_dec.read_to_end(&mut lvl_nbt).unwrap();
        let lvl_lossy = String::from_utf8_lossy(&lvl_nbt);
        assert!(lvl_lossy.contains("Version"));
        assert!(lvl_lossy.contains("WorldGenSettings"));
        assert!(lvl_lossy.contains("structure_overrides"));
        assert!(lvl_lossy.contains("minecraft:the_nether"));
        assert!(lvl_lossy.contains("minecraft:the_end"));
        assert!(lvl_lossy.contains("GameType"));
        assert!(lvl_lossy.contains("allowCommands"));

        let mut mca = z3.by_name("demo/region/r.0.0.mca").unwrap();
        let mut mca_bytes = Vec::new();
        mca.read_to_end(&mut mca_bytes).unwrap();
        assert!(mca_bytes.len() >= 8192);
        assert_eq!(mca_bytes.len() % 4096, 0);
        let mut dec = flate2::read::ZlibDecoder::new(&mca_bytes[8192 + 5..]);
        let mut chunk_nbt = Vec::new();
        dec.read_to_end(&mut chunk_nbt).unwrap();
        let nbt_lossy = String::from_utf8_lossy(&chunk_nbt);
        assert!(nbt_lossy.contains("sections"));
        assert!(nbt_lossy.contains("block_states"));
        assert!(nbt_lossy.contains("minecraft:grass_block"));
        assert!(nbt_lossy.contains("snowy"));
        assert!(nbt_lossy.contains("isLightOn"));
        assert!(nbt_lossy.contains("WORLD_SURFACE"));
        assert!(nbt_lossy.contains("MOTION_BLOCKING"));
        assert!(nbt_lossy.contains("MOTION_BLOCKING_NO_LEAVES"));
        assert!(nbt_lossy.contains("OCEAN_FLOOR"));
        assert!(nbt_lossy.contains("LastUpdate"));
        assert!(nbt_lossy.contains("InhabitedTime"));

        // Verify scale 8 produces compact 1x1 region (512x512 blocks = 1024 chunks)
        let mc_zip_8 = dir.path().join("minecraft_8.zip");
        let m_res_8 = export_minecraft_zip_with_scale(&ir_root, &mc_zip_8, "demo8", 8).unwrap();
        assert_eq!(m_res_8.size_blocks, 512);
        assert_eq!(m_res_8.region_count, 1);
        assert_eq!(m_res_8.chunk_count, 1024);
    }

    #[test]
    fn fs25_escapes_xml_mod_name() {
        let dir = tempdir().unwrap();
        let ir_root = make_test_ir(dir.path());
        let fs25_zip = dir.path().join("fs25_esc.zip");
        export_fs25_zip(&ir_root, &fs25_zip, "Alps & <Test>").unwrap();
        let mut z = zip::ZipArchive::new(std::fs::File::open(&fs25_zip).unwrap()).unwrap();
        let mut desc = String::new();
        z.by_name("modDesc.xml")
            .unwrap()
            .read_to_string(&mut desc)
            .unwrap();
        assert!(desc.contains("Alps &amp; &lt;Test&gt;"));
        assert!(!desc.contains("Alps & <Test>"));
    }

    #[test]
    fn stitched_rectangular_world_preserves_independent_width_and_depth() {
        let dir = tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 47.16,
            origin_lon: 9.555,
            origin_sw_lat: None,
            origin_sw_lon: None,
            projection_span_lon_deg: None,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string(), "t+0001+0000".to_string()],
            attribution: vec![],
            build_generation_id: None,
        };
        write_manifest(&ir_root, &manifest).unwrap();
        for tid in &manifest.tiles {
            let td = ir_root.join("tiles").join(tid);
            write_tile_rasters(
                &td,
                &TileRasters {
                    width: 4,
                    height: 4,
                    elevation_m: vec![10.0; 16],
                    landcover: vec![1; 16],
                    canopy_m: vec![4; 16],
                    environment_rgba: vec![128; 64],
                },
            )
            .unwrap();
            write_tile_vectors(
                &td,
                &TileVectors {
                    rails: vec![wf_ir::schema::RailFeature {
                        id: 1,
                        electrified: true,
                        z_layer: 0,
                        points_xyz: vec![[100.0, 10.0, 2000.0], [500.0, 10.0, 2000.0]],
                        is_tram: false,
                    }],
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let stitched = load_stitched_world(&ir_root).unwrap();
        assert!((stitched.world_width_m - 8000.0).abs() < 1e-6);
        assert!((stitched.world_depth_m - 4000.0).abs() < 1e-6);
        assert_eq!(stitched.vectors.rails.len(), 2);
    }

    #[test]
    fn stitched_world_deduplicates_buildings_by_id() {
        let dir = tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 47.16,
            origin_lon: 9.555,
            origin_sw_lat: None,
            origin_sw_lon: None,
            projection_span_lon_deg: None,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string(), "t+0001+0000".to_string()],
            attribution: vec![],
            build_generation_id: None,
        };
        write_manifest(&ir_root, &manifest).unwrap();
        let shared = BuildingFeature {
            id: 777,
            height_m: 12.0,
            min_height_m: 0.0,
            ground_y: 0.0,
            floors: 3,
            roof_shape: "flat".to_string(),
            roof_color: "#888888".to_string(),
            material: "brick".to_string(),
            use_kind: "residential".to_string(),
            landmark: false,
            footprint_xy: vec![[10.0, 10.0], [20.0, 10.0], [20.0, 20.0], [10.0, 20.0]],
            ..Default::default()
        };
        for tid in &manifest.tiles {
            let td = ir_root.join("tiles").join(tid);
            write_tile_rasters(
                &td,
                &TileRasters {
                    width: 4,
                    height: 4,
                    elevation_m: vec![10.0; 16],
                    landcover: vec![1; 16],
                    canopy_m: vec![4; 16],
                    environment_rgba: vec![128; 64],
                },
            )
            .unwrap();
            write_tile_vectors(
                &td,
                &TileVectors {
                    buildings: vec![shared.clone()],
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let stitched = load_stitched_world(&ir_root).unwrap();
        assert_eq!(
            stitched.vectors.buildings.len(),
            1,
            "duplicate building id across tiles must be deduplicated"
        );
    }

    #[test]
    fn beamng_concave_building_uses_ccw_winding_and_earcut_roof() {
        let dir = tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 47.16,
            origin_lon: 9.555,
            origin_sw_lat: None,
            origin_sw_lon: None,
            projection_span_lon_deg: None,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![],
            build_generation_id: None,
        };
        write_manifest(&ir_root, &manifest).unwrap();
        let td = ir_root.join("tiles/t+0000+0000");
        write_tile_rasters(
            &td,
            &TileRasters {
                width: 4,
                height: 4,
                elevation_m: vec![10.0; 16],
                landcover: vec![1; 16],
                canopy_m: vec![4; 16],
                environment_rgba: vec![128; 64],
            },
        )
        .unwrap();
        // L-shaped concave footprint (6 vertices) in clockwise order
        let l_shape = vec![
            [100.0, 100.0],
            [140.0, 100.0],
            [140.0, 115.0],
            [115.0, 115.0],
            [115.0, 140.0],
            [100.0, 140.0],
        ];
        write_tile_vectors(
            &td,
            &TileVectors {
                buildings: vec![BuildingFeature {
                    id: 9,
                    height_m: 10.0,
                    min_height_m: 0.0,
                    ground_y: 0.0,
                    floors: 3,
                    roof_shape: "flat".to_string(),
                    roof_color: "#888888".to_string(),
                    material: "concrete".to_string(),
                    use_kind: "commercial".to_string(),
                    landmark: false,
                    footprint_xy: l_shape,
                    ..Default::default()
                }],
                ..Default::default()
            },
        )
        .unwrap();
        let zip_path = dir.path().join("beamng_l.zip");
        let summary = export_beamng_zip(&ir_root, &zip_path, "ltest").unwrap();
        assert_eq!(summary.building_count, 1);
        let mut z = zip::ZipArchive::new(std::fs::File::open(&zip_path).unwrap()).unwrap();
        let mut dae = String::new();
        z.by_name("levels/ltest/art/shapes/buildings.dae")
            .unwrap()
            .read_to_string(&mut dae)
            .unwrap();
        // Extract position, normal, UV arrays and roof <triangles material="wf_building_roof">
        assert!(dae.contains("id=\"buildings_uv_arr\""));
        assert!(dae.contains("material=\"wf_building_walls\""));
        assert!(dae.contains("material=\"wf_building_roof\""));
        let pos_start = dae.find("id=\"buildings_pos_arr\"").unwrap();
        let pos_gt = dae[pos_start..].find('>').unwrap() + pos_start + 1;
        let pos_end = dae[pos_gt..].find("</float_array>").unwrap() + pos_gt;
        let pos_vals: Vec<f32> = dae[pos_gt..pos_end]
            .split_whitespace()
            .map(|s| s.parse().unwrap())
            .collect();
        let roof_sec = dae.find("material=\"wf_building_roof\"").unwrap();
        let p_start = dae[roof_sec..].find("<p>").unwrap() + roof_sec + 3;
        let p_end = dae[p_start..].find("</p>").unwrap() + p_start;
        let idx_vals: Vec<usize> = dae[p_start..p_end]
            .split_whitespace()
            .map(|s| s.parse().unwrap())
            .collect();
        let n_start = dae.find("id=\"buildings_norm_arr\"").unwrap();
        let n_gt = dae[n_start..].find('>').unwrap() + n_start + 1;
        let n_end = dae[n_gt..].find("</float_array>").unwrap() + n_gt;
        let n_vals: Vec<f32> = dae[n_gt..n_end]
            .split_whitespace()
            .map(|s| s.parse().unwrap())
            .collect();
        let mut roof_tri_count = 0usize;
        // 3 inputs per vertex (VERTEX, NORMAL, TEXCOORD) => 9 ints per triangle
        for tri in idx_vals.as_chunks::<9>().0 {
            let ni = tri[1];
            let nz = n_vals[ni * 3 + 2];
            if nz > 0.9 {
                roof_tri_count += 1;
                let (v0, v1, v2) = (tri[0], tri[3], tri[6]);
                let p0 = [pos_vals[v0 * 3], pos_vals[v0 * 3 + 1]];
                let p1 = [pos_vals[v1 * 3], pos_vals[v1 * 3 + 1]];
                let p2 = [pos_vals[v2 * 3], pos_vals[v2 * 3 + 1]];
                let cross = (p1[0] - p0[0]) * (p2[1] - p0[1]) - (p1[1] - p0[1]) * (p2[0] - p0[0]);
                assert!(
                    cross >= -1e-4,
                    "roof triangle must be CCW (+Z), got cross={cross}"
                );
                // Centroid must not land inside concave notch: wx in (115,140), wz in (115,140)
                // BeamNG: x = wx - 2000, y = 2000 - wz => x > -1885 && y < 1885
                let cx = (p0[0] + p1[0] + p2[0]) / 3.0;
                let cy = (p0[1] + p1[1] + p2[1]) / 3.0;
                assert!(
                    !(cx > -1884.0 && cy < 1884.0),
                    "earcut roof triangle centroid ({cx}, {cy}) must not fill concave notch"
                );
            }
        }
        assert_eq!(
            roof_tri_count, 4,
            "6-vertex L-shape must yield 4 roof triangles"
        );
    }

    #[test]
    fn minecraft_ocean_floor_is_below_world_surface_on_water_cells() {
        let dir = tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 47.16,
            origin_lon: 9.555,
            origin_sw_lat: None,
            origin_sw_lon: None,
            projection_span_lon_deg: None,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![],
            build_generation_id: None,
        };
        write_manifest(&ir_root, &manifest).unwrap();
        let td = ir_root.join("tiles/t+0000+0000");
        write_tile_rasters(
            &td,
            &TileRasters {
                width: 4,
                height: 4,
                elevation_m: vec![20.0; 16],
                landcover: vec![5; 16], // all water
                canopy_m: vec![0; 16],
                environment_rgba: vec![128; 64],
            },
        )
        .unwrap();
        write_tile_vectors(&td, &TileVectors::default()).unwrap();

        let mc_zip = dir.path().join("mc_water.zip");
        let summary = export_minecraft_zip_with_scale(&ir_root, &mc_zip, "watertest", 8).unwrap();
        assert_eq!(summary.requested_meters_per_block, 8);
        assert!(summary.effective_meters_per_block > 0.0);

        let mut z = zip::ZipArchive::new(std::fs::File::open(&mc_zip).unwrap()).unwrap();
        let mut mca_bytes = Vec::new();
        z.by_name("watertest/region/r.0.0.mca")
            .unwrap()
            .read_to_end(&mut mca_bytes)
            .unwrap();
        let mut dec = flate2::read::ZlibDecoder::new(&mca_bytes[8192 + 5..]);
        let mut nbt = Vec::new();
        dec.read_to_end(&mut nbt).unwrap();

        fn find_long_array(nbt: &[u8], name: &str) -> Vec<i64> {
            let mut key = vec![12u8];
            key.extend_from_slice(&(name.len() as u16).to_be_bytes());
            key.extend_from_slice(name.as_bytes());
            let pos = nbt
                .windows(key.len())
                .position(|w| w == key.as_slice())
                .unwrap()
                + key.len();
            let len = i32::from_be_bytes(nbt[pos..pos + 4].try_into().unwrap()) as usize;
            let mut out = Vec::with_capacity(len);
            for i in 0..len {
                let off = pos + 4 + i * 8;
                out.push(i64::from_be_bytes(nbt[off..off + 8].try_into().unwrap()));
            }
            out
        }
        let unpack = |arr: &[i64], idx: usize| -> i32 {
            let li = idx / 7;
            let bo = (idx % 7) * 9;
            (((arr[li] as u64) >> bo) & 0x1ff) as i32
        };
        let ws = find_long_array(&nbt, "WORLD_SURFACE");
        let of = find_long_array(&nbt, "OCEAN_FLOOR");
        assert!(
            unpack(&of, 0) < unpack(&ws, 0),
            "OCEAN_FLOOR ({}) must be below WORLD_SURFACE ({}) on water cells",
            unpack(&of, 0),
            unpack(&ws, 0)
        );
    }

    #[test]
    fn minecraft_elevated_building_over_road_preserves_clearance_and_heightmaps() {
        let dir = tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 47.16,
            origin_lon: 9.555,
            origin_sw_lat: None,
            origin_sw_lon: None,
            projection_span_lon_deg: None,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![],
            build_generation_id: None,
        };
        write_manifest(&ir_root, &manifest).unwrap();
        let td = ir_root.join("tiles/t+0000+0000");
        let mut landcover = vec![4u8; 64 * 64];
        // Rows 33..=35 (~world z = 2060..2220) are a water channel (lc == 5) inside chunk (16, 16)
        for rz in 33..=35 {
            for rx in 0..64 {
                landcover[rz * 64 + rx] = 5;
            }
        }
        write_tile_rasters(
            &td,
            &TileRasters {
                width: 64,
                height: 64,
                elevation_m: vec![10.0; 64 * 64],
                landcover,
                canopy_m: vec![0; 64 * 64],
                environment_rgba: vec![128; 64 * 64 * 4],
            },
        )
        .unwrap();
        // Place:
        // 1. A wide surface road at z=2015 with an elevated office skybridge (white_concrete) spanning over it
        // 2. A bridge (z_layer=1) across the z=2085 water channel with a taller elevated civic building (gray_concrete) over both
        let tv = TileVectors {
            roads: vec![
                RoadFeature {
                    id: 1,
                    class: "primary".to_string(),
                    lanes: 4,
                    width_m: 28.0,
                    surface: "asphalt".to_string(),
                    speed_kph: 60,
                    z_layer: 0,
                    oneway: false,
                    points_xyz: vec![[0.0, 10.0, 2015.0], [4000.0, 10.0, 2015.0]],
                    ..Default::default()
                },
                RoadFeature {
                    id: 3,
                    class: "primary".to_string(),
                    lanes: 2,
                    width_m: 14.0,
                    surface: "asphalt".to_string(),
                    speed_kph: 60,
                    z_layer: 1,
                    oneway: false,
                    points_xyz: vec![[1700.0, 10.0, 2085.0], [2300.0, 10.0, 2085.0]],
                    ..Default::default()
                },
            ],
            buildings: vec![
                BuildingFeature {
                    id: 2,
                    height_m: 80.0,
                    min_height_m: 32.0,
                    ground_y: 10.0,
                    floors: 12,
                    roof_shape: "flat".to_string(),
                    roof_color: "#777".to_string(),
                    material: "concrete".to_string(),
                    use_kind: "office".to_string(),
                    landmark: false,
                    footprint_xy: vec![
                        [1850.0, 1980.0],
                        [2150.0, 1980.0],
                        [2150.0, 2045.0],
                        [1850.0, 2045.0],
                    ],
                    ..Default::default()
                },
                BuildingFeature {
                    id: 5,
                    height_m: 120.0,
                    min_height_m: 64.0,
                    ground_y: 10.0,
                    floors: 20,
                    roof_shape: "flat".to_string(),
                    roof_color: "#777".to_string(),
                    material: "concrete".to_string(),
                    use_kind: "civic".to_string(),
                    landmark: false,
                    footprint_xy: vec![
                        [1900.0, 2065.0],
                        [2100.0, 2065.0],
                        [2100.0, 2110.0],
                        [1900.0, 2110.0],
                    ],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        write_tile_vectors(&td, &tv).unwrap();

        let mc_zip = dir.path().join("mc_overhang.zip");
        let _ = export_minecraft_zip_with_scale(&ir_root, &mc_zip, "overhangtest", 8).unwrap();

        let mut z = zip::ZipArchive::new(std::fs::File::open(&mc_zip).unwrap()).unwrap();
        let mut mca_bytes = Vec::new();
        z.by_name("overhangtest/region/r.0.0.mca")
            .unwrap()
            .read_to_end(&mut mca_bytes)
            .unwrap();

        // Center chunk (cx=16, cz=16 => blocks wx=256..271, wz=256..271 covering world ~2000..2118)
        let chunk_idx = 16 + 16 * 32;
        let loc_off = chunk_idx * 4;
        let sector_off = ((mca_bytes[loc_off] as usize) << 16)
            | ((mca_bytes[loc_off + 1] as usize) << 8)
            | (mca_bytes[loc_off + 2] as usize);
        assert!(sector_off >= 2, "center chunk must exist in region");
        let byte_off = sector_off * 4096;
        let mut dec = flate2::read::ZlibDecoder::new(&mca_bytes[byte_off + 5..]);
        let mut nbt = Vec::new();
        dec.read_to_end(&mut nbt).unwrap();

        // Real structural NBT reader for Heightmaps and sections[].block_states.{palette,data}
        struct NbtReader<'a> {
            buf: &'a [u8],
            pos: usize,
        }
        impl<'a> NbtReader<'a> {
            fn u8(&mut self) -> u8 {
                let v = self.buf[self.pos];
                self.pos += 1;
                v
            }
            fn u16(&mut self) -> u16 {
                let v = u16::from_be_bytes(self.buf[self.pos..self.pos + 2].try_into().unwrap());
                self.pos += 2;
                v
            }
            fn i32(&mut self) -> i32 {
                let v = i32::from_be_bytes(self.buf[self.pos..self.pos + 4].try_into().unwrap());
                self.pos += 4;
                v
            }
            fn i64(&mut self) -> i64 {
                let v = i64::from_be_bytes(self.buf[self.pos..self.pos + 8].try_into().unwrap());
                self.pos += 8;
                v
            }
            fn string(&mut self) -> String {
                let len = self.u16() as usize;
                let s = std::str::from_utf8(&self.buf[self.pos..self.pos + len])
                    .unwrap()
                    .to_string();
                self.pos += len;
                s
            }
            fn skip(&mut self, tag: u8) {
                match tag {
                    1 => self.pos += 1,
                    2 => self.pos += 2,
                    3 | 5 => self.pos += 4,
                    4 | 6 => self.pos += 8,
                    7 => {
                        let n = self.i32() as usize;
                        self.pos += n;
                    }
                    8 => {
                        let _ = self.string();
                    }
                    9 => {
                        let et = self.u8();
                        let n = self.i32() as usize;
                        for _ in 0..n {
                            self.skip(et);
                        }
                    }
                    10 => loop {
                        let t = self.u8();
                        if t == 0 {
                            break;
                        }
                        let _ = self.string();
                        self.skip(t);
                    },
                    11 => {
                        let n = self.i32() as usize;
                        self.pos += n * 4;
                    }
                    12 => {
                        let n = self.i32() as usize;
                        self.pos += n * 8;
                    }
                    other => panic!("unexpected NBT tag {other}"),
                }
            }
        }

        struct ParsedSection {
            y: i32,
            palette: Vec<String>,
            data: Option<Vec<i64>>,
        }

        let mut r = NbtReader { buf: &nbt, pos: 0 };
        assert_eq!(r.u8(), 10); // root compound
        let _ = r.string();
        let mut heightmaps: std::collections::HashMap<String, Vec<i64>> =
            std::collections::HashMap::new();
        let mut sections: Vec<ParsedSection> = Vec::new();
        loop {
            let tag = r.u8();
            if tag == 0 {
                break;
            }
            let name = r.string();
            if tag == 10 && name == "Heightmaps" {
                loop {
                    let ht = r.u8();
                    if ht == 0 {
                        break;
                    }
                    let hname = r.string();
                    assert_eq!(ht, 12);
                    let len = r.i32() as usize;
                    let mut arr = Vec::with_capacity(len);
                    for _ in 0..len {
                        arr.push(r.i64());
                    }
                    heightmaps.insert(hname, arr);
                }
            } else if tag == 9 && name == "sections" {
                let et = r.u8();
                assert_eq!(et, 10);
                let count = r.i32() as usize;
                for _ in 0..count {
                    let mut sec_y = 0i32;
                    let mut palette = Vec::new();
                    let mut data = None;
                    loop {
                        let st = r.u8();
                        if st == 0 {
                            break;
                        }
                        let sname = r.string();
                        if st == 1 && sname == "Y" {
                            sec_y = i32::from(r.u8() as i8);
                        } else if st == 10 && sname == "block_states" {
                            loop {
                                let bt = r.u8();
                                if bt == 0 {
                                    break;
                                }
                                let bname = r.string();
                                if bt == 9 && bname == "palette" {
                                    let pet = r.u8();
                                    assert_eq!(pet, 10);
                                    let plen = r.i32() as usize;
                                    for _ in 0..plen {
                                        let mut block_name = String::new();
                                        loop {
                                            let pt = r.u8();
                                            if pt == 0 {
                                                break;
                                            }
                                            let pname = r.string();
                                            if pt == 8 && pname == "Name" {
                                                block_name = r.string();
                                            } else {
                                                r.skip(pt);
                                            }
                                        }
                                        palette.push(block_name);
                                    }
                                } else if bt == 12 && bname == "data" {
                                    let dlen = r.i32() as usize;
                                    let mut arr = Vec::with_capacity(dlen);
                                    for _ in 0..dlen {
                                        arr.push(r.i64());
                                    }
                                    data = Some(arr);
                                } else {
                                    r.skip(bt);
                                }
                            }
                        } else {
                            r.skip(st);
                        }
                    }
                    sections.push(ParsedSection {
                        y: sec_y,
                        palette,
                        data,
                    });
                }
            } else {
                r.skip(tag);
            }
        }

        let block_at = |lx: usize, wy: i32, lz: usize| -> &str {
            let sec_y = wy.div_euclid(16);
            let ly = wy.rem_euclid(16) as usize;
            let sec = sections
                .iter()
                .find(|s| s.y == sec_y)
                .expect("section exists");
            if sec.palette.len() == 1 {
                return &sec.palette[0];
            }
            let data = sec.data.as_ref().expect("packed block_states.data");
            let idx = ly * 256 + lz * 16 + lx;
            let bid = (((data[idx / 16] as u64) >> ((idx % 16) * 4)) & 0xF) as usize;
            &sec.palette[bid]
        };

        let unpack_hm = |name: &str, lx: usize, lz: usize| -> i32 {
            let arr = heightmaps.get(name).expect("heightmap exists");
            let idx = lz * 16 + lx;
            let li = idx / 7;
            let bo = (idx % 7) * 9;
            (((arr[li] as u64) >> bo) & 0x1ff) as i32
        };

        // 1. Verify an exact overlapping road + elevated office overhang column in block_states.data:
        //    - Asphalt at road surface Y=64
        //    - Open minecraft:air clearance at Y=65..67
        //    - Elevated white_concrete office base slab at Y=68 and roof slab at Y=74
        //    - All 4 heightmaps match the elevated roof top (Y >= 74 => heightmap >= 139)
        let mut verified_road_overhang_cols = 0usize;
        for lz in 0..16 {
            for lx in 0..16 {
                if block_at(lx, 64, lz) == "minecraft:black_concrete"
                    && block_at(lx, 68, lz) == "minecraft:white_concrete"
                {
                    for clear_y in 65..68 {
                        assert_eq!(
                            block_at(lx, clear_y, lz),
                            "minecraft:air",
                            "column ({lx},{lz}) y={clear_y} must stay open air under elevated building"
                        );
                    }
                    assert_eq!(
                        block_at(lx, 74, lz),
                        "minecraft:white_concrete",
                        "column ({lx},{lz}) y=74 must have elevated roof slab"
                    );
                    assert_eq!(
                        block_at(lx, 76, lz),
                        "minecraft:air",
                        "column ({lx},{lz}) y=76 above roof/parapet must be air"
                    );
                    let expected_top = if block_at(lx, 75, lz) == "minecraft:stone_bricks" {
                        75
                    } else {
                        74
                    };
                    let expected_hm = (expected_top + 1) - (-64);
                    for hm in [
                        "WORLD_SURFACE",
                        "MOTION_BLOCKING",
                        "MOTION_BLOCKING_NO_LEAVES",
                        "OCEAN_FLOOR",
                    ] {
                        assert_eq!(
                            unpack_hm(hm, lx, lz),
                            expected_hm,
                            "heightmap {hm} at road+overhang column ({lx},{lz}) must match elevated roof"
                        );
                    }
                    verified_road_overhang_cols += 1;
                }
            }
        }
        assert!(
            verified_road_overhang_cols >= 4,
            "expected overlapping road+overhang voxel columns, found {verified_road_overhang_cols}"
        );

        // 2. Verify a water (Y=63) + bridge (Y=67) + taller elevated civic building (Y=71..78+, plus optional crown)
        //    column has OCEAN_FLOOR matching the elevated building roof (Y >= 78 => hm >= 143), NOT stopping at bridge (Y=67)!
        let mut verified_water_bridge_overhang_cols = 0usize;
        for lz in 0..16 {
            for lx in 0..16 {
                if block_at(lx, 63, lz) == "minecraft:water"
                    && (block_at(lx, 67, lz) == "minecraft:black_concrete"
                        || block_at(lx, 67, lz) == "minecraft:gray_concrete")
                    && block_at(lx, 71, lz) == "minecraft:gray_concrete"
                {
                    let roof_y = (78..=84)
                        .rev()
                        .find(|&y| block_at(lx, y, lz) == "minecraft:gray_concrete")
                        .expect(
                            "taller elevated building over water+bridge must emit roof at y>=78",
                        );
                    assert_eq!(
                        block_at(lx, roof_y + 2, lz),
                        "minecraft:air",
                        "column ({lx},{lz}) above elevated roof/parapet must be air"
                    );
                    let expected_top = if block_at(lx, roof_y + 1, lz) == "minecraft:stone_bricks" {
                        roof_y + 1
                    } else {
                        roof_y
                    };
                    let expected_hm = (expected_top + 1) - (-64);
                    for hm in [
                        "WORLD_SURFACE",
                        "MOTION_BLOCKING",
                        "MOTION_BLOCKING_NO_LEAVES",
                        "OCEAN_FLOOR",
                    ] {
                        assert_eq!(
                            unpack_hm(hm, lx, lz),
                            expected_hm,
                            "heightmap {hm} at water+bridge+overhang column ({lx},{lz}) must include elevated building roof"
                        );
                    }
                    verified_water_bridge_overhang_cols += 1;
                }
            }
        }
        assert!(
            verified_water_bridge_overhang_cols >= 1,
            "expected overlapping water+bridge+overhang voxel column, found {verified_water_bridge_overhang_cols}"
        );
    }

    #[test]
    fn beamng_minecraft_and_fs25_emit_bridges_tunnels_forests_and_3d_meshes() {
        let dir = tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 47.37,
            origin_lon: 8.54,
            origin_sw_lat: None,
            origin_sw_lon: None,
            projection_span_lon_deg: None,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![AttributionEntry {
                dataset: "OpenStreetMap".to_string(),
                license: "ODbL".to_string(),
                non_commercial: false,
            }],
            build_generation_id: None,
        };
        write_manifest(&ir_root, &manifest).unwrap();
        let td = ir_root.join("tiles/t+0000+0000");
        let mut landcover = vec![2u8; 64]; // mostly forest for tree generation
        for cell in landcover.iter_mut().take(8) {
            *cell = 3; // farmland strip
        }
        write_tile_rasters(
            &td,
            &TileRasters {
                width: 8,
                height: 8,
                elevation_m: vec![40.0; 64],
                landcover,
                canopy_m: vec![12; 64],
                environment_rgba: vec![128; 64 * 4],
            },
        )
        .unwrap();
        write_tile_vectors(
            &td,
            &TileVectors {
                roads: vec![
                    RoadFeature {
                        id: 10,
                        class: "motorway".to_string(),
                        lanes: 4,
                        width_m: 14.0,
                        surface: "asphalt".to_string(),
                        speed_kph: 120,
                        z_layer: 0,
                        oneway: false,
                        points_xyz: vec![[300.0, 40.0, 600.0], [1500.0, 40.0, 600.0]],
                        ..Default::default()
                    },
                    RoadFeature {
                        id: 11,
                        class: "primary".to_string(),
                        lanes: 2,
                        width_m: 8.0,
                        surface: "asphalt".to_string(),
                        speed_kph: 70,
                        z_layer: 1, // Elevated bridge
                        oneway: false,
                        points_xyz: vec![[800.0, 45.0, 300.0], [800.0, 45.0, 900.0]],
                        ..Default::default()
                    },
                    RoadFeature {
                        id: 12,
                        class: "secondary".to_string(),
                        lanes: 2,
                        width_m: 7.5,
                        surface: "asphalt".to_string(),
                        speed_kph: 60,
                        z_layer: -1, // Underground tunnel
                        oneway: false,
                        points_xyz: vec![[1200.0, 34.0, 1200.0], [1800.0, 34.0, 1200.0]],
                        ..Default::default()
                    },
                ],
                buildings: vec![BuildingFeature {
                    id: 99,
                    height_m: 15.0,
                    min_height_m: 0.0,
                    ground_y: 40.0,
                    floors: 4,
                    roof_shape: "flat".to_string(),
                    roof_color: "#8b4513".to_string(),
                    material: "brick".to_string(),
                    use_kind: "residential".to_string(),
                    landmark: true,
                    footprint_xy: vec![
                        [500.0, 800.0],
                        [540.0, 800.0],
                        [540.0, 840.0],
                        [500.0, 840.0],
                    ],
                    ..Default::default()
                }],
                ..Default::default()
            },
        )
        .unwrap();

        // 1. BeamNG.drive: 3D bridges.dae, motorway PBR material, self-contained PNGs, road-aligned spawn
        let b_zip = dir.path().join("rich_beamng.zip");
        let b_sum = export_beamng_zip(&ir_root, &b_zip, "alps").unwrap();
        assert_eq!(b_sum.bridge_count, 1);
        assert!(b_sum.forest_count > 0);
        let mut zb = zip::ZipArchive::new(std::fs::File::open(&b_zip).unwrap()).unwrap();
        let mut bridges_dae = String::new();
        zb.by_name("levels/alps/art/shapes/bridges.dae")
            .unwrap()
            .read_to_string(&mut bridges_dae)
            .unwrap();
        assert!(bridges_dae.contains("<COLLADA"));
        assert!(bridges_dae.contains("<created>"));
        assert!(bridges_dae.contains("<modified>"));
        assert!(bridges_dae.contains("wf_bridge_concrete"));
        let mut bldgs_dae = String::new();
        zb.by_name("levels/alps/art/shapes/buildings.dae")
            .unwrap()
            .read_to_string(&mut bldgs_dae)
            .unwrap();
        assert!(bldgs_dae.contains("<created>"));
        assert!(bldgs_dae.contains("<modified>"));
        let mut mw_png = Vec::new();
        zb.by_name("levels/alps/art/shapes/road_motorway_d.png")
            .unwrap()
            .read_to_end(&mut mw_png)
            .unwrap();
        assert_eq!(&mw_png[..4], &[0x89, b'P', b'N', b'G']);
        let mut items_str = String::new();
        zb.by_name("levels/alps/main/items.level.json")
            .unwrap()
            .read_to_string(&mut items_str)
            .unwrap();
        assert!(items_str.contains("\"material\":\"road_motorway\""));
        assert!(items_str.contains("wf_bridges"));
        // Bridges & tunnels must NOT emit duplicate terrain-draped DecalRoads (only surface z_layer == 0 roads!)
        assert!(!items_str.contains("\"name\":\"road_2\""));
        assert!(!items_str.contains("\"name\":\"road_3\""));
        let spawn_line = items_str
            .lines()
            .find(|l| l.contains("\"class\":\"SpawnSphere\""))
            .unwrap();
        assert!(spawn_line.contains("\"rotationMatrix\""));

        // 2. Minecraft Java 1.21: bridges, tunnels, trees, streetlamps, 16-block palette
        let m_zip = dir.path().join("rich_mc.zip");
        let m_sum = export_minecraft_zip_with_scale(&ir_root, &m_zip, "alps_mc", 8).unwrap();
        assert!(m_sum.bridge_block_count > 0, "expected bridge blocks");
        assert!(m_sum.tunnel_block_count > 0, "expected tunnel blocks");
        assert!(m_sum.tree_count > 0, "expected forest oak trees");
        assert!(m_sum.streetlamp_count > 0, "expected roadside streetlamps");
        let mut zm = zip::ZipArchive::new(std::fs::File::open(&m_zip).unwrap()).unwrap();
        let mut mca = Vec::new();
        zm.by_name("alps_mc/region/r.0.0.mca")
            .unwrap()
            .read_to_end(&mut mca)
            .unwrap();
        let mut dec = flate2::read::ZlibDecoder::new(&mca[8192 + 5..]);
        let mut chunk_nbt = Vec::new();
        dec.read_to_end(&mut chunk_nbt).unwrap();
        let lossy = String::from_utf8_lossy(&chunk_nbt);
        assert!(lossy.contains("minecraft:black_concrete"));
        assert!(lossy.contains("minecraft:stone_bricks"));
        assert!(lossy.contains("minecraft:oak_log"));
        assert!(lossy.contains("minecraft:oak_leaves"));
        assert!(lossy.contains("minecraft:glowstone"));

        // 3. Farming Simulator 25: 3D i3d meshes, populated placeables/vehicles/farmlands
        let f_zip = dir.path().join("rich_fs25.zip");
        let f_sum = export_fs25_zip(&ir_root, &f_zip, "alps_fs").unwrap();
        assert!(f_sum.tree_mesh_count > 0);
        assert_eq!(f_sum.building_count, 1);
        let mut zf = zip::ZipArchive::new(std::fs::File::open(&f_zip).unwrap()).unwrap();
        let mut i3d = String::new();
        zf.by_name("maps/map.i3d")
            .unwrap()
            .read_to_string(&mut i3d)
            .unwrap();
        assert!(i3d.contains("wfBuildingsWallsShape"));
        assert!(i3d.contains("wfBuildingsRoofsShape"));
        assert!(i3d.contains("wfRoadNetworkShape"));
        assert!(i3d.contains("wfForestCanopyShape"));
        assert!(i3d.contains("static=\"true\""));
        let mut placeables = String::new();
        zf.by_name("maps/placeables.xml")
            .unwrap()
            .read_to_string(&mut placeables)
            .unwrap();
        assert!(placeables.contains("wfStarterFarmhouse"));
        assert!(placeables.contains("wfVehicleShop"));
        assert!(placeables.contains("wfGrainSellpoint"));
        let mut vehicles = String::new();
        zf.by_name("maps/vehicles.xml")
            .unwrap()
            .read_to_string(&mut vehicles)
            .unwrap();
        assert!(vehicles.contains("series6M.xml"));
    }

    #[test]
    fn sparse_two_island_export_rejects_oversized_dense_extent_before_allocation() {
        let dir = tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        // Two disconnected Ultra-res (128x128) tiles 474x481 sectors apart (would allocate 34.8 GiB if unguarded!)
        let t0 = "t+0000+0000".to_string();
        let t1 = "t+0473+0480".to_string();
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 0.0,
            origin_lon: 0.0,
            origin_sw_lat: Some(0.0),
            origin_sw_lon: Some(0.0),
            projection_span_lon_deg: Some(17.0),
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Ultra,
            tile_size_m: 4000.0,
            tiles: vec![t0.clone(), t1.clone()],
            attribution: vec![],
            build_generation_id: None,
        };
        write_manifest(&ir_root, &manifest).unwrap();
        let r = TileRasters {
            width: 128,
            height: 128,
            elevation_m: vec![10.0; 128 * 128],
            landcover: vec![1; 128 * 128],
            canopy_m: vec![0; 128 * 128],
            environment_rgba: vec![128; 128 * 128 * 4],
        };
        for tid in [&t0, &t1] {
            let td = ir_root.join("tiles").join(tid);
            write_tile_rasters(&td, &r).unwrap();
            write_tile_vectors(&td, &TileVectors::default()).unwrap();
        }
        let err = load_stitched_world(&ir_root)
            .err()
            .expect("sparse 474x481 dense raster MUST be rejected before allocation!");
        assert!(
            err.to_string().contains("exceeding the safe"),
            "unexpected error: {err}"
        );
    }
}
