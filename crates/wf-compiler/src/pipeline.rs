use crate::buildings::{clear_and_align_buildings, synthesize_sparse_buildings_with_seed};
use crate::junctions::cluster_junctions;
use crate::scale::apply_scale_and_prune;

/// Crash-safety marker written in `ir/v1/` before moving live tiles during publication and
/// cleared ONLY once `manifest.json` is atomically published (or full rollback succeeds).
pub const PUBLISH_IN_PROGRESS_MARKER: &str = ".publish_in_progress";
use crate::smoothing::{
    carve_roadbeds_into_dem, resample_roads_from_dem, sample_elevation_bilinear,
    simplify_roads_rdp, smooth_and_clamp_roads, smooth_terrain_dem,
};
use anyhow::{Context, Result};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use wf_ir::io::{TILE_OUTPUT_FILES, write_manifest, write_tile_rasters, write_tile_vectors};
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
    pub total_roads: usize,
    pub total_buildings: usize,
}

fn has_complete_tile_inventory(tile_dir: &Path) -> bool {
    TILE_OUTPUT_FILES
        .iter()
        .all(|name| tile_dir.join(name).is_file())
        && tile_dir.join(".tile_hash").is_file()
}

fn hash_str(h: &mut Sha256, s: &str) {
    h.update((s.len() as u64).to_le_bytes());
    h.update(s.as_bytes());
}

pub(crate) fn compute_tile_input_hash(manifest: &WorldManifest, input: &TileInput) -> String {
    let mut hasher = Sha256::new();
    hash_str(&mut hasher, "wf-compiler-v0.12.0");
    hash_str(&mut hasher, &manifest.schema_version);
    hash_str(&mut hasher, &format!("{:?}", manifest.scale));
    hash_str(&mut hasher, &format!("{:?}", manifest.preset));
    hasher.update(manifest.origin_lat.to_le_bytes());
    hasher.update(manifest.origin_lon.to_le_bytes());
    hasher.update(manifest.tile_size_m.to_le_bytes());
    hash_str(&mut hasher, &input.tile_id);

    // Full raster payload
    hasher.update(input.rasters.width.to_le_bytes());
    hasher.update(input.rasters.height.to_le_bytes());
    hasher.update((input.rasters.elevation_m.len() as u64).to_le_bytes());
    for &e in &input.rasters.elevation_m {
        hasher.update(e.to_le_bytes());
    }
    hasher.update((input.rasters.landcover.len() as u64).to_le_bytes());
    hasher.update(&input.rasters.landcover);
    hasher.update((input.rasters.canopy_m.len() as u64).to_le_bytes());
    hasher.update(&input.rasters.canopy_m);
    hasher.update((input.rasters.environment_rgba.len() as u64).to_le_bytes());
    hasher.update(&input.rasters.environment_rgba);

    // Full roads payload (all attributes + every vertex)
    hasher.update((input.vectors.roads.len() as u64).to_le_bytes());
    for r in &input.vectors.roads {
        hasher.update(r.id.to_le_bytes());
        hash_str(&mut hasher, &r.class);
        hasher.update([r.lanes, r.z_layer as u8, u8::from(r.oneway)]);
        hasher.update(r.width_m.to_le_bytes());
        hash_str(&mut hasher, &r.surface);
        hasher.update(r.speed_kph.to_le_bytes());
        hash_str(&mut hasher, &r.name);
        hash_str(&mut hasher, &r.route_ref);
        hash_str(&mut hasher, &r.bridge_structure);
        hash_str(&mut hasher, &r.destination);
        hash_str(&mut hasher, &r.turn_lanes);
        hasher.update((r.points_xyz.len() as u64).to_le_bytes());
        for pt in &r.points_xyz {
            for c in pt {
                hasher.update(c.to_le_bytes());
            }
        }
    }

    // Full junctions payload
    hasher.update((input.vectors.junctions.len() as u64).to_le_bytes());
    for j in &input.vectors.junctions {
        hasher.update(j.id.to_le_bytes());
        hash_str(&mut hasher, &format!("{:?}", j.kind));
        hasher.update(j.x.to_le_bytes());
        hasher.update(j.y.to_le_bytes());
        hasher.update(j.z.to_le_bytes());
        hasher.update((j.edge_angles_rad.len() as u64).to_le_bytes());
        for a in &j.edge_angles_rad {
            hasher.update(a.to_le_bytes());
        }
    }

    // Full buildings payload (all attributes + every footprint vertex)
    hasher.update((input.vectors.buildings.len() as u64).to_le_bytes());
    for b in &input.vectors.buildings {
        hasher.update(b.id.to_le_bytes());
        hasher.update(b.height_m.to_le_bytes());
        hasher.update(b.min_height_m.to_le_bytes());
        hasher.update(b.ground_y.to_le_bytes());
        hasher.update(b.floors.to_le_bytes());
        hash_str(&mut hasher, &b.roof_shape);
        hash_str(&mut hasher, &b.roof_color);
        hash_str(&mut hasher, &b.material);
        hash_str(&mut hasher, &b.use_kind);
        hash_str(&mut hasher, &b.name);
        hash_str(&mut hasher, &b.address);
        hasher.update([u8::from(b.landmark)]);
        hasher.update((b.footprint_xy.len() as u64).to_le_bytes());
        for pt in &b.footprint_xy {
            hasher.update(pt[0].to_le_bytes());
            hasher.update(pt[1].to_le_bytes());
        }
    }

    // Full props payload (including v0.7.0 subkind, z_layer, and polygon/polyline geometry)
    hasher.update((input.vectors.props.len() as u64).to_le_bytes());
    for p in &input.vectors.props {
        hasher.update(p.id.to_le_bytes());
        hash_str(&mut hasher, &p.kind);
        hash_str(&mut hasher, &p.subkind);
        hasher.update([p.z_layer as u8]);
        hasher.update(p.x.to_le_bytes());
        hasher.update(p.y.to_le_bytes());
        hasher.update(p.z.to_le_bytes());
        hasher.update(p.heading_rad.to_le_bytes());
        hasher.update((p.points_xy.len() as u64).to_le_bytes());
        for pt in &p.points_xy {
            hasher.update(pt[0].to_le_bytes());
            hasher.update(pt[1].to_le_bytes());
        }
    }

    // Full rails payload
    hasher.update((input.vectors.rails.len() as u64).to_le_bytes());
    for rail in &input.vectors.rails {
        hasher.update(rail.id.to_le_bytes());
        hasher.update([
            u8::from(rail.electrified),
            rail.z_layer as u8,
            u8::from(rail.is_tram),
        ]);
        hasher.update((rail.points_xyz.len() as u64).to_le_bytes());
        for pt in &rail.points_xyz {
            for c in pt {
                hasher.update(c.to_le_bytes());
            }
        }
    }

    // Full water payload
    hasher.update((input.vectors.water.len() as u64).to_le_bytes());
    for w in &input.vectors.water {
        hasher.update(w.id.to_le_bytes());
        hasher.update([u8::from(w.is_polygon)]);
        hasher.update(w.width_m.to_le_bytes());
        hasher.update((w.points_xy.len() as u64).to_le_bytes());
        for pt in &w.points_xy {
            hasher.update(pt[0].to_le_bytes());
            hasher.update(pt[1].to_le_bytes());
        }
    }

    // Full economy_admin payload
    hasher.update((input.vectors.economy_admin.len() as u64).to_le_bytes());
    for ea in &input.vectors.economy_admin {
        hasher.update(ea.id.to_le_bytes());
        hash_str(&mut hasher, &ea.kind);
        hash_str(&mut hasher, &ea.name);
        hash_str(&mut hasher, &ea.country_code);
        hash_str(&mut hasher, &ea.driving_side);
        hasher.update(ea.x.to_le_bytes());
        hasher.update(ea.y.to_le_bytes());
    }

    hex::encode(hasher.finalize())
}

fn parse_tile_coords(tile_id: &str) -> Option<(i32, i32)> {
    wf_ir::projection::parse_tile_id(tile_id)
}

fn check_cancelled(cancel: Option<&AtomicBool>, batch_stage: &Path) -> Result<()> {
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        let _ = std::fs::remove_dir_all(batch_stage);
        anyhow::bail!("Build cancelled by user");
    }
    Ok(())
}

pub fn compile_tiles_parallel(
    ir_root: &Path,
    manifest: &WorldManifest,
    inputs: Vec<TileInput>,
) -> Result<CompileSummary> {
    compile_tiles_parallel_cancellable(ir_root, manifest, inputs, None)
}

pub fn compile_tiles_parallel_cancellable(
    ir_root: &Path,
    manifest: &WorldManifest,
    inputs: Vec<TileInput>,
    cancel: Option<&AtomicBool>,
) -> Result<CompileSummary> {
    let tiles_root = ir_root.join("tiles");
    std::fs::create_dir_all(&tiles_root)?;
    let publish_marker = ir_root.join(PUBLISH_IN_PROGRESS_MARKER);
    let had_interrupted_publish = publish_marker.exists();

    let mut rand_bytes = [0u8; 8];
    let _ = getrandom::fill(&mut rand_bytes);
    let nonce = hex::encode(rand_bytes);
    let batch_stage = ir_root.join(format!(".staging_batch_{nonce}"));
    std::fs::create_dir_all(&batch_stage)?;

    // Precompute input hashes for all tiles so we can determine which tiles (and neighbors) need recompiling
    let pre_hashes: Vec<String> = inputs
        .iter()
        .map(|i| compute_tile_input_hash(manifest, i))
        .collect();

    // If a tile is dirty, also mark its adjacent neighbors dirty so post-carve border sync never reopens seams
    let mut dirty = vec![false; inputs.len()];
    let mut coord_to_idx: HashMap<(i32, i32), usize> = HashMap::new();
    for (idx, inp) in inputs.iter().enumerate() {
        if let Some(xy) = parse_tile_coords(&inp.tile_id) {
            coord_to_idx.insert(xy, idx);
        }
        let tile_dir = tiles_root.join(&inp.tile_id);
        let hash_path = tile_dir.join(".tile_hash");
        // If a prior publication was interrupted (`.publish_in_progress` exists), force every tile
        // dirty so recovery replaces all tiles cleanly before clearing the marker (Pass-6 P1-02).
        if had_interrupted_publish
            || !(has_complete_tile_inventory(&tile_dir)
                && std::fs::read_to_string(&hash_path).ok().as_deref()
                    == Some(pre_hashes[idx].as_str()))
        {
            dirty[idx] = true;
        }
    }
    let initial_dirty = dirty.clone();
    for (idx, inp) in inputs.iter().enumerate() {
        if !initial_dirty[idx] {
            continue;
        }
        if let Some((tx, ty)) = parse_tile_coords(&inp.tile_id) {
            for nb in [(tx + 1, ty), (tx - 1, ty), (tx, ty + 1), (tx, ty - 1)] {
                if let Some(&nb_idx) = coord_to_idx.get(&nb) {
                    dirty[nb_idx] = true;
                }
            }
        }
    }

    let compiled = AtomicUsize::new(0);
    let skipped = AtomicUsize::new(0);
    let total_roads = AtomicUsize::new(0);
    let total_buildings = AtomicUsize::new(0);
    let staged_ids: Mutex<Vec<String>> = Mutex::new(Vec::new());

    let mut dirty_tiles: Vec<(TileInput, String)> = Vec::new();
    for (idx, inp) in inputs.into_iter().enumerate() {
        if !dirty[idx] {
            skipped.fetch_add(1, Ordering::Relaxed);
            if let Ok(cached_vecs) = wf_ir::io::read_tile_vectors(&tiles_root.join(&inp.tile_id)) {
                total_roads.fetch_add(cached_vecs.roads.len(), Ordering::Relaxed);
                total_buildings.fetch_add(cached_vecs.buildings.len(), Ordering::Relaxed);
            }
        } else {
            dirty_tiles.push((inp, pre_hashes[idx].clone()));
        }
    }

    check_cancelled(cancel, &batch_stage)?;

    // Step 1: Smooth DEM, resample/RDP/grade roads, and carve roadbeds BEFORE border sync
    dirty_tiles.par_iter_mut().for_each(|(input, _)| {
        apply_scale_and_prune(&mut input.vectors, manifest.scale);
        let v_div = manifest.scale.vertical_divisor();
        if v_div > 1.0 {
            let v_div_f32 = v_div as f32;
            for e in &mut input.rasters.elevation_m {
                *e /= v_div_f32;
            }
            for r in &mut input.vectors.roads {
                for pt in &mut r.points_xyz {
                    pt[1] /= v_div;
                }
            }
            for rail in &mut input.vectors.rails {
                for pt in &mut rail.points_xyz {
                    pt[1] /= v_div;
                }
            }
            for prop in &mut input.vectors.props {
                prop.y /= v_div;
            }
        }

        smooth_terrain_dem(&mut input.rasters, manifest.tile_size_m, 0.65);
        resample_roads_from_dem(
            &mut input.vectors.roads,
            &input.rasters,
            manifest.tile_size_m,
        );

        let rdp_eps = match manifest.scale {
            wf_ir::schema::ScaleMode::OneToOne => 1.5,
            wf_ir::schema::ScaleMode::OneToFive => 4.0,
            wf_ir::schema::ScaleMode::OneToTen => 8.0,
            wf_ir::schema::ScaleMode::OneToNineteen => 14.0,
            wf_ir::schema::ScaleMode::OneToFifty => 24.0,
            wf_ir::schema::ScaleMode::OneToOneHundred => 36.0,
            wf_ir::schema::ScaleMode::OneToTwoHundredFifty => 52.0,
        };
        simplify_roads_rdp(&mut input.vectors.roads, rdp_eps);
        smooth_and_clamp_roads(&mut input.vectors.roads, 0.08);
        carve_roadbeds_into_dem(
            &mut input.rasters,
            &input.vectors.roads,
            manifest.tile_size_m,
        );
    });

    // Step 2: Synchronize shared tile border edges AFTER roadbed carving so seams never reopen
    {
        let mut idx_map: HashMap<(i32, i32), usize> = HashMap::new();
        for (i, (inp, _)) in dirty_tiles.iter().enumerate() {
            if let Some(xy) = parse_tile_coords(&inp.tile_id) {
                idx_map.insert(xy, i);
            }
        }
        let keys: Vec<(i32, i32)> = idx_map.keys().copied().collect();
        for (tx, ty) in keys {
            let idx_a = idx_map[&(tx, ty)];
            if let Some(&idx_b) = idx_map.get(&(tx + 1, ty))
                && idx_a != idx_b
            {
                let wa = dirty_tiles[idx_a].0.rasters.width as usize;
                let ha = dirty_tiles[idx_a].0.rasters.height as usize;
                let wb = dirty_tiles[idx_b].0.rasters.width as usize;
                let hb = dirty_tiles[idx_b].0.rasters.height as usize;
                if wa >= 2 && wb >= 2 && ha == hb {
                    for r in 0..ha {
                        let ea = dirty_tiles[idx_a].0.rasters.elevation_m[r * wa + (wa - 1)];
                        let eb = dirty_tiles[idx_b].0.rasters.elevation_m[r * wb];
                        let avg = 0.5 * (ea + eb);
                        dirty_tiles[idx_a].0.rasters.elevation_m[r * wa + (wa - 1)] = avg;
                        dirty_tiles[idx_b].0.rasters.elevation_m[r * wb] = avg;
                    }
                }
            }
            if let Some(&idx_b) = idx_map.get(&(tx, ty + 1))
                && idx_a != idx_b
            {
                let wa = dirty_tiles[idx_a].0.rasters.width as usize;
                let wb = dirty_tiles[idx_b].0.rasters.width as usize;
                let hb = dirty_tiles[idx_b].0.rasters.height as usize;
                if hb >= 2 && wa == wb {
                    for c in 0..wa {
                        let ea = dirty_tiles[idx_a].0.rasters.elevation_m[c];
                        let eb = dirty_tiles[idx_b].0.rasters.elevation_m[(hb - 1) * wb + c];
                        let avg = 0.5 * (ea + eb);
                        dirty_tiles[idx_a].0.rasters.elevation_m[c] = avg;
                        dirty_tiles[idx_b].0.rasters.elevation_m[(hb - 1) * wb + c] = avg;
                    }
                }
            }
        }
    }

    check_cancelled(cancel, &batch_stage)?;

    // Step 3: Finish junctions, building synthesis/clearance, ground_y (from final synced DEM) & stage writes
    let compile_res: Result<()> =
        dirty_tiles
            .into_par_iter()
            .try_for_each(|(mut input, input_hash)| -> Result<()> {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    anyhow::bail!("Build cancelled by user");
                }
                input.vectors.junctions = cluster_junctions(&input.vectors.roads, 18.0);
                let tile_seed = parse_tile_coords(&input.tile_id)
                    .map(|(tx, ty)| {
                        ((tx.wrapping_add(32_768) as u64) << 16)
                            | (ty.wrapping_add(32_768) as u64 & 0xFFFF)
                    })
                    .unwrap_or(0);
                synthesize_sparse_buildings_with_seed(
                    &input.vectors.roads,
                    &mut input.vectors.buildings,
                    &input.rasters.landcover,
                    input.rasters.width,
                    input.rasters.height,
                    manifest.tile_size_m,
                    tile_seed,
                );
                clear_and_align_buildings(&input.vectors.roads, &mut input.vectors.buildings, 2.0);
                if !input.rasters.elevation_m.is_empty()
                    && input.rasters.width > 0
                    && input.rasters.height > 0
                {
                    for b in &mut input.vectors.buildings {
                        if b.footprint_xy.is_empty() {
                            continue;
                        }
                        let cx = b.footprint_xy.iter().map(|p| p[0]).sum::<f64>()
                            / (b.footprint_xy.len() as f64);
                        let cz = b.footprint_xy.iter().map(|p| p[1]).sum::<f64>()
                            / (b.footprint_xy.len() as f64);
                        b.ground_y =
                            sample_elevation_bilinear(&input.rasters, manifest.tile_size_m, cx, cz);
                    }
                }

                let tile_stage = batch_stage.join(&input.tile_id);
                write_tile_rasters(&tile_stage, &input.rasters)?;
                write_tile_vectors(&tile_stage, &input.vectors)?;
                std::fs::write(tile_stage.join(".tile_hash"), &input_hash)?;

                if !has_complete_tile_inventory(&tile_stage) {
                    anyhow::bail!("staged tile {} failed completeness check", input.tile_id);
                }
                total_roads.fetch_add(input.vectors.roads.len(), Ordering::Relaxed);
                total_buildings.fetch_add(input.vectors.buildings.len(), Ordering::Relaxed);
                staged_ids
                    .lock()
                    .expect("staged_ids mutex poisoned")
                    .push(input.tile_id);
                compiled.fetch_add(1, Ordering::Relaxed);
                Ok(())
            });

    if let Err(err) = compile_res {
        let _ = std::fs::remove_dir_all(&batch_stage);
        return Err(err);
    }

    check_cancelled(cancel, &batch_stage)?;

    // Phase 2: Crash-safe, rollback-safe publish of all staged tiles + atomic manifest swap.
    // Persist & fsync `.publish_in_progress` BEFORE the first live swap (and never remove a
    // pre-existing interruption marker on a failed rebuild rollback — Pass-6 P1-02).
    let ids_to_publish = staged_ids.into_inner().expect("staged_ids mutex poisoned");
    let prev_batch = ir_root.join(format!(".prev_batch_{nonce}"));
    std::fs::create_dir_all(&prev_batch)?;
    if !had_interrupted_publish {
        let marker_setup: Result<()> = (|| {
            let mut marker_file = std::fs::File::create(&publish_marker)
                .with_context(|| "creating publication-in-progress marker")?;
            use std::io::Write;
            writeln!(
                marker_file,
                "nonce={nonce} gen={}",
                manifest.build_generation_id.as_deref().unwrap_or("legacy")
            )?;
            marker_file
                .sync_all()
                .with_context(|| "syncing publication-in-progress marker")?;
            Ok(())
        })();
        if let Err(err) = marker_setup {
            let _ = std::fs::remove_dir_all(&batch_stage);
            let _ = std::fs::remove_dir_all(&prev_batch);
            return Err(err);
        }
    }

    let mut backed_up: Vec<String> = Vec::new();
    let mut swapped: Vec<String> = Vec::new();
    let publish_res: Result<()> = (|| {
        for tid in &ids_to_publish {
            let live_dir = tiles_root.join(tid);
            let staged_dir = batch_stage.join(tid);
            let backup_dir = prev_batch.join(tid);
            if live_dir.exists() {
                std::fs::rename(&live_dir, &backup_dir)
                    .with_context(|| format!("backing up prior tile {tid}"))?;
                backed_up.push(tid.clone());
            }
            std::fs::rename(&staged_dir, &live_dir)
                .with_context(|| format!("publishing staged tile {tid}"))?;
            swapped.push(tid.clone());
        }
        write_manifest(ir_root, manifest)?;
        Ok(())
    })();

    if let Err(err) = publish_res {
        // P1-02: Remove any newly staged live tiles first, then restore EVERY backed-up prior tile
        // (including any tile whose backup succeeded right before staged rename failed). Preserve
        // prev_batch whenever restoration fails, and ALWAYS preserve a pre-existing interruption marker!
        let mut restore_failed = false;
        for tid in swapped.iter().rev() {
            let live_dir = tiles_root.join(tid);
            if live_dir.exists() && std::fs::remove_dir_all(&live_dir).is_err() {
                restore_failed = true;
            }
        }
        for tid in backed_up.iter().rev() {
            let live_dir = tiles_root.join(tid);
            let backup_dir = prev_batch.join(tid);
            if backup_dir.exists() {
                if live_dir.exists() && std::fs::remove_dir_all(&live_dir).is_err() {
                    restore_failed = true;
                    continue;
                }
                if std::fs::rename(&backup_dir, &live_dir).is_err() {
                    restore_failed = true;
                }
            }
        }
        let _ = std::fs::remove_dir_all(&batch_stage);
        if !restore_failed {
            let _ = std::fs::remove_dir_all(&prev_batch);
            if !had_interrupted_publish {
                let _ = std::fs::remove_file(&publish_marker);
            }
        }
        return Err(err);
    }

    let _ = std::fs::remove_dir_all(&batch_stage);
    let _ = std::fs::remove_dir_all(&prev_batch);
    if !ir_root.join("manifest.json").is_file() {
        write_manifest(ir_root, manifest)?;
    }
    std::fs::remove_file(&publish_marker)
        .with_context(|| "clearing publication-in-progress marker after atomic publish")?;

    Ok(CompileSummary {
        compiled_count: compiled.load(Ordering::Relaxed),
        skipped_count: skipped.load(Ordering::Relaxed),
        total_roads: total_roads.load(Ordering::Relaxed),
        total_buildings: total_buildings.load(Ordering::Relaxed),
    })
}
