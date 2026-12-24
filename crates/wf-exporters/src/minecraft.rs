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
    pub region_count: usize,
    pub size_blocks: usize,
    pub meters_per_block: u32,
    pub requested_meters_per_block: u32,
    pub effective_meters_per_block: f64,
}

const DATA_VERSION: i32 = 3953; // Minecraft 1.21
const SECTION_MIN_Y: i32 = -4; // Y = -64
const SECTION_COUNT: i32 = 24; // sections -4..19 (Y = -64..319)
const REGION_BLOCKS: usize = 512;

fn wall_palette_id_for_use(use_kind: &str) -> u8 {
    match use_kind.to_ascii_lowercase().as_str() {
        "residential" | "house" | "detached" | "apartments" => 6, // bricks
        "industrial" | "warehouse" | "factory" => 8,              // smooth_stone
        "commercial" | "office" | "retail" => 9,                  // white_concrete
        _ => 5,                                                   // gray_concrete
    }
}

fn biome_for_landcover(lc: u8, elev_above_min: f32) -> &'static str {
    match lc {
        5 => "minecraft:river",
        2 => "minecraft:forest",
        3 => "minecraft:meadow",
        6 => {
            if elev_above_min > 150.0 {
                "minecraft:snowy_slopes"
            } else {
                "minecraft:stony_peaks"
            }
        }
        _ => "minecraft:plains",
    }
}

pub fn export_minecraft_zip(
    ir_root: &Path,
    out_zip: &Path,
    mod_name: &str,
) -> Result<MinecraftSummary> {
    export_minecraft_zip_with_scale(ir_root, out_zip, mod_name, 4)
}

pub fn export_minecraft_zip_with_scale(
    ir_root: &Path,
    out_zip: &Path,
    mod_name: &str,
    requested_mpb: u32,
) -> Result<MinecraftSummary> {
    let mpb = match requested_mpb {
        1 | 2 | 4 | 8 => requested_mpb,
        _ => 4,
    };
    let world = load_stitched_world(ir_root)?;
    let rasters = world.rasters;
    let vectors = world.vectors;
    let world_w = world.world_width_m.max(1.0);
    let world_d = world.world_depth_m.max(1.0);
    let world_span = world_w.max(world_d);

    // Compute region count (1..=4 per axis => 512..=2048 blocks max to avoid OOM)
    let target_blocks = (world_span / f64::from(mpb)).ceil() as usize;
    let regions_per_side = target_blocks.div_ceil(REGION_BLOCKS).clamp(1, 4);
    let size = regions_per_side * REGION_BLOCKS;
    let pad_x = (world_span - world_w) * 0.5;
    let pad_z = (world_span - world_d) * 0.5;
    let meters_per_block_eff = world_span / (size as f64);

    if let Some(parent) = out_zip.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let attr = build_attribution_txt(ir_root)?;

    let mut heights = vec![64i32; size * size];
    let mut elev_rel = vec![0.0f32; size * size];
    let mut lc_grid = vec![1u8; size * size];
    let mut surface_kind = vec![0u8; size * size]; // 0=grass, 1=road, 2=building, 3=water
    let mut bldg_base_y = vec![0i32; size * size];
    let mut bldg_roof_y = vec![0i32; size * size];
    let mut bldg_mat_id = vec![6u8; size * size];
    let mut bldg_owner = vec![0u32; size * size];

    let min_e = rasters
        .elevation_m
        .iter()
        .copied()
        .fold(f32::INFINITY, f32::min);
    let min_e = if min_e.is_finite() { min_e } else { 0.0 };

    for z in 0..size {
        let wz = (z as f64 / (size - 1) as f64) * world_span - pad_z;
        let v = (wz / world_d).clamp(0.0, 1.0);
        for x in 0..size {
            let wx = (x as f64 / (size - 1) as f64) * world_span - pad_x;
            let u = (wx / world_w).clamp(0.0, 1.0);
            let e_raw = (sample_bilinear(&rasters, u, v) - min_e).clamp(0.0, 480.0);
            // Map up to 480m relief into Y = 64..280 cleanly within 1.21 height (-64..319)
            let mut h_val = 64 + (e_raw * 0.45).round() as i32;
            let lx = ((u * f64::from(rasters.width.saturating_sub(1))).round() as usize)
                .min(rasters.width.saturating_sub(1) as usize);
            let lz = ((v * f64::from(rasters.height.saturating_sub(1))).round() as usize)
                .min(rasters.height.saturating_sub(1) as usize);
            let lc = rasters
                .landcover
                .get(lz * (rasters.width as usize) + lx)
                .copied()
                .unwrap_or(1);
            let idx = z * size + x;
            lc_grid[idx] = lc;
            elev_rel[idx] = e_raw;
            if wz >= 0.0 && wz <= world_d && wx >= 0.0 && wx <= world_w && lc == 5 {
                surface_kind[idx] = 3;
                h_val = (h_val - 1).max(-60);
            }
            heights[idx] = h_val.clamp(-60, 300);
        }
    }

    for road in vectors.roads.iter().take(2500) {
        let brush_r = ((f64::from(road.width_m.max(4.0)) * 0.5) / meters_per_block_eff.max(0.5))
            .ceil()
            .clamp(0.0, 4.0) as isize;
        let r2 = (brush_r as f64 + 0.35).powi(2);
        for win in road.points_xyz.windows(2) {
            let x0 = (((win[0][0] + pad_x) / world_span) * (size - 1) as f64)
                .clamp(0.0, (size - 1) as f64);
            let z0 = (((win[0][2] + pad_z) / world_span) * (size - 1) as f64)
                .clamp(0.0, (size - 1) as f64);
            let x1 = (((win[1][0] + pad_x) / world_span) * (size - 1) as f64)
                .clamp(0.0, (size - 1) as f64);
            let z1 = (((win[1][2] + pad_z) / world_span) * (size - 1) as f64)
                .clamp(0.0, (size - 1) as f64);
            let steps = ((x1 - x0).abs().max((z1 - z0).abs()).ceil() as usize).max(1);
            for s in 0..=steps {
                let t = s as f64 / steps as f64;
                let bx = (x0 + (x1 - x0) * t).round() as isize;
                let bz = (z0 + (z1 - z0) * t).round() as isize;
                for dz in -brush_r..=brush_r {
                    let pz = bz + dz;
                    if pz < 0 || pz >= size as isize {
                        continue;
                    }
                    for dx in -brush_r..=brush_r {
                        let px = bx + dx;
                        if px < 0 || px >= size as isize {
                            continue;
                        }
                        if (dx * dx + dz * dz) as f64 <= r2 {
                            surface_kind[(pz as usize) * size + (px as usize)] = 1;
                        }
                    }
                }
            }
        }
    }

    // Buildings: flat foundation at max ground height under footprint + constant roof Y + hollow interior
    let mut owner_counter = 1u32;
    for b in vectors.buildings.iter().take(2000) {
        if b.footprint_xy.len() < 3 {
            continue;
        }
        let h_blocks = ((f64::from(b.height_m.max(4.0)) / meters_per_block_eff.max(1.5)).round()
            as i32)
            .clamp(4, 64);
        let wall_mat = wall_palette_id_for_use(&b.use_kind);
        let min_bx = (((b
            .footprint_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::INFINITY, f64::min)
            + pad_x)
            / world_span)
            * (size - 1) as f64)
            .floor()
            .clamp(0.0, (size - 1) as f64) as usize;
        let max_bx = (((b
            .footprint_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::NEG_INFINITY, f64::max)
            + pad_x)
            / world_span)
            * (size - 1) as f64)
            .ceil()
            .clamp(0.0, (size - 1) as f64) as usize;
        let min_bz = (((b
            .footprint_xy
            .iter()
            .map(|p| p[1])
            .fold(f64::INFINITY, f64::min)
            + pad_z)
            / world_span)
            * (size - 1) as f64)
            .floor()
            .clamp(0.0, (size - 1) as f64) as usize;
        let max_bz = (((b
            .footprint_xy
            .iter()
            .map(|p| p[1])
            .fold(f64::NEG_INFINITY, f64::max)
            + pad_z)
            / world_span)
            * (size - 1) as f64)
            .ceil()
            .clamp(0.0, (size - 1) as f64) as usize;

        let mut cells = Vec::new();
        let mut max_ground = -64i32;
        for bz in min_bz..=max_bz {
            for bx in min_bx..=max_bx {
                let wx = (bx as f64 / (size - 1) as f64) * world_span - pad_x;
                let wz = (bz as f64 / (size - 1) as f64) * world_span - pad_z;
                if point_in_poly(wx, wz, &b.footprint_xy) {
                    let idx = bz * size + bx;
                    max_ground = max_ground.max(heights[idx]);
                    cells.push(idx);
                }
            }
        }
        if cells.is_empty() {
            continue;
        }
        let roof_y = (max_ground + h_blocks).min(315);
        let owner = owner_counter;
        owner_counter = owner_counter.wrapping_add(1).max(1);
        for idx in cells {
            surface_kind[idx] = 2;
            bldg_base_y[idx] = max_ground;
            bldg_roof_y[idx] = bldg_roof_y[idx].max(roof_y);
            bldg_mat_id[idx] = wall_mat;
            bldg_owner[idx] = owner;
        }
    }

    let spawn_c = size / 2;
    let level_dat = build_level_dat(
        mod_name,
        spawn_c as i32,
        heights[spawn_c * size + spawn_c] + 2,
        spawn_c as i32,
    )?;

    let grid = WorldBlockGrid {
        size,
        heights: &heights,
        elev_rel: &elev_rel,
        lc_grid: &lc_grid,
        surface_kind: &surface_kind,
        bldg_base_y: &bldg_base_y,
        bldg_roof_y: &bldg_roof_y,
        bldg_mat_id: &bldg_mat_id,
        bldg_owner: &bldg_owner,
    };

    let file = std::fs::File::create(out_zip)?;
    let mut zip = ZipWriter::new(file);
    write_zip_entry(&mut zip, &format!("{mod_name}/level.dat"), &level_dat)?;

    let mut region_count = 0usize;
    let mut chunk_count = 0usize;
    for rz in 0..regions_per_side {
        for rx in 0..regions_per_side {
            let mca_bytes = build_anvil_region(&grid, rx, rz)?;
            write_zip_entry(
                &mut zip,
                &format!("{mod_name}/region/r.{rx}.{rz}.mca"),
                &mca_bytes,
            )?;
            region_count += 1;
            chunk_count += 1024;
        }
    }
    write_zip_entry(&mut zip, "ATTRIBUTION.txt", attr.as_bytes())?;
    zip.finish()?;

    Ok(MinecraftSummary {
        zip_path: out_zip.to_string_lossy().to_string(),
        chunk_count,
        region_count,
        size_blocks: size,
        meters_per_block: mpb,
        requested_meters_per_block: requested_mpb,
        effective_meters_per_block: meters_per_block_eff,
    })
}

struct WorldBlockGrid<'a> {
    size: usize,
    heights: &'a [i32],
    elev_rel: &'a [f32],
    lc_grid: &'a [u8],
    surface_kind: &'a [u8],
    bldg_base_y: &'a [i32],
    bldg_roof_y: &'a [i32],
    bldg_mat_id: &'a [u8],
    bldg_owner: &'a [u32],
}

impl<'a> WorldBlockGrid<'a> {
    fn is_building_wall(&self, wx: usize, wz: usize) -> bool {
        let owner = self.bldg_owner[wz * self.size + wx];
        if owner == 0 {
            return false;
        }
        if wx == 0 || wz == 0 || wx + 1 >= self.size || wz + 1 >= self.size {
            return true;
        }
        self.bldg_owner[wz * self.size + (wx - 1)] != owner
            || self.bldg_owner[wz * self.size + (wx + 1)] != owner
            || self.bldg_owner[(wz - 1) * self.size + wx] != owner
            || self.bldg_owner[(wz + 1) * self.size + wx] != owner
    }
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

    // WorldGenSettings (flat void overworld + nether/end dimension stubs)
    nbt_tag_header(&mut nbt, 10, "WorldGenSettings");
    nbt_byte(&mut nbt, "bonus_chest", 0);
    nbt_long(&mut nbt, "seed", 0);
    nbt_byte(&mut nbt, "generate_features", 0);
    nbt_tag_header(&mut nbt, 10, "dimensions");

    // Overworld
    nbt_tag_header(&mut nbt, 10, "minecraft:overworld");
    nbt_string(&mut nbt, "type", "minecraft:overworld");
    nbt_tag_header(&mut nbt, 10, "generator");
    nbt_string(&mut nbt, "type", "minecraft:flat");
    nbt_tag_header(&mut nbt, 10, "settings");
    nbt_string(&mut nbt, "biome", "minecraft:the_void");
    nbt_byte(&mut nbt, "lakes", 0);
    nbt_byte(&mut nbt, "features", 0);
    nbt_tag_header(&mut nbt, 9, "structure_overrides");
    nbt.push(8); // TAG_String empty list
    nbt.extend_from_slice(&(0i32).to_be_bytes());
    nbt_tag_header(&mut nbt, 9, "layers");
    nbt.push(10); // TAG_Compound list
    nbt.extend_from_slice(&(1i32).to_be_bytes());
    nbt_string(&mut nbt, "block", "minecraft:air");
    nbt_int(&mut nbt, "height", 1);
    nbt.push(0); // end layer
    nbt.push(0); // end settings
    nbt.push(0); // end generator
    nbt.push(0); // end overworld

    // Nether stub
    nbt_tag_header(&mut nbt, 10, "minecraft:the_nether");
    nbt_string(&mut nbt, "type", "minecraft:the_nether");
    nbt_tag_header(&mut nbt, 10, "generator");
    nbt_string(&mut nbt, "type", "minecraft:noise");
    nbt_string(&mut nbt, "settings", "minecraft:nether");
    nbt_tag_header(&mut nbt, 10, "biome_source");
    nbt_string(&mut nbt, "type", "minecraft:multi_noise");
    nbt_string(&mut nbt, "preset", "minecraft:nether");
    nbt.push(0); // end biome_source
    nbt.push(0); // end generator
    nbt.push(0); // end nether

    // End stub
    nbt_tag_header(&mut nbt, 10, "minecraft:the_end");
    nbt_string(&mut nbt, "type", "minecraft:the_end");
    nbt_tag_header(&mut nbt, 10, "generator");
    nbt_string(&mut nbt, "type", "minecraft:noise");
    nbt_string(&mut nbt, "settings", "minecraft:end");
    nbt_tag_header(&mut nbt, 10, "biome_source");
    nbt_string(&mut nbt, "type", "minecraft:the_end");
    nbt.push(0); // end biome_source
    nbt.push(0); // end generator
    nbt.push(0); // end end

    nbt.push(0); // end dimensions
    nbt.push(0); // end WorldGenSettings

    nbt.push(0); // end Data
    nbt.push(0); // end root

    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&nbt)?;
    Ok(gz.finish()?)
}

fn build_anvil_region(grid: &WorldBlockGrid<'_>, rx: usize, rz: usize) -> Result<Vec<u8>> {
    let mut header_locs = vec![0u8; 4096];
    let header_times = vec![0u8; 4096];
    let mut body = Vec::new();
    let mut sector_offset = 2u32;

    for lcz in 0..32 {
        for lcx in 0..32 {
            let cx = rx * 32 + lcx;
            let cz = rz * 32 + lcz;
            let chunk_nbt = build_chunk_nbt(cx, cz, grid);
            let mut zl = ZlibEncoder::new(Vec::new(), Compression::fast());
            zl.write_all(&chunk_nbt)?;
            let compressed = zl.finish()?;

            let payload_len = 1 + compressed.len();
            let total_len = 4 + payload_len;
            let sectors = total_len.div_ceil(4096) as u32;

            let idx = (lcx + lcz * 32) * 4;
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

fn build_chunk_nbt(cx: usize, cz: usize, grid: &WorldBlockGrid<'_>) -> Vec<u8> {
    let size = grid.size;
    let mut nbt = Vec::new();
    nbt_tag_header(&mut nbt, 10, "");
    nbt_int(&mut nbt, "DataVersion", DATA_VERSION);
    nbt_int(&mut nbt, "xPos", cx as i32);
    nbt_int(&mut nbt, "zPos", cz as i32);
    nbt_int(&mut nbt, "yPos", SECTION_MIN_Y);
    nbt_string(&mut nbt, "Status", "minecraft:full");
    nbt_byte(&mut nbt, "isLightOn", 0);
    nbt_long(&mut nbt, "LastUpdate", 0);
    nbt_long(&mut nbt, "InhabitedTime", 0);

    // Precompute chunk surface max Y and dominant biome
    let mut hm_surface = [0i32; 256];
    let mut hm_floor = [0i32; 256];
    let mut max_chunk_y = -64i32;
    let mut lc_counts = [0u16; 7];
    let mut elev_sum = 0.0f32;
    for lz in 0..16 {
        let wz = cz * 16 + lz;
        for lx in 0..16 {
            let wx = cx * 16 + lx;
            let idx = wz * size + wx;
            let top_y = if grid.surface_kind[idx] == 2 {
                grid.bldg_roof_y[idx]
            } else {
                grid.heights[idx]
            };
            let floor_y = match grid.surface_kind[idx] {
                2 => grid.bldg_roof_y[idx],
                3 => (grid.heights[idx] - 1).max(-64),
                _ => grid.heights[idx],
            };
            hm_surface[lz * 16 + lx] = (top_y + 1) - (-64);
            hm_floor[lz * 16 + lx] = (floor_y + 1) - (-64);
            max_chunk_y = max_chunk_y.max(top_y);
            let lc = (grid.lc_grid[idx] as usize).min(6);
            lc_counts[lc] += 1;
            elev_sum += grid.elev_rel[idx];
        }
    }
    let dominant_lc = lc_counts
        .iter()
        .enumerate()
        .skip(1)
        .max_by_key(|&(_, &c)| c)
        .map(|(i, _)| i as u8)
        .unwrap_or(1);
    let biome_name = biome_for_landcover(dominant_lc, elev_sum / 256.0);

    let packed_surface = pack_heightmap_9bit(&hm_surface);
    let packed_floor = pack_heightmap_9bit(&hm_floor);
    nbt_tag_header(&mut nbt, 10, "Heightmaps");
    for hm_name in [
        "WORLD_SURFACE",
        "MOTION_BLOCKING",
        "MOTION_BLOCKING_NO_LEAVES",
    ] {
        nbt_tag_header(&mut nbt, 12, hm_name);
        nbt.extend_from_slice(&(packed_surface.len() as i32).to_be_bytes());
        for v in packed_surface {
            nbt.extend_from_slice(&v.to_be_bytes());
        }
    }
    nbt_tag_header(&mut nbt, 12, "OCEAN_FLOOR");
    nbt.extend_from_slice(&(packed_floor.len() as i32).to_be_bytes());
    for v in packed_floor {
        nbt.extend_from_slice(&v.to_be_bytes());
    }
    nbt.push(0); // end Heightmaps

    // sections: 24 vertical sections (-4..19 => Y = -64..319)
    nbt_tag_header(&mut nbt, 9, "sections");
    nbt.push(10); // element type: TAG_Compound
    nbt.extend_from_slice(&SECTION_COUNT.to_be_bytes());

    let palette: [(&str, Option<(&str, &str)>); 11] = [
        ("minecraft:air", None),                             // 0
        ("minecraft:bedrock", None),                         // 1
        ("minecraft:stone", None),                           // 2
        ("minecraft:dirt", None),                            // 3
        ("minecraft:grass_block", Some(("snowy", "false"))), // 4
        ("minecraft:gray_concrete", None),                   // 5
        ("minecraft:bricks", None),                          // 6
        ("minecraft:water", None),                           // 7
        ("minecraft:smooth_stone", None),                    // 8
        ("minecraft:white_concrete", None),                  // 9
        ("minecraft:glass", None),                           // 10
    ];

    for sec_y in SECTION_MIN_Y..(SECTION_MIN_Y + SECTION_COUNT) {
        nbt_byte(&mut nbt, "Y", sec_y as i8);

        // biomes compound (single-entry palette per 1.21 Anvil spec)
        nbt_tag_header(&mut nbt, 10, "biomes");
        nbt_tag_header(&mut nbt, 9, "palette");
        nbt.push(8); // TAG_String
        nbt.extend_from_slice(&(1i32).to_be_bytes());
        let b_str = biome_name.as_bytes();
        nbt.extend_from_slice(&(b_str.len() as u16).to_be_bytes());
        nbt.extend_from_slice(b_str);
        nbt.push(0); // end biomes

        let y_base = sec_y * 16;
        nbt_tag_header(&mut nbt, 10, "block_states");

        // Optimize empty all-air sections: single-entry palette with NO data array
        if y_base > max_chunk_y {
            nbt_tag_header(&mut nbt, 9, "palette");
            nbt.push(10); // TAG_Compound
            nbt.extend_from_slice(&(1i32).to_be_bytes());
            nbt_string(&mut nbt, "Name", "minecraft:air");
            nbt.push(0); // end palette entry
            nbt.push(0); // end block_states
            nbt.push(0); // end section compound
            continue;
        }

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
        for ly in 0..16 {
            let wy = y_base + ly;
            for lz in 0..16 {
                let wz = cz * 16 + lz;
                for lx in 0..16 {
                    let wx = cx * 16 + lx;
                    let cell = wz * size + wx;
                    let surf_h = grid.heights[cell];
                    let kind = grid.surface_kind[cell];
                    let block_id: u64 = if wy == -64 {
                        1 // bedrock
                    } else if wy < surf_h - 2 {
                        2 // stone
                    } else if wy < surf_h {
                        3 // dirt
                    } else if wy == surf_h {
                        match kind {
                            1 => 5, // gray_concrete road
                            2 => u64::from(grid.bldg_mat_id[cell]),
                            3 => 7, // water
                            _ => 4, // grass_block
                        }
                    } else if kind == 2 {
                        let base_y = grid.bldg_base_y[cell];
                        let roof_y = grid.bldg_roof_y[cell];
                        let wall_id = u64::from(grid.bldg_mat_id[cell]);
                        if wy <= base_y {
                            // Solid foundation fill on slopes
                            wall_id
                        } else if wy == roof_y {
                            // Constant level flat roof slab
                            wall_id
                        } else if wy < roof_y {
                            if grid.is_building_wall(wx, wz) {
                                if (wy - base_y) % 4 == 2 {
                                    10 // glass window row
                                } else {
                                    wall_id
                                }
                            } else {
                                0 // hollow interior
                            }
                        } else {
                            0 // air
                        }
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
