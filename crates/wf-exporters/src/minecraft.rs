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
    pub bridge_block_count: usize,
    pub tunnel_block_count: usize,
    pub tree_count: usize,
    pub streetlamp_count: usize,
}

const DATA_VERSION: i32 = 3953; // Minecraft 1.21
const SECTION_MIN_Y: i32 = -4; // Y = -64
const SECTION_COUNT: i32 = 24; // sections -4..19 (Y = -64..319)
const REGION_BLOCKS: usize = 512;

// 16-entry 4-bit block palette (zero extra memory overhead vs 11-entry palette!)
const BLK_AIR: u64 = 0;
const BLK_BEDROCK: u64 = 1;
const BLK_STONE: u64 = 2;
const BLK_DIRT: u64 = 3;
const BLK_GRASS: u64 = 4;
const BLK_ASPHALT: u64 = 5; // black_concrete
const BLK_BRICKS: u64 = 6; // residential walls
const BLK_WATER: u64 = 7;
const BLK_SMOOTH_STONE: u64 = 8; // industrial walls & raised sidewalks
const BLK_WHITE_CONCRETE: u64 = 9; // commercial walls & dashed road centerlines
const BLK_GLASS: u64 = 10; // windows
const BLK_GRAY_CONCRETE: u64 = 11; // generic buildings & bridge decks
const BLK_STONE_BRICKS: u64 = 12; // bridge parapets/piers, tunnel arches, lamp posts, roof trim
const BLK_OAK_LOG: u64 = 13; // forest tree trunks
const BLK_OAK_LEAVES: u64 = 14; // forest tree canopies (persistent=true)
const BLK_GLOWSTONE: u64 = 15; // streetlamps & tunnel ceiling lights

fn wall_palette_id_for_use(use_kind: &str) -> u8 {
    match use_kind.to_ascii_lowercase().as_str() {
        "residential" | "house" | "detached" | "apartments" => BLK_BRICKS as u8,
        "industrial" | "warehouse" | "factory" => BLK_SMOOTH_STONE as u8,
        "commercial" | "office" | "retail" => BLK_WHITE_CONCRETE as u8,
        _ => BLK_GRAY_CONCRETE as u8,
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

    let cell_count = size * size;
    let mut heights = vec![64i32; cell_count];
    let mut elev_rel = vec![0.0f32; cell_count];
    let mut lc_grid = vec![1u8; cell_count];
    // 0=grass, 1=road_asphalt, 2=building, 3=water, 4=road_centerline, 5=sidewalk
    let mut surface_kind = vec![0u8; cell_count];
    let mut bldg_base_y = vec![i32::MIN; cell_count];
    let mut bldg_roof_y = vec![i32::MIN; cell_count];
    let mut bldg_mat_id = vec![BLK_BRICKS as u8; cell_count];
    let mut bldg_owner = vec![0u32; cell_count];
    let mut bldg_door = vec![0u8; cell_count];
    // Bridges (z_layer > 0), tunnels (z_layer < 0), streetlamps, and forest trees
    let mut bridge_y = vec![0i16; cell_count];
    let mut bridge_flags = vec![0u8; cell_count]; // bit 0=parapet, bit 1=pier
    let mut tunnel_y = vec![0i16; cell_count];
    let mut tunnel_flags = vec![0u8; cell_count]; // bit 0=interior, bit 1=wall/arch, bit 2=glowstone
    let mut lamp_grid = vec![0u8; cell_count];
    let mut tree_trunk_h = vec![0u8; cell_count];
    let mut tree_leaf_base = vec![0i16; cell_count];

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
            heights[idx] = h_val.clamp(-60, 295);
        }
    }

    let mut bridge_block_count = 0usize;
    let mut tunnel_block_count = 0usize;
    let mut first_road_cell: Option<(usize, usize)> = None;

    for road in vectors.roads.iter().take(2500) {
        let brush_r = ((f64::from(road.width_m.max(4.0)) * 0.5) / meters_per_block_eff.max(0.5))
            .ceil()
            .clamp(1.0, 4.0) as isize;
        let r2 = (brush_r as f64 + 0.35).powi(2);
        let mark_centerline = road.width_m >= 6.5 || brush_r >= 2;
        let is_bridge = road.z_layer > 0;
        let is_tunnel = road.z_layer < 0;

        // Precompute total polyline steps so bridges & tunnels smoothly ramp into connected surface roads
        let total_road_steps: usize = road
            .points_xyz
            .windows(2)
            .map(|win| {
                let x0 = (((win[0][0] + pad_x) / world_span) * (size - 1) as f64)
                    .clamp(0.0, (size - 1) as f64);
                let z0 = (((win[0][2] + pad_z) / world_span) * (size - 1) as f64)
                    .clamp(0.0, (size - 1) as f64);
                let x1 = (((win[1][0] + pad_x) / world_span) * (size - 1) as f64)
                    .clamp(0.0, (size - 1) as f64);
                let z1 = (((win[1][2] + pad_z) / world_span) * (size - 1) as f64)
                    .clamp(0.0, (size - 1) as f64);
                ((x1 - x0).abs().max((z1 - z0).abs()).ceil() as usize).max(1)
            })
            .sum::<usize>()
            .max(1);
        let bridge_ramp_steps = (total_road_steps / 3).clamp(1, 5);
        let tunnel_ramp_steps = (total_road_steps / 3).clamp(1, 7);

        let mut step_counter = 0usize;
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
                if bx < 0 || bz < 0 || bx >= size as isize || bz >= size as isize {
                    continue;
                }
                let c_idx = (bz as usize) * size + (bx as usize);
                if first_road_cell.is_none() && !is_tunnel && !is_bridge {
                    first_road_cell = Some((bx as usize, bz as usize));
                }

                let edge_step = step_counter.min(total_road_steps.saturating_sub(step_counter));
                if is_bridge {
                    // Smooth approach ramp from surface level (0) up to full deck (+4 blocks)
                    let ramp = (edge_step as f32 / bridge_ramp_steps as f32).clamp(0.0, 1.0);
                    let lift = (4.0 * ramp).round() as i32;
                    let deck_y = (heights[c_idx] + lift).clamp(62, 305) as i16;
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
                            let d2 = (dx * dx + dz * dz) as f64;
                            if d2 <= r2 {
                                let idx = (pz as usize) * size + (px as usize);
                                if bridge_y[idx] == 0 {
                                    bridge_block_count += 1;
                                }
                                bridge_y[idx] = bridge_y[idx].max(deck_y);
                            }
                        }
                    }
                } else if is_tunnel {
                    // Smooth portal ramp from surface level (0) down to underground bore (-7 blocks);
                    // near portals (depth <= 4), set bit 8 so open-cut portals stay clear to sky!
                    let ramp = (edge_step as f32 / tunnel_ramp_steps as f32).clamp(0.0, 1.0);
                    let depth = (7.0 * ramp).round() as i32;
                    let floor_y = (heights[c_idx] - depth).clamp(-56, 280) as i16;
                    let is_portal_cut = depth <= 4;
                    let is_light_step = step_counter.is_multiple_of(8);
                    let outer_r = (brush_r + 1).min(5);
                    let outer_r2 = (outer_r as f64 + 0.35).powi(2);
                    for dz in -outer_r..=outer_r {
                        let pz = bz + dz;
                        if pz < 0 || pz >= size as isize {
                            continue;
                        }
                        for dx in -outer_r..=outer_r {
                            let px = bx + dx;
                            if px < 0 || px >= size as isize {
                                continue;
                            }
                            let d2 = (dx * dx + dz * dz) as f64;
                            if d2 <= outer_r2 {
                                let idx = (pz as usize) * size + (px as usize);
                                if tunnel_y[idx] == 0 {
                                    tunnel_block_count += 1;
                                }
                                tunnel_y[idx] = floor_y;
                                if d2 <= r2 {
                                    tunnel_flags[idx] |= 1; // carved interior bore
                                    if is_portal_cut {
                                        tunnel_flags[idx] |= 8; // open-air portal approach cut
                                    }
                                    if dx == 0 && dz == 0 && is_light_step && !is_portal_cut {
                                        tunnel_flags[idx] |= 4; // ceiling glowstone lamp
                                    }
                                } else if !is_portal_cut {
                                    tunnel_flags[idx] |= 2; // underground stone brick lining
                                }
                            }
                        }
                    }
                } else {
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
                                let idx = (pz as usize) * size + (px as usize);
                                if surface_kind[idx] != 4 {
                                    surface_kind[idx] = 1;
                                }
                            }
                        }
                    }
                    // Dashed white centerline markings along wider roads
                    if mark_centerline && (step_counter % 6) < 3 {
                        surface_kind[c_idx] = 4;
                    }
                }
                step_counter += 1;
            }
        }
    }

    // Derive bridge parapets strictly from the exterior lateral boundary of the rasterized deck
    // (never blocking interior driving lanes or surface-road approach ends), and place support piers
    // only along elevated exterior parapet columns.
    for z in 1..(size - 1) {
        for x in 1..(size - 1) {
            let idx = z * size + x;
            let by = i32::from(bridge_y[idx]);
            if by <= heights[idx] {
                continue; // Low approach transition blends flush into surface road without blocking wall
            }
            let neighbors = [idx - 1, idx + 1, idx - size, idx + size];
            let touches_non_bridge = neighbors.iter().any(|&ni| bridge_y[ni] == 0);
            let touches_road_approach = neighbors
                .iter()
                .any(|&ni| bridge_y[ni] == 0 && (surface_kind[ni] == 1 || surface_kind[ni] == 4));
            if touches_non_bridge && !touches_road_approach {
                bridge_flags[idx] |= 1; // exterior side parapet only
                if by >= heights[idx] + 2 && (x + z).is_multiple_of(8) {
                    bridge_flags[idx] |= 2; // vertical support pier under exterior parapet
                }
            }
        }
    }

    // Add raised smooth-stone sidewalks & periodic glowstone streetlamps alongside surface roads
    let mut streetlamp_count = 0usize;
    let mut sidewalk_cells = Vec::new();
    for z in 1..(size - 1) {
        for x in 1..(size - 1) {
            let idx = z * size + x;
            if surface_kind[idx] != 0 || bridge_y[idx] != 0 {
                continue;
            }
            let touches_road = [
                surface_kind[idx - 1],
                surface_kind[idx + 1],
                surface_kind[idx - size],
                surface_kind[idx + size],
            ]
            .iter()
            .any(|&k| k == 1 || k == 4);
            if touches_road {
                sidewalk_cells.push((x, z, idx));
            }
        }
    }
    for (x, z, idx) in sidewalk_cells {
        surface_kind[idx] = 5; // smooth_stone sidewalk curb
        if (x + z * 3).is_multiple_of(18) && x.is_multiple_of(3) && streetlamp_count < 4000 {
            lamp_grid[idx] = 1;
            streetlamp_count += 1;
        }
    }

    // Buildings: flat foundation + hollow interior + windows + ground doorway + stone-brick roof trim
    let mut owner_counter = 1u32;
    for b in vectors.buildings.iter().take(2000) {
        if b.footprint_xy.len() < 3 {
            continue;
        }
        let vert_scale = meters_per_block_eff.max(1.5);
        let h_blocks = ((f64::from(b.height_m.max(4.0)) / vert_scale).round() as i32).clamp(4, 64);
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
                    cells.push((bx, bz, idx));
                }
            }
        }
        if cells.is_empty() {
            continue;
        }
        let min_h_blocks = ((f64::from(b.min_height_m.max(0.0)) / vert_scale).round() as i32)
            .clamp(0, (h_blocks - 2).max(0));
        let base_y = (max_ground + min_h_blocks).min(308);
        let roof_y = (max_ground + h_blocks).min(312);
        let owner = owner_counter;
        owner_counter = owner_counter.wrapping_add(1).max(1);
        let mid_x = (min_bx + max_bx) / 2;
        let mid_z = (min_bz + max_bz) / 2;
        let is_crowned = h_blocks >= 12 && (max_bx - min_bx) >= 4 && (max_bz - min_bz) >= 4;
        for &(bx, bz, idx) in &cells {
            let crown_bonus = if is_crowned && bx.abs_diff(mid_x) <= 1 && bz.abs_diff(mid_z) <= 1 {
                (h_blocks / 6).clamp(2, 6)
            } else {
                0
            };
            let target_roof = (roof_y + crown_bonus).min(314);
            if min_h_blocks == 0 {
                // Ground-anchored building replaces surface; elevated overhanging parts keep road/ground open underneath!
                surface_kind[idx] = 2;
                lamp_grid[idx] = 0; // never place streetlamp inside a ground-floor building
            } else if bldg_owner[idx] != 0 {
                // Do not overwrite an existing building's lower base when an upper tower tier sits on top
                bldg_roof_y[idx] = bldg_roof_y[idx].max(target_roof);
                continue;
            }
            bldg_base_y[idx] = base_y;
            bldg_roof_y[idx] = bldg_roof_y[idx].max(target_roof);
            bldg_mat_id[idx] = wall_mat;
            bldg_owner[idx] = owner;
        }
        // Carve a 2-block-high front doorway on the midpoint of the south-facing exterior wall
        if min_h_blocks == 0
            && let Some(&(_, _, door_idx)) = cells
                .iter()
                .filter(|&&(bx, _, _)| bx == mid_x)
                .max_by_key(|&&(_, bz, _)| bz)
        {
            bldg_door[door_idx] = 1;
        }
    }

    // Plant oak trees on forest landcover cells (lc == 2) cleanly clear of roads, buildings, and water
    let mut tree_count = 0usize;
    let step_tree = 7usize;
    for tz in (3..(size - 3)).step_by(step_tree) {
        for tx in (3..(size - 3)).step_by(step_tree) {
            let hash = tx.wrapping_mul(73_856_093) ^ tz.wrapping_mul(19_349_663);
            let cx = (tx + (hash % 3)).min(size - 3);
            let cz = (tz + ((hash >> 4) % 3)).min(size - 3);
            let c_idx = cz * size + cx;
            let is_urban_sidewalk_tree =
                (lc_grid[c_idx] == 4 || lc_grid[c_idx] == 1) && (hash % 5 == 0);
            if (lc_grid[c_idx] != 2 && !is_urban_sidewalk_tree)
                || surface_kind[c_idx] != 0
                || bldg_owner[c_idx] != 0
                || bridge_y[c_idx] != 0
                || lamp_grid[c_idx] != 0
            {
                continue;
            }
            // Keep 2-block clearance around trunk so leaves don't clip buildings/roads
            let mut clear = true;
            for dz in -1isize..=1 {
                for dx in -1isize..=1 {
                    let ni = ((cz as isize + dz) as usize) * size + ((cx as isize + dx) as usize);
                    if surface_kind[ni] != 0 || bldg_owner[ni] != 0 || bridge_y[ni] != 0 {
                        clear = false;
                        break;
                    }
                }
                if !clear {
                    break;
                }
            }
            if !clear {
                continue;
            }
            let th = (4 + (hash % 2)) as u8;
            let base_h = heights[c_idx];
            if base_h + i32::from(th) + 3 >= 315 {
                continue;
            }
            tree_trunk_h[c_idx] = th;
            let leaf_base = (base_h + i32::from(th) - 1) as i16;
            for dz in -1isize..=1 {
                for dx in -1isize..=1 {
                    let ni = ((cz as isize + dz) as usize) * size + ((cx as isize + dx) as usize);
                    if surface_kind[ni] == 0 {
                        tree_leaf_base[ni] = tree_leaf_base[ni].max(leaf_base);
                    }
                }
            }
            tree_count += 1;
        }
    }

    // Choose/revalidate safe spawn AFTER buildings, lamps, and trees are stamped so player always
    // spawns on clear solid road/sidewalk/ground with unobstructed headroom.
    let is_clear_spawn_cell = |sx: usize, sz: usize| -> bool {
        let idx = sz * size + sx;
        let sk = surface_kind[idx];
        (sk == 0 || sk == 1 || sk == 4 || sk == 5)
            && bldg_owner[idx] == 0
            && lamp_grid[idx] == 0
            && tree_trunk_h[idx] == 0
            && tree_leaf_base[idx] == 0
            && (bridge_flags[idx] & 1) == 0
    };
    let (spawn_x, spawn_z) = if let Some((rx, rz)) = first_road_cell
        && is_clear_spawn_cell(rx, rz)
    {
        (rx, rz)
    } else {
        let mut chosen = (size / 2, size / 2);
        'find_spawn: for r in 0..48isize {
            for dz in -r..=r {
                for dx in -r..=r {
                    let sx = (size as isize / 2 + dx).clamp(0, size as isize - 1) as usize;
                    let sz = (size as isize / 2 + dz).clamp(0, size as isize - 1) as usize;
                    if is_clear_spawn_cell(sx, sz) {
                        chosen = (sx, sz);
                        break 'find_spawn;
                    }
                }
            }
        }
        chosen
    };
    let spawn_idx = spawn_z * size + spawn_x;
    let spawn_y = heights[spawn_idx].max(i32::from(bridge_y[spawn_idx])) + 2;
    let level_dat = build_level_dat(mod_name, spawn_x as i32, spawn_y, spawn_z as i32)?;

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
        bldg_door: &bldg_door,
        bridge_y: &bridge_y,
        bridge_flags: &bridge_flags,
        tunnel_y: &tunnel_y,
        tunnel_flags: &tunnel_flags,
        lamp_grid: &lamp_grid,
        tree_trunk_h: &tree_trunk_h,
        tree_leaf_base: &tree_leaf_base,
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
        bridge_block_count,
        tunnel_block_count,
        tree_count,
        streetlamp_count,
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
    bldg_door: &'a [u8],
    bridge_y: &'a [i16],
    bridge_flags: &'a [u8],
    tunnel_y: &'a [i16],
    tunnel_flags: &'a [u8],
    lamp_grid: &'a [u8],
    tree_trunk_h: &'a [u8],
    tree_leaf_base: &'a [i16],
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
    nbt.push(0);
    nbt.push(0);
    nbt.push(0);

    // End stub
    nbt_tag_header(&mut nbt, 10, "minecraft:the_end");
    nbt_string(&mut nbt, "type", "minecraft:the_end");
    nbt_tag_header(&mut nbt, 10, "generator");
    nbt_string(&mut nbt, "type", "minecraft:noise");
    nbt_string(&mut nbt, "settings", "minecraft:end");
    nbt_tag_header(&mut nbt, 10, "biome_source");
    nbt_string(&mut nbt, "type", "minecraft:the_end");
    nbt.push(0);
    nbt.push(0);
    nbt.push(0);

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

    // Precompute chunk surface max Y, motion-blocking-no-leaves Y, ocean floor Y, and dominant biome
    let mut hm_surface = [0i32; 256];
    let mut hm_no_leaves = [0i32; 256];
    let mut hm_floor = [0i32; 256];
    let mut max_chunk_y = -64i32;
    let mut lc_counts = [0u16; 7];
    let mut elev_sum = 0.0f32;
    for lz in 0..16 {
        let wz = cz * 16 + lz;
        for lx in 0..16 {
            let wx = cx * 16 + lx;
            let idx = wz * size + wx;
            let has_bldg = grid.surface_kind[idx] == 2 || grid.bldg_owner[idx] != 0;
            let mut top_solid = if has_bldg {
                let bldg_top =
                    grid.bldg_roof_y[idx] + if grid.is_building_wall(wx, wz) { 1 } else { 0 };
                grid.heights[idx].max(bldg_top)
            } else {
                grid.heights[idx]
            };
            let bridge_top = if grid.bridge_y[idx] > 0 {
                let by = i32::from(grid.bridge_y[idx])
                    + if (grid.bridge_flags[idx] & 1) != 0 {
                        1
                    } else {
                        0
                    };
                top_solid = top_solid.max(by);
                Some(by)
            } else {
                None
            };
            if grid.lamp_grid[idx] != 0 {
                top_solid = top_solid.max(grid.heights[idx] + 3);
            }
            if grid.tree_trunk_h[idx] > 0 {
                top_solid = top_solid.max(grid.heights[idx] + i32::from(grid.tree_trunk_h[idx]));
            }
            let mut top_all = top_solid;
            if grid.tree_leaf_base[idx] > 0 {
                top_all = top_all.max(i32::from(grid.tree_leaf_base[idx]) + 2);
            }

            let floor_y = if grid.surface_kind[idx] == 3 && grid.bldg_owner[idx] == 0 {
                bridge_top.unwrap_or_else(|| (grid.heights[idx] - 1).max(-64))
            } else {
                top_solid
            };
            hm_surface[lz * 16 + lx] = (top_all + 1) - (-64);
            hm_no_leaves[lz * 16 + lx] = (top_solid + 1) - (-64);
            hm_floor[lz * 16 + lx] = (floor_y + 1) - (-64);
            max_chunk_y = max_chunk_y.max(top_all);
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
    let packed_no_leaves = pack_heightmap_9bit(&hm_no_leaves);
    let packed_floor = pack_heightmap_9bit(&hm_floor);
    nbt_tag_header(&mut nbt, 10, "Heightmaps");
    for (hm_name, data) in [
        ("WORLD_SURFACE", &packed_surface),
        ("MOTION_BLOCKING", &packed_surface),
        ("MOTION_BLOCKING_NO_LEAVES", &packed_no_leaves),
        ("OCEAN_FLOOR", &packed_floor),
    ] {
        nbt_tag_header(&mut nbt, 12, hm_name);
        nbt.extend_from_slice(&(data.len() as i32).to_be_bytes());
        for &v in data {
            nbt.extend_from_slice(&v.to_be_bytes());
        }
    }
    nbt.push(0); // end Heightmaps

    // sections: 24 vertical sections (-4..19 => Y = -64..319)
    nbt_tag_header(&mut nbt, 9, "sections");
    nbt.push(10); // element type: TAG_Compound
    nbt.extend_from_slice(&SECTION_COUNT.to_be_bytes());

    let palette: [(&str, Option<(&str, &str)>); 16] = [
        ("minecraft:air", None),                                // 0
        ("minecraft:bedrock", None),                            // 1
        ("minecraft:stone", None),                              // 2
        ("minecraft:dirt", None),                               // 3
        ("minecraft:grass_block", Some(("snowy", "false"))),    // 4
        ("minecraft:black_concrete", None),                     // 5
        ("minecraft:bricks", None),                             // 6
        ("minecraft:water", None),                              // 7
        ("minecraft:smooth_stone", None),                       // 8
        ("minecraft:white_concrete", None),                     // 9
        ("minecraft:glass", None),                              // 10
        ("minecraft:gray_concrete", None),                      // 11
        ("minecraft:stone_bricks", None),                       // 12
        ("minecraft:oak_log", None),                            // 13
        ("minecraft:oak_leaves", Some(("persistent", "true"))), // 14
        ("minecraft:glowstone", None),                          // 15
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

        if y_base > max_chunk_y {
            nbt_tag_header(&mut nbt, 9, "palette");
            nbt.push(10);
            nbt.extend_from_slice(&(1i32).to_be_bytes());
            nbt_string(&mut nbt, "Name", "minecraft:air");
            nbt.push(0);
            nbt.push(0);
            nbt.push(0);
            continue;
        }

        nbt_tag_header(&mut nbt, 9, "palette");
        nbt.push(10);
        nbt.extend_from_slice(&(palette.len() as i32).to_be_bytes());
        for (block_name, prop) in palette {
            nbt_string(&mut nbt, "Name", block_name);
            if let Some((pk, pv)) = prop {
                nbt_tag_header(&mut nbt, 10, "Properties");
                nbt_string(&mut nbt, pk, pv);
                nbt.push(0);
            }
            nbt.push(0);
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
                    let b_y = i32::from(grid.bridge_y[cell]);
                    let b_fl = grid.bridge_flags[cell];
                    let t_y = i32::from(grid.tunnel_y[cell]);
                    let t_fl = grid.tunnel_flags[cell];

                    let mut block_id: u64 = if wy == -64 {
                        BLK_BEDROCK
                    } else if wy < surf_h - 2 {
                        BLK_STONE
                    } else if wy < surf_h {
                        BLK_DIRT
                    } else if wy == surf_h {
                        match kind {
                            1 => BLK_ASPHALT,
                            4 => BLK_WHITE_CONCRETE,
                            5 => BLK_SMOOTH_STONE,
                            2 => u64::from(grid.bldg_mat_id[cell]),
                            3 => BLK_WATER,
                            _ => BLK_GRASS,
                        }
                    } else if kind == 2 || grid.bldg_owner[cell] != 0 {
                        let base_y = grid.bldg_base_y[cell];
                        let roof_y = grid.bldg_roof_y[cell];
                        let wall_id = u64::from(grid.bldg_mat_id[cell]);
                        let is_elevated = kind != 2 && base_y > surf_h;
                        if is_elevated && wy < base_y {
                            BLK_AIR // Keep open space/roads clear under elevated building:parts!
                        } else if (!is_elevated && wy <= base_y) || wy == base_y || wy == roof_y {
                            wall_id
                        } else if wy == roof_y + 1 && grid.is_building_wall(wx, wz) {
                            BLK_STONE_BRICKS // Architectural roof parapet trim
                        } else if wy > base_y && wy < roof_y {
                            if grid.is_building_wall(wx, wz) {
                                if grid.bldg_door[cell] != 0
                                    && (wy == base_y + 1 || wy == base_y + 2)
                                {
                                    BLK_AIR // Ground-level entrance doorway
                                } else if (wy - base_y) % 4 == 2 {
                                    BLK_GLASS
                                } else {
                                    wall_id
                                }
                            } else {
                                BLK_AIR
                            }
                        } else {
                            BLK_AIR
                        }
                    } else {
                        BLK_AIR
                    };

                    // Carve underground tunnels with open-cut portal ramps (bit 8), stone-brick lining, and ceiling lamps
                    if t_y != 0 && wy > -64 {
                        let is_open_portal = (t_fl & 8) != 0;
                        let ceiling_limit = if is_open_portal {
                            surf_h.max(t_y + 4)
                        } else {
                            t_y + 4
                        };
                        if wy >= t_y && wy <= ceiling_limit {
                            if (t_fl & 1) != 0 {
                                if wy == t_y {
                                    block_id = BLK_ASPHALT;
                                } else if !is_open_portal && wy == t_y + 4 {
                                    block_id = if (t_fl & 4) != 0 {
                                        BLK_GLOWSTONE
                                    } else {
                                        BLK_STONE_BRICKS
                                    };
                                } else {
                                    block_id = BLK_AIR;
                                }
                            } else if !is_open_portal && (t_fl & 2) != 0 && wy <= t_y + 4 {
                                block_id = BLK_STONE_BRICKS;
                            }
                        }
                    }

                    // Elevated bridges: deck, side parapets, and support piers
                    if b_y > 0 {
                        if wy == b_y {
                            block_id = if (b_fl & 1) != 0 {
                                BLK_GRAY_CONCRETE
                            } else {
                                BLK_ASPHALT
                            };
                        } else if (wy == b_y + 1 && (b_fl & 1) != 0)
                            || (wy < b_y && wy >= surf_h && (b_fl & 2) != 0)
                        {
                            block_id = BLK_STONE_BRICKS;
                        }
                    }

                    // Roadside glowstone streetlamps (2-block stone-brick post + glowstone top), never piercing elevated slabs
                    if grid.lamp_grid[cell] != 0
                        && wy > surf_h
                        && wy <= surf_h + 3
                        && (grid.bldg_owner[cell] == 0 || wy < grid.bldg_base_y[cell])
                    {
                        block_id = if wy == surf_h + 3 {
                            BLK_GLOWSTONE
                        } else {
                            BLK_STONE_BRICKS
                        };
                    }

                    // Forest oak trees (trunks + persistent leaf canopies)
                    let th = i32::from(grid.tree_trunk_h[cell]);
                    if th > 0 && wy > surf_h && wy <= surf_h + th {
                        block_id = BLK_OAK_LOG;
                    } else {
                        let lb = i32::from(grid.tree_leaf_base[cell]);
                        if lb > 0 && wy >= lb && wy <= lb + 2 && block_id == BLK_AIR {
                            block_id = BLK_OAK_LEAVES;
                        }
                    }

                    let idx = (ly as usize) * 256 + lz * 16 + lx;
                    let long_idx = idx / 16;
                    let bit_off = (idx % 16) * 4;
                    longs[long_idx] |= (block_id << bit_off) as i64;
                }
            }
        }

        nbt_tag_header(&mut nbt, 12, "data");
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
