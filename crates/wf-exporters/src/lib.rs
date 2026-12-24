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

fn parse_tile_xy(tile_id: &str) -> (i32, i32) {
    if tile_id.len() >= 11 && tile_id.starts_with('t') {
        let tx = tile_id[1..6].parse::<i32>().unwrap_or(0);
        let ty = tile_id[6..11].parse::<i32>().unwrap_or(0);
        return (tx, ty);
    }
    (0, 0)
}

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

    let mut parsed = Vec::with_capacity(manifest.tiles.len());
    let mut min_tx = i32::MAX;
    let mut max_tx = i32::MIN;
    let mut min_ty = i32::MAX;
    let mut max_ty = i32::MIN;
    for tid in &manifest.tiles {
        let (tx, ty) = parse_tile_xy(tid);
        min_tx = min_tx.min(tx);
        max_tx = max_tx.max(tx);
        min_ty = min_ty.min(ty);
        max_ty = max_ty.max(ty);
        let tile_dir = ir_root.join("tiles").join(tid);
        let r = read_tile_rasters(&tile_dir)?;
        let v = read_tile_vectors(&tile_dir)?;
        parsed.push((tx, ty, r, v));
    }

    let cols = (max_tx - min_tx + 1).max(1) as usize;
    let rows = (max_ty - min_ty + 1).max(1) as usize;
    let tw = parsed[0].2.width as usize;
    let th = parsed[0].2.height as usize;
    let full_w = cols * tw;
    let full_h = rows * th;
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
                }],
                buildings: vec![BuildingFeature {
                    id: 2,
                    height_m: 12.0,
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
        let mut managed_str = String::new();
        z1.by_name("levels/demo/art/forest/managedItemData.json")
            .unwrap()
            .read_to_string(&mut managed_str)
            .unwrap();
        assert!(managed_str.contains("east_coast_usa/art/shapes/trees/trees_spruce/spruce_01.dae"));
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
        assert!(map_xml_str.contains("<hotspots/>"));
        assert!(map_xml_str.contains("farmlands.xml"));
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
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string(), "t+0001+0000".to_string()],
            attribution: vec![],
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
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string(), "t+0001+0000".to_string()],
            attribution: vec![],
        };
        write_manifest(&ir_root, &manifest).unwrap();
        let shared = BuildingFeature {
            id: 777,
            height_m: 12.0,
            ground_y: 0.0,
            floors: 3,
            roof_shape: "flat".to_string(),
            roof_color: "#888888".to_string(),
            material: "brick".to_string(),
            use_kind: "residential".to_string(),
            landmark: false,
            footprint_xy: vec![[10.0, 10.0], [20.0, 10.0], [20.0, 20.0], [10.0, 20.0]],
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
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![],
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
                    ground_y: 0.0,
                    floors: 3,
                    roof_shape: "flat".to_string(),
                    roof_color: "#888888".to_string(),
                    material: "concrete".to_string(),
                    use_kind: "commercial".to_string(),
                    landmark: false,
                    footprint_xy: l_shape,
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
        // Extract position array and triangle indices, verify no roof triangle lies in the concave notch
        let pos_start = dae.find("id=\"buildings_pos_arr\"").unwrap();
        let pos_gt = dae[pos_start..].find('>').unwrap() + pos_start + 1;
        let pos_end = dae[pos_gt..].find("</float_array>").unwrap() + pos_gt;
        let pos_vals: Vec<f32> = dae[pos_gt..pos_end]
            .split_whitespace()
            .map(|s| s.parse().unwrap())
            .collect();
        let p_start = dae.find("<p>").unwrap() + 3;
        let p_end = dae.find("</p>").unwrap();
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
        for tri in idx_vals.as_chunks::<6>().0 {
            let ni = tri[1];
            let nz = n_vals[ni * 3 + 2];
            if nz > 0.9 {
                roof_tri_count += 1;
                let (v0, v1, v2) = (tri[0], tri[2], tri[4]);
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
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![],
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
}
