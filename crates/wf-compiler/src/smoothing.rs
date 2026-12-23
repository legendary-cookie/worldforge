use wf_ir::schema::{RoadFeature, TileRasters};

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
