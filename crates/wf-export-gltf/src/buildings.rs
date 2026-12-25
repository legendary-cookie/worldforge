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

pub struct BuildingSubMeshes {
    pub wall_positions: Vec<[f32; 3]>,
    pub wall_uvs: Vec<[f32; 2]>,
    pub wall_indices: Vec<u32>,
    pub roof_positions: Vec<[f32; 3]>,
    pub roof_uvs: Vec<[f32; 2]>,
    pub roof_indices: Vec<u32>,
}

pub fn build_building_meshes(
    buildings: &[BuildingFeature],
    rasters: &TileRasters,
    tile_size_m: f64,
) -> (Vec<[f32; 3]>, Vec<u32>) {
    let sub = build_building_submeshes_with_uvs(buildings, rasters, tile_size_m);
    let mut positions = sub.wall_positions;
    let mut indices = sub.wall_indices;
    let base = positions.len() as u32;
    positions.extend(sub.roof_positions);
    for idx in sub.roof_indices {
        indices.push(base + idx);
    }
    (positions, indices)
}

pub fn build_building_submeshes_with_uvs(
    buildings: &[BuildingFeature],
    rasters: &TileRasters,
    tile_size_m: f64,
) -> BuildingSubMeshes {
    let mut wall_positions = Vec::new();
    let mut wall_uvs = Vec::new();
    let mut wall_indices = Vec::new();
    let mut roof_positions = Vec::new();
    let mut roof_uvs = Vec::new();
    let mut roof_indices = Vec::new();

    for b in buildings {
        if b.footprint_xy.len() < 3 {
            continue;
        }
        let mut ring = b.footprint_xy.clone();
        if ring.len() >= 2 {
            let first = ring[0];
            let last = ring[ring.len() - 1];
            if (last[0] - first[0]).hypot(last[1] - first[1]) < 1e-4 {
                ring.pop();
            }
        }
        if ring.len() < 3 {
            continue;
        }
        // Normalize ring orientation to negative 2D signed area in (x, z) so CCW-from-+Y wall quads
        // `(p0_bot, p1_bot, p1_top, p0_top)` always produce outward-facing normals `(-dz, 0, +dx)`.
        let mut area2 = 0.0f64;
        for i in 0..ring.len() {
            let a = ring[i];
            let c = ring[(i + 1) % ring.len()];
            area2 += a[0] * c[1] - c[0] * a[1];
        }
        if area2 > 0.0 {
            ring.reverse();
        }

        let cx = ring.iter().map(|p| p[0]).sum::<f64>() / ring.len() as f64;
        let cz = ring.iter().map(|p| p[1]).sum::<f64>() / ring.len() as f64;
        let ground_y = sample_ground(rasters, tile_size_m, cx, cz);
        let h = b.height_m.max(3.0);
        let min_h = b.min_height_m.clamp(0.0, (h - 1.5).max(0.0));
        let base_y = ground_y + min_h;
        let roof_y = ground_y + h;
        let wall_h = (roof_y - base_y).max(1.5);

        // Extrude walls with architectural facade UVs (1 tile = 12m wide x 12m tall = 4 floors)
        let n = ring.len();
        let v_top = wall_h / 12.0;
        for i in 0..n {
            let p0 = ring[i];
            let p1 = ring[(i + 1) % n];
            let seg_len = ((p1[0] - p0[0]).hypot(p1[1] - p0[1]) as f32).max(0.5);
            let u1 = seg_len / 12.0;
            let base = wall_positions.len() as u32;
            wall_positions.push([p0[0] as f32, base_y, p0[1] as f32]);
            wall_positions.push([p1[0] as f32, base_y, p1[1] as f32]);
            wall_positions.push([p1[0] as f32, roof_y, p1[1] as f32]);
            wall_positions.push([p0[0] as f32, roof_y, p0[1] as f32]);
            wall_uvs.push([0.0, v_top]);
            wall_uvs.push([u1, v_top]);
            wall_uvs.push([u1, 0.0]);
            wall_uvs.push([0.0, 0.0]);
            wall_indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }

        // Triangulate roof with distinct planar shingle UVs; reverse Earcut 2D winding so XZ triangles face +Y up.
        let mut flat = Vec::with_capacity(n * 2);
        for pt in &ring {
            flat.push(pt[0]);
            flat.push(pt[1]);
        }
        if let Ok(roof_tris) = earcut(&flat, &[], 2) {
            let roof_base = roof_positions.len() as u32;
            for pt in &ring {
                roof_positions.push([pt[0] as f32, roof_y, pt[1] as f32]);
                roof_uvs.push([(pt[0] / 8.0) as f32, (pt[1] / 8.0) as f32]);
            }
            for tri in roof_tris.as_chunks::<3>().0 {
                roof_indices.push(roof_base + tri[0] as u32);
                roof_indices.push(roof_base + tri[2] as u32);
                roof_indices.push(roof_base + tri[1] as u32);
            }
        }
    }

    BuildingSubMeshes {
        wall_positions,
        wall_uvs,
        wall_indices,
        roof_positions,
        roof_uvs,
        roof_indices,
    }
}
