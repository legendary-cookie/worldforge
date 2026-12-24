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

fn compute_tile_input_hash(manifest: &WorldManifest, input: &TileInput) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"wf-compiler-v0.3.0");
    hasher.update(format!("{:?}", manifest.scale).as_bytes());
    hasher.update(manifest.origin_lat.to_le_bytes());
    hasher.update(manifest.origin_lon.to_le_bytes());
    hasher.update(manifest.tile_size_m.to_le_bytes());
    hasher.update(input.tile_id.as_bytes());
    hasher.update(input.rasters.width.to_le_bytes());
    hasher.update(input.rasters.height.to_le_bytes());
    for &e in &input.rasters.elevation_m {
        hasher.update(e.to_le_bytes());
    }
    hasher.update(&input.rasters.landcover);
    hasher.update((input.vectors.roads.len() as u64).to_le_bytes());
    for r in &input.vectors.roads {
        hasher.update(r.id.to_le_bytes());
        hasher.update(r.class.as_bytes());
        hasher.update((r.points_xyz.len() as u64).to_le_bytes());
        if let Some(first) = r.points_xyz.first() {
            for c in first {
                hasher.update(c.to_le_bytes());
            }
        }
        if let Some(last) = r.points_xyz.last() {
            for c in last {
                hasher.update(c.to_le_bytes());
            }
        }
    }
    hasher.update((input.vectors.buildings.len() as u64).to_le_bytes());
    for b in &input.vectors.buildings {
        hasher.update(b.id.to_le_bytes());
        hasher.update((b.footprint_xy.len() as u64).to_le_bytes());
        if let Some(first) = b.footprint_xy.first() {
            hasher.update(first[0].to_le_bytes());
            hasher.update(first[1].to_le_bytes());
        }
    }
    hasher.update((input.vectors.rails.len() as u64).to_le_bytes());
    hasher.update((input.vectors.water.len() as u64).to_le_bytes());
    hasher.update((input.vectors.economy_admin.len() as u64).to_le_bytes());
    hex::encode(hasher.finalize())
}

pub fn compile_tiles_parallel(
    ir_root: &Path,
    manifest: &WorldManifest,
    inputs: Vec<TileInput>,
) -> Result<CompileSummary> {
    write_manifest(ir_root, manifest)?;
    let compiled = AtomicUsize::new(0);
    let skipped = AtomicUsize::new(0);

    inputs
        .into_par_iter()
        .try_for_each(|mut input| -> Result<()> {
            let tile_dir = ir_root.join("tiles").join(&input.tile_id);
            let hash_path = tile_dir.join(".tile_hash");
            let input_hash = compute_tile_input_hash(manifest, &input);
            if tile_dir.join("elevation.tif").exists()
                && tile_dir.join("roads.parquet").exists()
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
            write_tile_rasters(&tile_dir, &input.rasters)?;
            write_tile_vectors(&tile_dir, &input.vectors)?;
            std::fs::write(&hash_path, input_hash)?;
            compiled.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })?;

    Ok(CompileSummary {
        compiled_count: compiled.load(Ordering::Relaxed),
        skipped_count: skipped.load(Ordering::Relaxed),
    })
}
