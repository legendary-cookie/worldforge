use earcutr::earcut;
use wf_ir::schema::{BuildingFeature, TileRasters};

fn sample_ground(rasters: &TileRasters, tile_size_m: f64, x: f64, z: f64) -> f32 {
    let w = rasters.width as usize;
    let h = rasters.height as usize;
    if rasters.elevation_m.is_empty() || w == 0 || h == 0 || tile_size_m <= 0.0 {
        return 0.0;
    }
    let fx = ((x / tile_size_m) * (w.saturating_sub(1) as f64)).clamp(0.0, (w - 1) as f64);
    let fz = ((z / tile_size_m) * (h.saturating_sub(1) as f64)).clamp(0.0, (h - 1) as f64);
    let x0 = fx.floor() as usize;
    let z0 = fz.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let z1 = (z0 + 1).min(h - 1);
    let tx = (fx - x0 as f64) as f32;
    let tz = (fz - z0 as f64) as f32;
    let e00 = rasters.elevation_m[z0 * w + x0];
    let e10 = rasters.elevation_m[z0 * w + x1];
    let e01 = rasters.elevation_m[z1 * w + x0];
    let e11 = rasters.elevation_m[z1 * w + x1];
    let top = e00 + (e10 - e00) * tx;
    let bot = e01 + (e11 - e01) * tx;
    top + (bot - top) * tz
}

pub fn build_building_meshes(
    buildings: &[BuildingFeature],
    rasters: &TileRasters,
    tile_size_m: f64,
) -> (Vec<[f32; 3]>, Vec<u32>) {
    let mut positions = Vec::new();
    let mut indices = Vec::new();

    for b in buildings {
        if b.footprint_xy.len() < 3 {
            continue;
        }
        let cx = b.footprint_xy.iter().map(|p| p[0]).sum::<f64>() / b.footprint_xy.len() as f64;
        let cz = b.footprint_xy.iter().map(|p| p[1]).sum::<f64>() / b.footprint_xy.len() as f64;
        let ground_y = sample_ground(rasters, tile_size_m, cx, cz);
        let roof_y = ground_y + b.height_m.max(3.0);

        // Extrude walls
        let n = b.footprint_xy.len();
        for i in 0..n {
            let p0 = b.footprint_xy[i];
            let p1 = b.footprint_xy[(i + 1) % n];
            let base = positions.len() as u32;
            positions.push([p0[0] as f32, ground_y, p0[1] as f32]);
            positions.push([p1[0] as f32, ground_y, p1[1] as f32]);
            positions.push([p1[0] as f32, roof_y, p1[1] as f32]);
            positions.push([p0[0] as f32, roof_y, p0[1] as f32]);
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }

        // Triangulate roof
        let mut flat = Vec::with_capacity(n * 2);
        for pt in &b.footprint_xy {
            flat.push(pt[0]);
            flat.push(pt[1]);
        }
        if let Ok(roof_tris) = earcut(&flat, &[], 2) {
            let roof_base = positions.len() as u32;
            for pt in &b.footprint_xy {
                positions.push([pt[0] as f32, roof_y, pt[1] as f32]);
            }
            for idx in roof_tris {
                indices.push(roof_base + idx as u32);
            }
        }
    }

    (positions, indices)
}
