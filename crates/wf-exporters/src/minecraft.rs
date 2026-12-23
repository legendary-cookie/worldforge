use crate::{build_attribution_txt, load_first_tile, sample_bilinear, write_zip_entry};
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
    let (_tile_id, rasters, vectors) = load_first_tile(ir_root)?;
    if let Some(parent) = out_zip.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let attr = build_attribution_txt(ir_root)?;

    // Build 256x256 block surface height & block-type map (16x16 chunks)
    const SIZE: usize = 256;
    let mut heights = vec![64i32; SIZE * SIZE];
    let mut surface_kind = vec![0u8; SIZE * SIZE]; // 0=grass, 1=road(gray_concrete), 2=building(bricks)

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
        }
    }

    for road in vectors.roads.iter().take(600) {
        for win in road.points_xyz.windows(2) {
            let x0 = ((win[0][0] / 4000.0) * (SIZE - 1) as f64).clamp(0.0, (SIZE - 1) as f64);
            let z0 = ((win[0][2] / 4000.0) * (SIZE - 1) as f64).clamp(0.0, (SIZE - 1) as f64);
            let x1 = ((win[1][0] / 4000.0) * (SIZE - 1) as f64).clamp(0.0, (SIZE - 1) as f64);
            let z1 = ((win[1][2] / 4000.0) * (SIZE - 1) as f64).clamp(0.0, (SIZE - 1) as f64);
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

    for b in vectors.buildings.iter().take(400) {
        if let Some(first) = b.footprint_xy.first() {
            let bx = ((first[0] / 4000.0) * (SIZE - 1) as f64)
                .clamp(0.0, (SIZE - 1) as f64)
                .round() as usize;
            let bz = ((first[1] / 4000.0) * (SIZE - 1) as f64)
                .clamp(0.0, (SIZE - 1) as f64)
                .round() as usize;
            if bx < SIZE && bz < SIZE {
                surface_kind[bz * SIZE + bx] = 2;
            }
        }
    }

    let level_dat = build_level_dat(mod_name, 128, heights[128 * SIZE + 128] + 2, 128)?;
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
        chunk_count: 256,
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

    for cz in 0..16 {
        for cx in 0..16 {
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
    nbt_int(&mut nbt, "yPos", -4);
    nbt_string(&mut nbt, "Status", "minecraft:full");
    let top_h = heights[(cz * 16) * size + (cx * 16)];
    let top_k = surface_kind[(cz * 16) * size + (cx * 16)];
    nbt_int(&mut nbt, "wfSurfaceY", top_h);
    nbt_int(&mut nbt, "wfSurfaceKind", i32::from(top_k));
    nbt.push(0);
    nbt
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
