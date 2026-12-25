use earcutr::earcut;
use wf_ir::schema::{RailFeature, RoadFeature, TileRasters, WaterFeature};

fn sample_dem_bilinear(rasters: &TileRasters, tile_size_m: f64, x: f64, z: f64) -> f32 {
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

pub fn build_road_and_water_meshes(roads: &[RoadFeature]) -> (Vec<[f32; 3]>, Vec<u32>) {
    let (pos, _uvs, idx) = build_road_meshes_with_uvs(roads);
    (pos, idx)
}

pub fn build_road_meshes_with_uvs(
    roads: &[RoadFeature],
) -> (Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<u32>) {
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    let mut indices = Vec::new();
    for road in roads {
        let hw = road.width_m * 0.5;
        let mut cum_len = 0.0f32;
        for win in road.points_xyz.windows(2) {
            let a = win[0];
            let b = win[1];
            let dx = (b[0] - a[0]) as f32;
            let dz = (b[2] - a[2]) as f32;
            let len = (dx * dx + dz * dz).sqrt().max(0.01);
            let nx = -dz / len * hw;
            let nz = dx / len * hw;
            let v0 = cum_len / 12.0;
            cum_len += len;
            let v1 = cum_len / 12.0;
            let base = positions.len() as u32;
            positions.push([a[0] as f32 + nx, a[1] as f32 + 0.05, a[2] as f32 + nz]);
            positions.push([a[0] as f32 - nx, a[1] as f32 + 0.05, a[2] as f32 - nz]);
            positions.push([b[0] as f32 + nx, b[1] as f32 + 0.05, b[2] as f32 + nz]);
            positions.push([b[0] as f32 - nx, b[1] as f32 + 0.05, b[2] as f32 - nz]);
            uvs.push([0.0, v0]);
            uvs.push([1.0, v0]);
            uvs.push([0.0, v1]);
            uvs.push([1.0, v1]);
            indices.extend_from_slice(&[base, base + 2, base + 1, base + 2, base + 3, base + 1]);
        }
    }
    (positions, uvs, indices)
}

pub fn build_water_meshes(
    water: &[WaterFeature],
    rasters: &TileRasters,
    tile_size_m: f64,
) -> (Vec<[f32; 3]>, Vec<u32>) {
    let (pos, _uvs, idx) = build_water_meshes_with_uvs(water, rasters, tile_size_m);
    (pos, idx)
}

pub fn build_water_meshes_with_uvs(
    water: &[WaterFeature],
    rasters: &TileRasters,
    tile_size_m: f64,
) -> (Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<u32>) {
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    let mut indices = Vec::new();
    for w in water {
        if w.is_polygon && w.points_xy.len() >= 3 {
            let cx = w.points_xy.iter().map(|p| p[0]).sum::<f64>() / w.points_xy.len() as f64;
            let cz = w.points_xy.iter().map(|p| p[1]).sum::<f64>() / w.points_xy.len() as f64;
            let wy = sample_dem_bilinear(rasters, tile_size_m, cx, cz) + 0.12;
            let mut flat = Vec::with_capacity(w.points_xy.len() * 2);
            for pt in &w.points_xy {
                flat.push(pt[0]);
                flat.push(pt[1]);
            }
            if let Ok(tris) = earcut(&flat, &[], 2) {
                let base = positions.len() as u32;
                for pt in &w.points_xy {
                    positions.push([pt[0] as f32, wy, pt[1] as f32]);
                    uvs.push([(pt[0] / 24.0) as f32, (pt[1] / 24.0) as f32]);
                }
                for tri in tris.as_chunks::<3>().0 {
                    // Reverse Earcut 2D winding so horizontal XZ water polygons face +Y upward.
                    indices.push(base + tri[0] as u32);
                    indices.push(base + tri[2] as u32);
                    indices.push(base + tri[1] as u32);
                }
            }
        } else if w.points_xy.len() >= 2 {
            let hw = (w.width_m * 0.5).max(2.0);
            let mut cum_len = 0.0f32;
            for win in w.points_xy.windows(2) {
                let a = win[0];
                let b = win[1];
                let dx = (b[0] - a[0]) as f32;
                let dz = (b[1] - a[1]) as f32;
                let len = (dx * dx + dz * dz).sqrt().max(0.01);
                let nx = -dz / len * hw;
                let nz = dx / len * hw;
                let ya = sample_dem_bilinear(rasters, tile_size_m, a[0], a[1]) + 0.12;
                let yb = sample_dem_bilinear(rasters, tile_size_m, b[0], b[1]) + 0.12;
                let v0 = cum_len / 20.0;
                cum_len += len;
                let v1 = cum_len / 20.0;
                let base = positions.len() as u32;
                positions.push([a[0] as f32 + nx, ya, a[1] as f32 + nz]);
                positions.push([a[0] as f32 - nx, ya, a[1] as f32 - nz]);
                positions.push([b[0] as f32 + nx, yb, b[1] as f32 + nz]);
                positions.push([b[0] as f32 - nx, yb, b[1] as f32 - nz]);
                uvs.push([0.0, v0]);
                uvs.push([1.0, v0]);
                uvs.push([0.0, v1]);
                uvs.push([1.0, v1]);
                indices.extend_from_slice(&[
                    base,
                    base + 2,
                    base + 1,
                    base + 2,
                    base + 3,
                    base + 1,
                ]);
            }
        }
    }
    (positions, uvs, indices)
}

pub fn build_rail_meshes(rails: &[RailFeature]) -> (Vec<[f32; 3]>, Vec<u32>) {
    let (pos, _uvs, idx) = build_rail_meshes_with_uvs(rails);
    (pos, idx)
}

pub fn build_rail_meshes_with_uvs(
    rails: &[RailFeature],
) -> (Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<u32>) {
    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    let mut indices = Vec::new();
    const HW: f32 = 1.6;
    for rail in rails {
        let mut cum_len = 0.0f32;
        for win in rail.points_xyz.windows(2) {
            let a = win[0];
            let b = win[1];
            let dx = (b[0] - a[0]) as f32;
            let dz = (b[2] - a[2]) as f32;
            let len = (dx * dx + dz * dz).sqrt().max(0.01);
            let nx = -dz / len * HW;
            let nz = dx / len * HW;
            let v0 = cum_len / 4.0;
            cum_len += len;
            let v1 = cum_len / 4.0;
            let base = positions.len() as u32;
            positions.push([a[0] as f32 + nx, a[1] as f32 + 0.18, a[2] as f32 + nz]);
            positions.push([a[0] as f32 - nx, a[1] as f32 + 0.18, a[2] as f32 - nz]);
            positions.push([b[0] as f32 + nx, b[1] as f32 + 0.18, b[2] as f32 + nz]);
            positions.push([b[0] as f32 - nx, b[1] as f32 + 0.18, b[2] as f32 - nz]);
            uvs.push([0.0, v0]);
            uvs.push([1.0, v0]);
            uvs.push([0.0, v1]);
            uvs.push([1.0, v1]);
            indices.extend_from_slice(&[base, base + 2, base + 1, base + 2, base + 3, base + 1]);
        }
    }
    (positions, uvs, indices)
}
