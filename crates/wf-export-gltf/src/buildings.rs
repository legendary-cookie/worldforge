use earcutr::earcut;
use wf_ir::schema::{BuildingFeature, TileRasters};

fn sample_ground(rasters: &TileRasters, tile_size_m: f64, x: f64, z: f64) -> f32 {
    if rasters.elevation_m.is_empty() || rasters.width == 0 || rasters.height == 0 {
        return 0.0;
    }
    let px = ((x / tile_size_m) * f64::from(rasters.width - 1))
        .clamp(0.0, f64::from(rasters.width - 1)) as usize;
    let pz = ((z / tile_size_m) * f64::from(rasters.height - 1))
        .clamp(0.0, f64::from(rasters.height - 1)) as usize;
    rasters.elevation_m[pz * (rasters.width as usize) + px]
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
