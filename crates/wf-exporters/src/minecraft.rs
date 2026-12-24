use crate::{build_attribution_txt, load_stitched_world, sample_bilinear, write_zip_entry};
use anyhow::Result;
use flate2::Compression;
use flate2::write::{GzEncoder, ZlibEncoder};
use serde::Serialize;
use std::io::Write;
use std::path::Path;
use zip::ZipWriter;

#[derive(Debug, Serialize)]
pub struct MinecraftSummary {
    pub zip_path: String,
    pub chunk_count: usize,
}

const DATA_VERSION: i32 = 3953; // Minecraft 1.21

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
    if let Some(parent) = out_zip.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let attr = build_attribution_txt(ir_root)?;

    // Build 512x512 block surface height & block-type map (32x32 chunks = 1 full Anvil region r.0.0.mca)
    const SIZE: usize = 512;
    let mut heights = vec![64i32; SIZE * SIZE];
    let mut surface_kind = vec![0u8; SIZE * SIZE]; // 0=grass, 1=road(gray_concrete), 2=building(bricks), 3=water

    let min_e = rasters
        .elevation_m
        .iter()
        .copied()
        .fold(f32::INFINITY, f32::min);
    let min_e = if min_e.is_finite() { min_e } else { 0.0 };

    for z in 0..SIZE {
        let v = z as f64 / (SIZE - 1) as f64;
        for x in 0..SIZE {
            let u = x as f64 / (SIZE - 1) as f64;
            let e = (sample_bilinear(&rasters, u, v) - min_e).clamp(0.0, 160.0);
            heights[z * SIZE + x] = 64 + (e * 0.4).round() as i32;
            let lx = ((u * f64::from(rasters.width.saturating_sub(1))).round() as usize)
                .min(rasters.width.saturating_sub(1) as usize);
            let lz = ((v * f64::from(rasters.height.saturating_sub(1))).round() as usize)
                .min(rasters.height.saturating_sub(1) as usize);
            if rasters
                .landcover
                .get(lz * (rasters.width as usize) + lx)
                .copied()
                == Some(5)
            {
                surface_kind[z * SIZE + x] = 3;
            }
        }
    }

    for road in vectors.roads.iter().take(2000) {
        for win in road.points_xyz.windows(2) {
            let x0 = ((win[0][0] / world_w) * (SIZE - 1) as f64).clamp(0.0, (SIZE - 1) as f64);
            let z0 = ((win[0][2] / world_d) * (SIZE - 1) as f64).clamp(0.0, (SIZE - 1) as f64);
            let x1 = ((win[1][0] / world_w) * (SIZE - 1) as f64).clamp(0.0, (SIZE - 1) as f64);
            let z1 = ((win[1][2] / world_d) * (SIZE - 1) as f64).clamp(0.0, (SIZE - 1) as f64);
            let steps = ((x1 - x0).abs().max((z1 - z0).abs()).ceil() as usize).max(1);
            for s in 0..=steps {
                let t = s as f64 / steps as f64;
                let bx = (x0 + (x1 - x0) * t).round() as usize;
                let bz = (z0 + (z1 - z0) * t).round() as usize;
                if bx < SIZE && bz < SIZE {
                    surface_kind[bz * SIZE + bx] = 1;
                }
            }
        }
    }

    for b in vectors.buildings.iter().take(1500) {
        if b.footprint_xy.len() < 3 {
            continue;
        }
        let min_bx = ((b
            .footprint_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::INFINITY, f64::min)
            / world_w)
            * (SIZE - 1) as f64)
            .floor()
            .clamp(0.0, (SIZE - 1) as f64) as usize;
        let max_bx = ((b
            .footprint_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::NEG_INFINITY, f64::max)
            / world_w)
            * (SIZE - 1) as f64)
            .ceil()
            .clamp(0.0, (SIZE - 1) as f64) as usize;
        let min_bz = ((b
            .footprint_xy
            .iter()
            .map(|p| p[1])
            .fold(f64::INFINITY, f64::min)
            / world_d)
            * (SIZE - 1) as f64)
            .floor()
            .clamp(0.0, (SIZE - 1) as f64) as usize;
        let max_bz = ((b
            .footprint_xy
            .iter()
            .map(|p| p[1])
            .fold(f64::NEG_INFINITY, f64::max)
            / world_d)
            * (SIZE - 1) as f64)
            .ceil()
            .clamp(0.0, (SIZE - 1) as f64) as usize;
        for bz in min_bz..=max_bz {
            for bx in min_bx..=max_bx {
                let wx = (bx as f64 / (SIZE - 1) as f64) * world_w;
                let wz = (bz as f64 / (SIZE - 1) as f64) * world_d;
                if point_in_poly(wx, wz, &b.footprint_xy) {
                    surface_kind[bz * SIZE + bx] = 2;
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
    let mca_bytes = build_anvil_region(&heights, &surface_kind, SIZE)?;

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
    let mut nbt = Vec::new();
    nbt_tag_header(&mut nbt, 10, "");
    nbt_tag_header(&mut nbt, 10, "Data");
    nbt_int(&mut nbt, "DataVersion", DATA_VERSION);
    nbt_string(&mut nbt, "LevelName", name);
    nbt_int(&mut nbt, "SpawnX", spawn_x);
    nbt_int(&mut nbt, "SpawnY", spawn_y);
    nbt_int(&mut nbt, "SpawnZ", spawn_z);
    nbt_int(&mut nbt, "version", 19133);
    nbt.push(0); // end Data
    nbt.push(0); // end root

    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&nbt)?;
    Ok(gz.finish()?)
}

fn build_anvil_region(heights: &[i32], surface_kind: &[u8], size: usize) -> Result<Vec<u8>> {
    let mut header_locs = vec![0u8; 4096];
    let mut header_times = vec![0u8; 4096];
    let mut body = Vec::new();
    let mut sector_offset = 2u32;

    for cz in 0..32 {
        for cx in 0..32 {
            let chunk_nbt = build_chunk_nbt(cx, cz, heights, surface_kind, size);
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
    let _ = &mut header_times;
    Ok(out)
}

fn build_chunk_nbt(
    cx: usize,
    cz: usize,
    heights: &[i32],
    surface_kind: &[u8],
    size: usize,
) -> Vec<u8> {
    let mut nbt = Vec::new();
    nbt_tag_header(&mut nbt, 10, "");
    nbt_int(&mut nbt, "DataVersion", DATA_VERSION);
    nbt_int(&mut nbt, "xPos", cx as i32);
    nbt_int(&mut nbt, "zPos", cz as i32);
    nbt_int(&mut nbt, "yPos", 0);
    nbt_string(&mut nbt, "Status", "minecraft:full");

    // sections: TAG_List (9) of TAG_Compound (10), 16 vertical sections (Y = 0..15)
    nbt_tag_header(&mut nbt, 9, "sections");
    nbt.push(10); // element type: TAG_Compound
    nbt.extend_from_slice(&(16i32).to_be_bytes());

    let palette = [
        "minecraft:air",           // 0
        "minecraft:bedrock",       // 1
        "minecraft:stone",         // 2
        "minecraft:dirt",          // 3
        "minecraft:grass_block",   // 4
        "minecraft:gray_concrete", // 5
        "minecraft:bricks",        // 6
        "minecraft:water",         // 7
    ];

    for sec_y in 0i32..16 {
        nbt_tag_header(&mut nbt, 3, "Y");
        // Actually Y is TAG_Byte (1) in Anvil 1.21; overwrite tag type byte to 1:
        let len_so_far = nbt.len();
        nbt[len_so_far - 4] = 1; // TAG_Byte
        nbt.push(sec_y as u8);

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
        for block_name in palette {
            nbt_string(&mut nbt, "Name", block_name);
            nbt.push(0);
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
                    let surf_h = heights[wz * size + wx];
                    let kind = surface_kind[wz * size + wx];
                    let block_id: u64 = if wy == 0 {
                        1 // bedrock
                    } else if wy < surf_h - 2 {
                        2 // stone
                    } else if wy < surf_h {
                        3 // dirt
                    } else if wy == surf_h {
                        match kind {
                            1 => 5, // gray_concrete road
                            2 => 6, // bricks building base
                            3 => 7, // water
                            _ => 4, // grass_block
                        }
                    } else if kind == 2 && wy <= surf_h + 5 {
                        6 // extruded 3D brick building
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

fn nbt_int(out: &mut Vec<u8>, name: &str, val: i32) {
    nbt_tag_header(out, 3, name);
    out.extend_from_slice(&val.to_be_bytes());
}

fn nbt_string(out: &mut Vec<u8>, name: &str, val: &str) {
    nbt_tag_header(out, 8, name);
    let bytes = val.as_bytes();
    out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(bytes);
}
