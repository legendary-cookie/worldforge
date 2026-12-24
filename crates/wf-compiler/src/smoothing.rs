use wf_ir::schema::{RoadFeature, TileRasters};

pub fn simplify_roads_rdp(roads: &mut [RoadFeature], epsilon_m: f64) {
    if epsilon_m <= 0.0 {
        return;
    }
    for road in roads.iter_mut() {
        if road.points_xyz.len() > 2 {
            road.points_xyz = rdp_3d(&road.points_xyz, epsilon_m);
        }
    }
}

fn rdp_3d(pts: &[[f64; 3]], eps: f64) -> Vec<[f64; 3]> {
    if pts.len() <= 2 {
        return pts.to_vec();
    }
    let a = pts[0];
    let b = pts[pts.len() - 1];
    let dx = b[0] - a[0];
    let dz = b[2] - a[2];
    let seg_len = (dx * dx + dz * dz).sqrt();

    let mut max_d = 0.0f64;
    let mut max_i = 0usize;
    for (i, p) in pts.iter().enumerate().skip(1).take(pts.len() - 2) {
        let d = if seg_len < 1e-6 {
            ((p[0] - a[0]).powi(2) + (p[2] - a[2]).powi(2)).sqrt()
        } else {
            ((dz * p[0] - dx * p[2] + b[0] * a[2] - b[2] * a[0]).abs()) / seg_len
        };
        if d > max_d {
            max_d = d;
            max_i = i;
        }
    }
    if max_d > eps {
        let mut left = rdp_3d(&pts[..=max_i], eps);
        let right = rdp_3d(&pts[max_i..], eps);
        left.pop();
        left.extend(right);
        left
    } else {
        vec![a, b]
    }
}

pub fn smooth_and_clamp_roads(roads: &mut [RoadFeature], max_grade: f64) {
    for road in roads.iter_mut() {
        let bridge_offset = if road.z_layer > 0 {
            f64::from(road.z_layer) * 6.0
        } else {
            0.0
        };
        if bridge_offset > 0.0 {
            for pt in &mut road.points_xyz {
                pt[1] += bridge_offset;
            }
        }
        for i in 1..road.points_xyz.len() {
            let prev = road.points_xyz[i - 1];
            let curr = &mut road.points_xyz[i];
            let horiz = ((curr[0] - prev[0]).powi(2) + (curr[2] - prev[2]).powi(2))
                .sqrt()
                .max(1.0);
            let max_dy = horiz * max_grade;
            let dy = curr[1] - prev[1];
            if dy.abs() > max_dy {
                curr[1] = prev[1] + dy.signum() * max_dy;
            }
        }
    }
}

/// Iteratively relaxes extreme terrain cliffs so adjacent elevation samples stay
/// within `max_slope` (rise/run), preventing >100% walls on compressed mountain tiles.
pub fn smooth_terrain_dem(rasters: &mut TileRasters, tile_size_m: f64, max_slope: f32) {
    let w = rasters.width as usize;
    let h = rasters.height as usize;
    if w < 2 || h < 2 || rasters.elevation_m.len() < w * h {
        return;
    }
    let cell_w = (tile_size_m / (w - 1) as f64) as f32;
    let cell_h = (tile_size_m / (h - 1) as f64) as f32;
    let max_dx = (cell_w * max_slope).max(0.5);
    let max_dy = (cell_h * max_slope).max(0.5);

    for _ in 0..16 {
        let mut changed = false;
        for row in 0..h {
            for col in 0..w {
                let idx = row * w + col;
                if col + 1 < w {
                    let r_idx = row * w + (col + 1);
                    let diff = rasters.elevation_m[r_idx] - rasters.elevation_m[idx];
                    if diff.abs() > max_dx {
                        let excess = (diff.abs() - max_dx) * 0.5 * diff.signum();
                        rasters.elevation_m[idx] += excess;
                        rasters.elevation_m[r_idx] -= excess;
                        changed = true;
                    }
                }
                if row + 1 < h {
                    let d_idx = (row + 1) * w + col;
                    let diff = rasters.elevation_m[d_idx] - rasters.elevation_m[idx];
                    if diff.abs() > max_dy {
                        let excess = (diff.abs() - max_dy) * 0.5 * diff.signum();
                        rasters.elevation_m[idx] += excess;
                        rasters.elevation_m[d_idx] -= excess;
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
}

pub fn carve_roadbeds_into_dem(rasters: &mut TileRasters, roads: &[RoadFeature], tile_size_m: f64) {
    if rasters.width == 0 || rasters.height == 0 {
        return;
    }
    for road in roads {
        if road.z_layer != 0 {
            continue;
        }
        for pt in &road.points_xyz {
            let px = ((pt[0] / tile_size_m) * f64::from(rasters.width))
                .clamp(0.0, f64::from(rasters.width - 1)) as usize;
            let py = ((pt[2] / tile_size_m) * f64::from(rasters.height))
                .clamp(0.0, f64::from(rasters.height - 1)) as usize;
            let idx = py * (rasters.width as usize) + px;
            if let Some(cell) = rasters.elevation_m.get_mut(idx) {
                *cell = pt[1] as f32;
            }
        }
    }
}
