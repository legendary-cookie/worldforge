use crate::{build_attribution_txt, load_stitched_world, sample_bilinear, write_zip_entry};
use anyhow::Result;
use flate2::Compression;
use flate2::write::{GzEncoder, ZlibEncoder};
use serde::Serialize;
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use zip::ZipWriter;

#[derive(Debug, Serialize)]
pub struct MinecraftSummary {
    pub zip_path: String,
    pub chunk_count: usize,
}

const DATA_VERSION: i32 = 3953; // Minecraft 1.21
const SECTION_MIN_Y: i32 = -4; // Y = -64
const SECTION_COUNT: i32 = 20; // sections -4..15 (Y = -64..255)

pub fn export_minecraft_zip(
    ir_root: &Path,
    out_zip: &Path,
    mod_name: &str,
) -> Result<MinecraftSummary> {
    let world = load_stitched_world(ir_root)?;
    let rasters = world.rasters;
    let vectors = world.vectors;
    let world_w = world.world_width_m.max(1.0);
    let world_d = world.world_depth_m.max(1.0);
    // Aspect-preserving square projection onto 512×512 so rectangular worlds aren't squashed
    let world_span = world_w.max(world_d);
    let pad_x = (world_span - world_w) * 0.5;
    let pad_z = (world_span - world_d) * 0.5;
    let meters_per_block = world_span / 512.0;

    if let Some(parent) = out_zip.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let attr = build_attribution_txt(ir_root)?;

    // Build 512x512 block surface height, surface kind, and per-cell building height (32x32 chunks = r.0.0.mca)
    const SIZE: usize = 512;
    let mut heights = vec![64i32; SIZE * SIZE];
    let mut surface_kind = vec![0u8; SIZE * SIZE]; // 0=grass, 1=road, 2=building, 3=water
    let mut bldg_height_blocks = vec![0i32; SIZE * SIZE];

    let min_e = rasters
        .elevation_m
        .iter()
        .copied()
        .fold(f32::INFINITY, f32::min);
    let min_e = if min_e.is_finite() { min_e } else { 0.0 };

    for z in 0..SIZE {
        let wz = (z as f64 / (SIZE - 1) as f64) * world_span - pad_z;
        let v = (wz / world_d).clamp(0.0, 1.0);
        for x in 0..SIZE {
            let wx = (x as f64 / (SIZE - 1) as f64) * world_span - pad_x;
            let u = (wx / world_w).clamp(0.0, 1.0);
            let e = (sample_bilinear(&rasters, u, v) - min_e).clamp(0.0, 160.0);
            let mut h_val = 64 + (e * 0.4).round() as i32;
            let lx = ((u * f64::from(rasters.width.saturating_sub(1))).round() as usize)
                .min(rasters.width.saturating_sub(1) as usize);
            let lz = ((v * f64::from(rasters.height.saturating_sub(1))).round() as usize)
                .min(rasters.height.saturating_sub(1) as usize);
            if wz >= 0.0
                && wz <= world_d
                && wx >= 0.0
                && wx <= world_w
                && rasters
                    .landcover
                    .get(lz * (rasters.width as usize) + lx)
                    .copied()
                    == Some(5)
            {
                surface_kind[z * SIZE + x] = 3;
                // Recess water basins 1 block below surrounding bank so water doesn't flood hillsides
                h_val = (h_val - 1).max(-60);
            }
            heights[z * SIZE + x] = h_val;
        }
    }

    for road in vectors.roads.iter().take(2000) {
        let brush_r = ((f64::from(road.width_m.max(4.0)) * 0.5) / meters_per_block.max(0.5))
            .ceil()
            .clamp(0.0, 4.0) as isize;
        let r2 = (brush_r as f64 + 0.35).powi(2);
        for win in road.points_xyz.windows(2) {
            let x0 = (((win[0][0] + pad_x) / world_span) * (SIZE - 1) as f64)
                .clamp(0.0, (SIZE - 1) as f64);
            let z0 = (((win[0][2] + pad_z) / world_span) * (SIZE - 1) as f64)
                .clamp(0.0, (SIZE - 1) as f64);
            let x1 = (((win[1][0] + pad_x) / world_span) * (SIZE - 1) as f64)
                .clamp(0.0, (SIZE - 1) as f64);
            let z1 = (((win[1][2] + pad_z) / world_span) * (SIZE - 1) as f64)
                .clamp(0.0, (SIZE - 1) as f64);
            let steps = ((x1 - x0).abs().max((z1 - z0).abs()).ceil() as usize).max(1);
            for s in 0..=steps {
                let t = s as f64 / steps as f64;
                let bx = (x0 + (x1 - x0) * t).round() as isize;
                let bz = (z0 + (z1 - z0) * t).round() as isize;
                for dz in -brush_r..=brush_r {
                    let pz = bz + dz;
                    if pz < 0 || pz >= SIZE as isize {
                        continue;
                    }
                    for dx in -brush_r..=brush_r {
                        let px = bx + dx;
                        if px < 0 || px >= SIZE as isize {
                            continue;
                        }
                        if (dx * dx + dz * dz) as f64 <= r2 {
                            surface_kind[(pz as usize) * SIZE + (px as usize)] = 1;
                        }
                    }
                }
            }
        }
    }

    for b in vectors.buildings.iter().take(1500) {
        if b.footprint_xy.len() < 3 {
            continue;
        }
        let h_blocks = ((f64::from(b.height_m.max(3.0)) / meters_per_block.max(1.5)).round()
            as i32)
            .clamp(3, 64);
        let min_bx = (((b
            .footprint_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::INFINITY, f64::min)
            + pad_x)
            / world_span)
            * (SIZE - 1) as f64)
            .floor()
            .clamp(0.0, (SIZE - 1) as f64) as usize;
        let max_bx = (((b
            .footprint_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::NEG_INFINITY, f64::max)
            + pad_x)
            / world_span)
            * (SIZE - 1) as f64)
            .ceil()
            .clamp(0.0, (SIZE - 1) as f64) as usize;
        let min_bz = (((b
            .footprint_xy
            .iter()
            .map(|p| p[1])
            .fold(f64::INFINITY, f64::min)
            + pad_z)
            / world_span)
            * (SIZE - 1) as f64)
            .floor()
            .clamp(0.0, (SIZE - 1) as f64) as usize;
        let max_bz = (((b
            .footprint_xy
            .iter()
            .map(|p| p[1])
            .fold(f64::NEG_INFINITY, f64::max)
            + pad_z)
            / world_span)
            * (SIZE - 1) as f64)
            .ceil()
            .clamp(0.0, (SIZE - 1) as f64) as usize;
        for bz in min_bz..=max_bz {
            for bx in min_bx..=max_bx {
                let wx = (bx as f64 / (SIZE - 1) as f64) * world_span - pad_x;
                let wz = (bz as f64 / (SIZE - 1) as f64) * world_span - pad_z;
                if point_in_poly(wx, wz, &b.footprint_xy) {
                    let idx = bz * SIZE + bx;
                    surface_kind[idx] = 2;
                    bldg_height_blocks[idx] = bldg_height_blocks[idx].max(h_blocks);
                }
            }
        }
    }

    let spawn_c = SIZE / 2;
    let level_dat = build_level_dat(
        mod_name,
        spawn_c as i32,
        heights[spawn_c * SIZE + spawn_c] + 2,
        spawn_c as i32,
    )?;
    let mca_bytes = build_anvil_region(&heights, &surface_kind, &bldg_height_blocks, SIZE)?;

    let file = std::fs::File::create(out_zip)?;
    let mut zip = ZipWriter::new(file);
    write_zip_entry(&mut zip, &format!("{mod_name}/level.dat"), &level_dat)?;
    write_zip_entry(
        &mut zip,
        &format!("{mod_name}/region/r.0.0.mca"),
        &mca_bytes,
    )?;
    write_zip_entry(&mut zip, "ATTRIBUTION.txt", attr.as_bytes())?;
    zip.finish()?;

    Ok(MinecraftSummary {
        zip_path: out_zip.to_string_lossy().to_string(),
        chunk_count: 1024,
    })
}

fn build_level_dat(name: &str, spawn_x: i32, spawn_y: i32, spawn_z: i32) -> Result<Vec<u8>> {
    let last_played = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    let mut nbt = Vec::new();
    nbt_tag_header(&mut nbt, 10, "");
    nbt_tag_header(&mut nbt, 10, "Data");
    nbt_int(&mut nbt, "DataVersion", DATA_VERSION);
    nbt_string(&mut nbt, "LevelName", name);
    nbt_int(&mut nbt, "SpawnX", spawn_x);
    nbt_int(&mut nbt, "SpawnY", spawn_y);
    nbt_int(&mut nbt, "SpawnZ", spawn_z);
    nbt_int(&mut nbt, "version", 19133);
    nbt_int(&mut nbt, "GameType", 1); // Creative
    nbt_byte(&mut nbt, "allowCommands", 1);
    nbt_byte(&mut nbt, "initialized", 1);
    nbt_long(&mut nbt, "LastPlayed", last_played);

    // Version compound required by Minecraft 1.21
    nbt_tag_header(&mut nbt, 10, "Version");
    nbt_int(&mut nbt, "Id", DATA_VERSION);
    nbt_string(&mut nbt, "Name", "1.21");
    nbt_byte(&mut nbt, "Snapshot", 0);
    nbt.push(0); // end Version

    // WorldGenSettings (flat void dimension for unbuilt chunks)
    nbt_tag_header(&mut nbt, 10, "WorldGenSettings");
    nbt_byte(&mut nbt, "bonus_chest", 0);
    nbt_long(&mut nbt, "seed", 0);
    nbt_byte(&mut nbt, "generate_features", 0);
    nbt_tag_header(&mut nbt, 10, "dimensions");
    nbt_tag_header(&mut nbt, 10, "minecraft:overworld");
    nbt_string(&mut nbt, "type", "minecraft:overworld");
    nbt_tag_header(&mut nbt, 10, "generator");
    nbt_string(&mut nbt, "type", "minecraft:flat");
    nbt_tag_header(&mut nbt, 10, "settings");
    nbt_string(&mut nbt, "biome", "minecraft:the_void");
    nbt_byte(&mut nbt, "lakes", 0);
    nbt_byte(&mut nbt, "features", 0);
    nbt_tag_header(&mut nbt, 9, "layers");
    nbt.push(10); // TAG_Compound list
    nbt.extend_from_slice(&(1i32).to_be_bytes());
    nbt_string(&mut nbt, "block", "minecraft:air");
    nbt_int(&mut nbt, "height", 1);
    nbt.push(0); // end layer
    nbt.push(0); // end settings
    nbt.push(0); // end generator
    nbt.push(0); // end overworld
    nbt.push(0); // end dimensions
    nbt.push(0); // end WorldGenSettings

    nbt.push(0); // end Data
    nbt.push(0); // end root

    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&nbt)?;
    Ok(gz.finish()?)
}

fn build_anvil_region(
    heights: &[i32],
    surface_kind: &[u8],
    bldg_height_blocks: &[i32],
    size: usize,
) -> Result<Vec<u8>> {
    let mut header_locs = vec![0u8; 4096];
    let header_times = vec![0u8; 4096];
    let mut body = Vec::new();
    let mut sector_offset = 2u32;

    for cz in 0..32 {
        for cx in 0..32 {
            let chunk_nbt =
                build_chunk_nbt(cx, cz, heights, surface_kind, bldg_height_blocks, size);
            let mut zl = ZlibEncoder::new(Vec::new(), Compression::fast());
            zl.write_all(&chunk_nbt)?;
            let compressed = zl.finish()?;

            let payload_len = 1 + compressed.len();
            let total_len = 4 + payload_len;
            let sectors = total_len.div_ceil(4096) as u32;

            let idx = (cx + cz * 32) * 4;
            header_locs[idx] = ((sector_offset >> 16) & 0xFF) as u8;
            header_locs[idx + 1] = ((sector_offset >> 8) & 0xFF) as u8;
            header_locs[idx + 2] = (sector_offset & 0xFF) as u8;
            header_locs[idx + 3] = sectors as u8;

            body.extend_from_slice(&(payload_len as u32).to_be_bytes());
            body.push(2); // zlib
            body.extend_from_slice(&compressed);
            let pad = (sectors as usize) * 4096 - total_len;
            body.resize(body.len() + pad, 0);

            sector_offset += sectors;
        }
    }

    let mut out = Vec::with_capacity(8192 + body.len());
    out.extend_from_slice(&header_locs);
    out.extend_from_slice(&header_times);
    out.extend_from_slice(&body);
    Ok(out)
}

/// Packs 256 9-bit heightmap values (Minecraft 1.21 format: 7 values per i64, 37 i64s total).
fn pack_heightmap_9bit(values: &[i32; 256]) -> [i64; 37] {
    let mut longs = [0i64; 37];
    for (i, &val) in values.iter().enumerate() {
        let clamped = (val.clamp(0, 511)) as u64;
        let long_idx = i / 7;
        let bit_off = (i % 7) * 9;
        longs[long_idx] |= (clamped << bit_off) as i64;
    }
    longs
}

fn build_chunk_nbt(
    cx: usize,
    cz: usize,
    heights: &[i32],
    surface_kind: &[u8],
    bldg_height_blocks: &[i32],
    size: usize,
) -> Vec<u8> {
    let mut nbt = Vec::new();
    nbt_tag_header(&mut nbt, 10, "");
    nbt_int(&mut nbt, "DataVersion", DATA_VERSION);
    nbt_int(&mut nbt, "xPos", cx as i32);
    nbt_int(&mut nbt, "zPos", cz as i32);
    nbt_int(&mut nbt, "yPos", SECTION_MIN_Y);
    nbt_string(&mut nbt, "Status", "minecraft:full");
    nbt_long(&mut nbt, "LastUpdate", 0);
    nbt_long(&mut nbt, "InhabitedTime", 0);

    // Compute 1.21 Heightmaps (height above world bottom Y = -64, +1 for block top)
    let mut hm_vals = [0i32; 256];
    for lz in 0..16 {
        let wz = cz * 16 + lz;
        for lx in 0..16 {
            let wx = cx * 16 + lx;
            let idx = wz * size + wx;
            let extra = if surface_kind[idx] == 2 {
                bldg_height_blocks[idx].max(3)
            } else {
                0
            };
            hm_vals[lz * 16 + lx] = (heights[idx] + extra + 1) - (-64);
        }
    }
    let packed_hm = pack_heightmap_9bit(&hm_vals);
    nbt_tag_header(&mut nbt, 10, "Heightmaps");
    for hm_name in ["WORLD_SURFACE", "MOTION_BLOCKING"] {
        nbt_tag_header(&mut nbt, 12, hm_name);
        nbt.extend_from_slice(&(packed_hm.len() as i32).to_be_bytes());
        for v in packed_hm {
            nbt.extend_from_slice(&v.to_be_bytes());
        }
    }
    nbt.push(0); // end Heightmaps

    // sections: TAG_List (9) of TAG_Compound (10), 20 vertical sections (-4..15 => Y = -64..255)
    nbt_tag_header(&mut nbt, 9, "sections");
    nbt.push(10); // element type: TAG_Compound
    nbt.extend_from_slice(&SECTION_COUNT.to_be_bytes());

    let palette: [(&str, Option<(&str, &str)>); 8] = [
        ("minecraft:air", None),                             // 0
        ("minecraft:bedrock", None),                         // 1
        ("minecraft:stone", None),                           // 2
        ("minecraft:dirt", None),                            // 3
        ("minecraft:grass_block", Some(("snowy", "false"))), // 4
        ("minecraft:gray_concrete", None),                   // 5
        ("minecraft:bricks", None),                          // 6
        ("minecraft:water", None),                           // 7
    ];

    for sec_y in SECTION_MIN_Y..(SECTION_MIN_Y + SECTION_COUNT) {
        nbt_byte(&mut nbt, "Y", sec_y as i8);

        // biomes compound
        nbt_tag_header(&mut nbt, 10, "biomes");
        nbt_tag_header(&mut nbt, 9, "palette");
        nbt.push(8); // TAG_String
        nbt.extend_from_slice(&(1i32).to_be_bytes());
        let b_str = b"minecraft:plains";
        nbt.extend_from_slice(&(b_str.len() as u16).to_be_bytes());
        nbt.extend_from_slice(b_str);
        nbt.push(0); // end biomes

        // block_states compound
        nbt_tag_header(&mut nbt, 10, "block_states");
        nbt_tag_header(&mut nbt, 9, "palette");
        nbt.push(10); // TAG_Compound
        nbt.extend_from_slice(&(palette.len() as i32).to_be_bytes());
        for (block_name, prop) in palette {
            nbt_string(&mut nbt, "Name", block_name);
            if let Some((pk, pv)) = prop {
                nbt_tag_header(&mut nbt, 10, "Properties");
                nbt_string(&mut nbt, pk, pv);
                nbt.push(0); // end Properties
            }
            nbt.push(0); // end palette entry
        }

        // 4096 blocks packed at 4 bits/block = 256 i64s (16 blocks per i64)
        let mut longs = [0i64; 256];
        let y_base = sec_y * 16;
        for ly in 0..16 {
            let wy = y_base + ly;
            for lz in 0..16 {
                let wz = cz * 16 + lz;
                for lx in 0..16 {
                    let wx = cx * 16 + lx;
                    let cell = wz * size + wx;
                    let surf_h = heights[cell];
                    let kind = surface_kind[cell];
                    let bh = bldg_height_blocks[cell];
                    let block_id: u64 = if wy == -64 {
                        1 // bedrock
                    } else if wy < surf_h - 2 {
                        2 // stone
                    } else if wy < surf_h {
                        3 // dirt
                    } else if wy == surf_h {
                        match kind {
                            1 => 5, // gray_concrete road
                            2 => 6, // bricks building base
                            3 => 7, // water (recessed 1 block below bank)
                            _ => 4, // grass_block
                        }
                    } else if kind == 2 && wy <= surf_h + bh {
                        6 // extruded 3D brick building scaled from b.height_m
                    } else {
                        0 // air
                    };
                    let idx = (ly as usize) * 256 + lz * 16 + lx;
                    let long_idx = idx / 16;
                    let bit_off = (idx % 16) * 4;
                    longs[long_idx] |= (block_id << bit_off) as i64;
                }
            }
        }

        nbt_tag_header(&mut nbt, 12, "data"); // TAG_Long_Array
        nbt.extend_from_slice(&(256i32).to_be_bytes());
        for val in longs {
            nbt.extend_from_slice(&val.to_be_bytes());
        }

        nbt.push(0); // end block_states
        nbt.push(0); // end section compound
    }

    nbt.push(0); // end root
    nbt
}

fn point_in_poly(x: f64, y: f64, poly: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let mut j = poly.len().saturating_sub(1);
    for i in 0..poly.len() {
        let xi = poly[i][0];
        let yi = poly[i][1];
        let xj = poly[j][0];
        let yj = poly[j][1];
        let intersect = ((yi > y) != (yj > y))
            && (x < (xj - xi) * (y - yi) / ((yj - yi).abs().max(1e-12) * (yj - yi).signum()) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn nbt_tag_header(out: &mut Vec<u8>, tag_type: u8, name: &str) {
    out.push(tag_type);
    let bytes = name.as_bytes();
    out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(bytes);
}

fn nbt_byte(out: &mut Vec<u8>, name: &str, val: i8) {
    nbt_tag_header(out, 1, name);
    out.push(val as u8);
}

fn nbt_int(out: &mut Vec<u8>, name: &str, val: i32) {
    nbt_tag_header(out, 3, name);
    out.extend_from_slice(&val.to_be_bytes());
}

fn nbt_long(out: &mut Vec<u8>, name: &str, val: i64) {
    nbt_tag_header(out, 4, name);
    out.extend_from_slice(&val.to_be_bytes());
}

fn nbt_string(out: &mut Vec<u8>, name: &str, val: &str) {
    nbt_tag_header(out, 8, name);
    let bytes = val.as_bytes();
    out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(bytes);
}
