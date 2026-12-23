use crate::glb::LodLevel;
use wf_ir::schema::TileRasters;

pub fn build_terrain_mesh(
    rasters: &TileRasters,
    tile_size_m: f64,
    lod: LodLevel,
) -> (Vec<[f32; 3]>, Vec<u32>) {
    let step = match lod {
        LodLevel::Lod0 => 1usize,
        LodLevel::Lod1 => 2usize,
    };
    let w = (rasters.width as usize).max(2);
    let h = (rasters.height as usize).max(2);
    let mut positions = Vec::new();
    let mut indices = Vec::new();

    let cols = ((w - 1) / step) + 1;
    let rows = ((h - 1) / step) + 1;

    for r in 0..rows {
        let py = (r * step).min(h - 1);
        let z = (py as f64 / (h - 1) as f64) * tile_size_m;
        for c in 0..cols {
            let px = (c * step).min(w - 1);
            let x = (px as f64 / (w - 1) as f64) * tile_size_m;
            let elev = rasters.elevation_m.get(py * w + px).copied().unwrap_or(0.0);
            positions.push([x as f32, elev, z as f32]);
        }
    }

    for r in 0..(rows - 1) {
        for c in 0..(cols - 1) {
            let i0 = (r * cols + c) as u32;
            let i1 = i0 + 1;
            let i2 = ((r + 1) * cols + c) as u32;
            let i3 = i2 + 1;
            indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
        }
    }

    (positions, indices)
}
