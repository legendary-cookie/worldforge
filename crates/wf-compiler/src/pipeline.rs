use crate::buildings::{clear_and_align_buildings, synthesize_sparse_buildings};
use crate::junctions::cluster_junctions;
use crate::scale::apply_scale_and_prune;
use crate::smoothing::{carve_roadbeds_into_dem, smooth_and_clamp_roads};
use anyhow::Result;
use rayon::prelude::*;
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
            let elev_sum: f32 = input.rasters.elevation_m.iter().take(64).sum();
            let input_hash = format!(
                "v0.2.0:{:?}:{:.4}:{:.4}:{}:{}:{:.2}",
                manifest.scale,
                manifest.origin_lat,
                manifest.origin_lon,
                input.vectors.roads.len(),
                input.vectors.buildings.len(),
                elev_sum
            );
            if tile_dir.join("elevation.tif").exists()
                && tile_dir.join("roads.parquet").exists()
                && std::fs::read_to_string(&hash_path).ok().as_deref() == Some(input_hash.as_str())
            {
                skipped.fetch_add(1, Ordering::Relaxed);
                return Ok(());
            }
            apply_scale_and_prune(&mut input.vectors, manifest.scale);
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
