use crate::glb::LodLevel;
use wf_ir::schema::TileRasters;

pub fn biome_vertex_color(landcover: u8, elev: f32, min_e: f32, max_e: f32) -> [f32; 4] {
    let mut rgb = match landcover {
        5 => [0.18, 0.34, 0.42], // water shore
        4 => [0.38, 0.39, 0.41], // urban slate
        3 => [0.48, 0.46, 0.22], // golden farmland
        2 => [0.12, 0.26, 0.12], // deep forest green
        6 => [0.42, 0.40, 0.38], // alpine rock
        _ => [0.24, 0.40, 0.19], // meadow / grass
    };
    let span = max_e - min_e;
    if span > 150.0 {
        let h_norm = ((elev - min_e) / span).clamp(0.0, 1.0);
        if h_norm > 0.72 {
            // Blend high peaks toward alpine rock then snow
            let rock_t = ((h_norm - 0.72) / 0.16).clamp(0.0, 1.0);
            let rock = [0.44f32, 0.42, 0.40];
            for k in 0..3 {
                rgb[k] = rgb[k] * (1.0 - rock_t) + rock[k] * rock_t;
            }
            if h_norm > 0.85 {
                let snow_t = ((h_norm - 0.85) / 0.12).clamp(0.0, 1.0);
                let snow = [0.88f32, 0.90, 0.94];
                for k in 0..3 {
                    rgb[k] = rgb[k] * (1.0 - snow_t) + snow[k] * snow_t;
                }
            }
        }
    }
    [rgb[0], rgb[1], rgb[2], 1.0]
}

pub fn build_terrain_mesh(
    rasters: &TileRasters,
    tile_size_m: f64,
    lod: LodLevel,
) -> (Vec<[f32; 3]>, Vec<u32>) {
    let (positions, _colors, indices) = build_terrain_mesh_with_colors(rasters, tile_size_m, lod);
    (positions, indices)
}

pub fn build_terrain_mesh_with_colors(
    rasters: &TileRasters,
    tile_size_m: f64,
    lod: LodLevel,
) -> (Vec<[f32; 3]>, Vec<[f32; 4]>, Vec<u32>) {
    let (positions, colors, _uvs, indices) =
        build_terrain_mesh_with_colors_and_uvs(rasters, tile_size_m, lod);
    (positions, colors, indices)
}

#[allow(clippy::type_complexity)]
pub fn build_terrain_mesh_with_colors_and_uvs(
    rasters: &TileRasters,
    tile_size_m: f64,
    lod: LodLevel,
) -> (Vec<[f32; 3]>, Vec<[f32; 4]>, Vec<[f32; 2]>, Vec<u32>) {
    let step = match lod {
        LodLevel::Lod0 => 1usize,
        LodLevel::Lod1 => 2usize,
    };
    let w = (rasters.width as usize).max(2);
    let h = (rasters.height as usize).max(2);
    let mut positions = Vec::new();
    let mut colors = Vec::new();
    let mut uvs = Vec::new();
    let mut indices = Vec::new();

    let min_e = rasters
        .elevation_m
        .iter()
        .copied()
        .fold(f32::INFINITY, f32::min);
    let max_e = rasters
        .elevation_m
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max);
    let min_e = if min_e.is_finite() { min_e } else { 0.0 };
    let max_e = if max_e.is_finite() { max_e } else { 0.0 };

    let cols = (w - 1).div_ceil(step) + 1;
    let rows = (h - 1).div_ceil(step) + 1;

    for r in 0..rows {
        let py = (r * step).min(h - 1);
        let z = (py as f64 / (h - 1) as f64) * tile_size_m;
        for c in 0..cols {
            let px = (c * step).min(w - 1);
            let x = (px as f64 / (w - 1) as f64) * tile_size_m;
            let idx = py * w + px;
            let elev = rasters.elevation_m.get(idx).copied().unwrap_or(0.0);
            let lc = rasters.landcover.get(idx).copied().unwrap_or(1);
            positions.push([x as f32, elev, z as f32]);
            let env_base = idx * 4;
            let vert_col = if env_base + 3 < rasters.environment_rgba.len()
                && rasters.environment_rgba[env_base + 3] == 255
            {
                let to_lin = |v: u8| ((f32::from(v) / 255.0).powf(2.2) * 1.12).clamp(0.02, 0.96);
                let sr = to_lin(rasters.environment_rgba[env_base]);
                let sg = to_lin(rasters.environment_rgba[env_base + 1]);
                let sb = to_lin(rasters.environment_rgba[env_base + 2]);
                [sr, sg, sb, 1.0]
            } else {
                biome_vertex_color(lc, elev, min_e, max_e)
            };
            colors.push(vert_col);
            uvs.push([(x / 32.0) as f32, (z / 32.0) as f32]);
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

    (positions, colors, uvs, indices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terrain_mesh_uses_live_aerial_rgb_when_environment_alpha_is_255() {
        let mut env = vec![0u8; 4 * 4 * 4];
        for px in env.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[220, 64, 32, 255]);
        }
        let rasters = TileRasters {
            width: 4,
            height: 4,
            elevation_m: vec![0.0; 16],
            landcover: vec![1; 16],
            canopy_m: vec![0; 16],
            environment_rgba: env,
        };
        let (_pos, colors, _idx) = build_terrain_mesh_with_colors(&rasters, 4000.0, LodLevel::Lod0);
        assert_eq!(colors.len(), 16);
        assert!(
            colors[0][0] > colors[0][1] * 2.0 && colors[0][0] > 0.5,
            "live aerial terracotta red must override green biome fallback, got {:?}",
            colors[0]
        );
    }
}
