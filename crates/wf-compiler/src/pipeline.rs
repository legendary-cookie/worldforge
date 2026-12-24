use crate::buildings::{clear_and_align_buildings, synthesize_sparse_buildings};
use crate::junctions::cluster_junctions;
use crate::scale::apply_scale_and_prune;
use crate::smoothing::{carve_roadbeds_into_dem, simplify_roads_rdp, smooth_and_clamp_roads};
use anyhow::Result;
use rayon::prelude::*;
use sha2::{Digest, Sha256};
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

const REQUIRED_TILE_FILES: &[&str] = &[
    "elevation.tif",
    "landcover.tif",
    "canopy.tif",
    "environment.tif",
    "roads.parquet",
    "buildings.parquet",
    "junctions.parquet",
    "rails.parquet",
    "water.parquet",
    "economy_admin.parquet",
];

fn has_complete_tile_inventory(tile_dir: &Path) -> bool {
    REQUIRED_TILE_FILES
        .iter()
        .all(|name| tile_dir.join(name).is_file())
}

fn hash_str(h: &mut Sha256, s: &str) {
    h.update((s.len() as u64).to_le_bytes());
    h.update(s.as_bytes());
}

fn compute_tile_input_hash(manifest: &WorldManifest, input: &TileInput) -> String {
    let mut hasher = Sha256::new();
    hash_str(&mut hasher, "wf-compiler-v0.3.1");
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
        hasher.update((r.points_xyz.len() as u64).to_le_bytes());
        for pt in &r.points_xyz {
            for c in pt {
                hasher.update(c.to_le_bytes());
            }
        }
    }

    // Full buildings payload (all attributes + every footprint vertex)
    hasher.update((input.vectors.buildings.len() as u64).to_le_bytes());
    for b in &input.vectors.buildings {
        hasher.update(b.id.to_le_bytes());
        hasher.update(b.height_m.to_le_bytes());
        hasher.update(b.ground_y.to_le_bytes());
        hasher.update(b.floors.to_le_bytes());
        hash_str(&mut hasher, &b.roof_shape);
        hash_str(&mut hasher, &b.roof_color);
        hash_str(&mut hasher, &b.material);
        hash_str(&mut hasher, &b.use_kind);
        hasher.update([u8::from(b.landmark)]);
        hasher.update((b.footprint_xy.len() as u64).to_le_bytes());
        for pt in &b.footprint_xy {
            hasher.update(pt[0].to_le_bytes());
            hasher.update(pt[1].to_le_bytes());
        }
    }

    // Full rails payload
    hasher.update((input.vectors.rails.len() as u64).to_le_bytes());
    for rail in &input.vectors.rails {
        hasher.update(rail.id.to_le_bytes());
        hasher.update([u8::from(rail.electrified), rail.z_layer as u8]);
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

pub fn compile_tiles_parallel(
    ir_root: &Path,
    manifest: &WorldManifest,
    inputs: Vec<TileInput>,
) -> Result<CompileSummary> {
    let tiles_root = ir_root.join("tiles");
    std::fs::create_dir_all(&tiles_root)?;
    let compiled = AtomicUsize::new(0);
    let skipped = AtomicUsize::new(0);

    inputs
        .into_par_iter()
        .try_for_each(|mut input| -> Result<()> {
            let tile_dir = tiles_root.join(&input.tile_id);
            let hash_path = tile_dir.join(".tile_hash");
            let input_hash = compute_tile_input_hash(manifest, &input);
            if has_complete_tile_inventory(&tile_dir)
                && std::fs::read_to_string(&hash_path).ok().as_deref() == Some(input_hash.as_str())
            {
                skipped.fetch_add(1, Ordering::Relaxed);
                return Ok(());
            }

            apply_scale_and_prune(&mut input.vectors, manifest.scale);
            let rdp_eps = match manifest.scale {
                wf_ir::schema::ScaleMode::OneToOne => 1.5,
                wf_ir::schema::ScaleMode::OneToFive => 4.0,
                wf_ir::schema::ScaleMode::OneToTen => 8.0,
                wf_ir::schema::ScaleMode::OneToNineteen => 14.0,
            };
            simplify_roads_rdp(&mut input.vectors.roads, rdp_eps);
            smooth_and_clamp_roads(&mut input.vectors.roads, 0.08);
            carve_roadbeds_into_dem(
                &mut input.rasters,
                &input.vectors.roads,
                manifest.tile_size_m,
            );
            input.vectors.junctions = cluster_junctions(&input.vectors.roads, 18.0);
            synthesize_sparse_buildings(
                &input.vectors.roads,
                &mut input.vectors.buildings,
                &input.rasters.landcover,
                input.rasters.width,
                input.rasters.height,
                manifest.tile_size_m,
            );
            clear_and_align_buildings(&input.vectors.roads, &mut input.vectors.buildings, 2.0);
            if !input.rasters.elevation_m.is_empty()
                && input.rasters.width > 0
                && input.rasters.height > 0
            {
                let w = input.rasters.width;
                let h = input.rasters.height;
                for b in &mut input.vectors.buildings {
                    if b.footprint_xy.is_empty() {
                        continue;
                    }
                    let cx = b.footprint_xy.iter().map(|p| p[0]).sum::<f64>()
                        / (b.footprint_xy.len() as f64);
                    let cz = b.footprint_xy.iter().map(|p| p[1]).sum::<f64>()
                        / (b.footprint_xy.len() as f64);
                    let px = ((cx / manifest.tile_size_m) * f64::from(w - 1))
                        .clamp(0.0, f64::from(w - 1)) as usize;
                    let py = ((cz / manifest.tile_size_m) * f64::from(h - 1))
                        .clamp(0.0, f64::from(h - 1)) as usize;
                    b.ground_y = input.rasters.elevation_m[py * (w as usize) + px];
                }
            }

            // Stage tile outputs in a temporary directory and publish only after complete validation
            let stage_dir = tiles_root.join(format!("{}.tmp", input.tile_id));
            if stage_dir.exists() {
                let _ = std::fs::remove_dir_all(&stage_dir);
            }
            write_tile_rasters(&stage_dir, &input.rasters)?;
            write_tile_vectors(&stage_dir, &input.vectors)?;
            std::fs::write(stage_dir.join(".tile_hash"), &input_hash)?;

            if tile_dir.exists() {
                std::fs::remove_dir_all(&tile_dir)?;
            }
            std::fs::rename(&stage_dir, &tile_dir)?;
            compiled.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })?;

    // Publish manifest only after every tile compiled cleanly
    write_manifest(ir_root, manifest)?;

    Ok(CompileSummary {
        compiled_count: compiled.load(Ordering::Relaxed),
        skipped_count: skipped.load(Ordering::Relaxed),
    })
}
