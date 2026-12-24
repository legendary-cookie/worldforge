use std::collections::HashMap;
use std::f64::consts::PI;
use wf_ir::schema::{RoadFeature, TileRasters};

pub fn sample_elevation_bilinear(rasters: &TileRasters, tile_size_m: f64, x: f64, z: f64) -> f32 {
    let w = rasters.width as usize;
    let h = rasters.height as usize;
    if w == 0 || h == 0 || rasters.elevation_m.is_empty() || tile_size_m <= 0.0 {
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
    let e00 = rasters.elevation_m.get(z0 * w + x0).copied().unwrap_or(0.0);
    let e10 = rasters.elevation_m.get(z0 * w + x1).copied().unwrap_or(e00);
    let e01 = rasters.elevation_m.get(z1 * w + x0).copied().unwrap_or(e00);
    let e11 = rasters.elevation_m.get(z1 * w + x1).copied().unwrap_or(e00);
    let top = e00 + (e10 - e00) * tx;
    let bot = e01 + (e11 - e01) * tx;
    top + (bot - top) * tz
}

pub fn resample_roads_from_dem(roads: &mut [RoadFeature], rasters: &TileRasters, tile_size_m: f64) {
    if rasters.elevation_m.is_empty() || rasters.width == 0 || rasters.height == 0 {
        return;
    }
    for road in roads.iter_mut() {
        for pt in &mut road.points_xyz {
            pt[1] = f64::from(sample_elevation_bilinear(
                rasters,
                tile_size_m,
                pt[0],
                pt[2],
            ));
        }
    }
}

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
    const Y_SCALE: f64 = 4.0;
    let a = pts[0];
    let b = pts[pts.len() - 1];
    let abx = b[0] - a[0];
    let aby = (b[1] - a[1]) * Y_SCALE;
    let abz = b[2] - a[2];
    let len2 = abx * abx + aby * aby + abz * abz;

    let mut max_d = 0.0f64;
    let mut max_i = 0usize;
    for (i, p) in pts.iter().enumerate().skip(1).take(pts.len() - 2) {
        let apx = p[0] - a[0];
        let apy = (p[1] - a[1]) * Y_SCALE;
        let apz = p[2] - a[2];
        let d = if len2 < 1e-12 {
            (apx * apx + apy * apy + apz * apz).sqrt()
        } else {
            let t = ((apx * abx + apy * aby + apz * abz) / len2).clamp(0.0, 1.0);
            let rx = apx - abx * t;
            let ry = apy - aby * t;
            let rz = apz - abz * t;
            (rx * rx + ry * ry + rz * rz).sqrt()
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

fn clamp_road_grade_bidirectional(points: &mut [[f64; 3]], max_grade: f64) {
    // Forward clamp pass
    for i in 1..points.len() {
        let prev = points[i - 1];
        let curr = &mut points[i];
        let horiz = ((curr[0] - prev[0]).powi(2) + (curr[2] - prev[2]).powi(2))
            .sqrt()
            .max(1.0);
        let max_dy = horiz * max_grade;
        let dy = curr[1] - prev[1];
        if dy.abs() > max_dy {
            curr[1] = prev[1] + dy.signum() * max_dy;
        }
    }
    // Backward clamp pass for smooth bidirectional slope symmetry
    for i in (0..points.len().saturating_sub(1)).rev() {
        let next = points[i + 1];
        let curr = &mut points[i];
        let horiz = ((next[0] - curr[0]).powi(2) + (next[2] - curr[2]).powi(2))
            .sqrt()
            .max(1.0);
        let max_dy = horiz * max_grade;
        let dy = curr[1] - next[1];
        if dy.abs() > max_dy {
            curr[1] = next[1] + dy.signum() * max_dy;
        }
    }
}

pub fn smooth_and_clamp_roads(roads: &mut [RoadFeature], max_grade: f64) {
    for road in roads.iter_mut() {
        let layer_offset = if road.z_layer > 0 {
            f64::from(road.z_layer) * 6.0
        } else if road.z_layer < 0 {
            -5.0 * f64::from(road.z_layer.unsigned_abs())
        } else {
            0.0
        };
        if layer_offset.abs() > 1e-9 {
            for pt in &mut road.points_xyz {
                pt[1] += layer_offset;
            }
        }
        clamp_road_grade_bidirectional(&mut road.points_xyz, max_grade);
    }

    // Reconcile shared endpoint elevations across same-layer intersecting roads
    let mut bucket: HashMap<(i64, i64, i8), (f64, usize)> = HashMap::new();
    for road in roads.iter() {
        if let Some(first) = road.points_xyz.first() {
            let k = (
                (first[0] * 0.5).round() as i64,
                (first[2] * 0.5).round() as i64,
                road.z_layer,
            );
            let entry = bucket.entry(k).or_insert((0.0, 0));
            entry.0 += first[1];
            entry.1 += 1;
        }
        if road.points_xyz.len() > 1
            && let Some(last) = road.points_xyz.last()
        {
            let k = (
                (last[0] * 0.5).round() as i64,
                (last[2] * 0.5).round() as i64,
                road.z_layer,
            );
            let entry = bucket.entry(k).or_insert((0.0, 0));
            entry.0 += last[1];
            entry.1 += 1;
        }
    }
    for road in roads.iter_mut() {
        let mut touched = false;
        if let Some(first) = road.points_xyz.first_mut() {
            let k = (
                (first[0] * 0.5).round() as i64,
                (first[2] * 0.5).round() as i64,
                road.z_layer,
            );
            if let Some(&(sum, count)) = bucket.get(&k)
                && count > 1
            {
                first[1] = sum / (count as f64);
                touched = true;
            }
        }
        if road.points_xyz.len() > 1
            && let Some(last) = road.points_xyz.last_mut()
        {
            let k = (
                (last[0] * 0.5).round() as i64,
                (last[2] * 0.5).round() as i64,
                road.z_layer,
            );
            if let Some(&(sum, count)) = bucket.get(&k)
                && count > 1
            {
                last[1] = sum / (count as f64);
                touched = true;
            }
        }
        // Final grade-clamp pass after endpoint reconciliation so intersections never
        // re-introduce >max_grade vertical jumps.
        if touched {
            clamp_road_grade_bidirectional(&mut road.points_xyz, max_grade);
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
    let w = rasters.width as usize;
    let h = rasters.height as usize;
    if w < 2 || h < 2 || tile_size_m <= 0.0 || rasters.elevation_m.is_empty() {
        return;
    }
    let scale_x = (w - 1) as f64 / tile_size_m;
    let scale_z = (h - 1) as f64 / tile_size_m;
    let cell_m = (tile_size_m / (w - 1) as f64).max(1.0);
    let apron = 2.0 * cell_m;

    let orig = rasters.elevation_m.clone();
    let mut max_w = vec![0.0f32; orig.len()];
    let mut target = orig.clone();

    for road in roads {
        if road.z_layer != 0 {
            continue;
        }
        let road_hw = (f64::from(road.width_m) * 0.5).max(cell_m * 0.5);
        let total_r = road_hw + apron;
        let brush_r = (total_r / cell_m).ceil() as isize;
        for win in road.points_xyz.windows(2) {
            let x0 = win[0][0] * scale_x;
            let y0 = win[0][1];
            let z0 = win[0][2] * scale_z;
            let x1 = win[1][0] * scale_x;
            let y1 = win[1][1];
            let z1 = win[1][2] * scale_z;
            let steps = ((x1 - x0).abs().max((z1 - z0).abs()).ceil() as usize).max(1);
            for s in 0..=steps {
                let t = s as f64 / steps as f64;
                let gx = x0 + (x1 - x0) * t;
                let gz = z0 + (z1 - z0) * t;
                let cx = gx.round().clamp(0.0, (w - 1) as f64) as isize;
                let cz = gz.round().clamp(0.0, (h - 1) as f64) as isize;
                let elev = (y0 + (y1 - y0) * t) as f32;
                for dz in -brush_r..=brush_r {
                    let pz = cz + dz;
                    if pz < 0 || pz >= h as isize {
                        continue;
                    }
                    for dx in -brush_r..=brush_r {
                        let px = cx + dx;
                        if px < 0 || px >= w as isize {
                            continue;
                        }
                        let dist_m = ((px as f64 - gx).hypot(pz as f64 - gz)) * cell_m;
                        let weight = if dist_m <= road_hw {
                            1.0f32
                        } else if dist_m < total_r {
                            let u = (dist_m - road_hw) / apron;
                            (0.5 * (1.0 + (PI * u).cos())) as f32
                        } else {
                            continue;
                        };
                        let idx = (pz as usize) * w + (px as usize);
                        if idx < max_w.len() && weight > max_w[idx] {
                            max_w[idx] = weight;
                            target[idx] = elev;
                        }
                    }
                }
            }
        }
    }

    for (i, cell) in rasters.elevation_m.iter_mut().enumerate() {
        let wt = max_w[i];
        if wt > 0.0 {
            *cell = orig[i] * (1.0 - wt) + target[i] * wt;
        }
    }
}
