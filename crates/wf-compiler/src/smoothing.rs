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
