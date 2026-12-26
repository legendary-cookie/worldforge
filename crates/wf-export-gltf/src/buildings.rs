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

        // Triangulate roof (pitched peak ONLY on strictly convex footprints, Earcut flat roof + edge-safe crown otherwise!)
        let rs_lower = b.roof_shape.to_ascii_lowercase();
        let is_peaked = matches!(
            rs_lower.as_str(),
            "gabled" | "gable" | "hipped" | "pyramidal" | "dome" | "onion" | "cone"
        ) || (b.landmark && h <= 45.0 && ring.len() <= 12);
        let is_convex = is_convex_polygon_2d(&ring);

        if is_peaked && ring.len() <= 16 && is_convex {
            let max_r = ring
                .iter()
                .map(|p| (p[0] - cx).hypot(p[1] - cz) as f32)
                .fold(0.0f32, f32::max);
            let peak_h = (max_r * if rs_lower == "dome" { 0.65 } else { 0.35 }).clamp(1.6, 12.0);
            let apex = [cx as f32, roof_y + peak_h, cz as f32];
            for i in 0..n {
                let p0 = ring[i];
                let p1 = ring[(i + 1) % n];
                let rb = roof_positions.len() as u32;
                roof_positions.push([p0[0] as f32, roof_y, p0[1] as f32]);
                roof_positions.push([p1[0] as f32, roof_y, p1[1] as f32]);
                roof_positions.push(apex);
                roof_uvs.push([0.0, 0.0]);
                roof_uvs.push([1.0, 0.0]);
                roof_uvs.push([0.5, 1.0]);
                roof_indices.extend_from_slice(&[rb, rb + 1, rb + 2]);
            }
        } else {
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
            // Stepped architectural crown / mechanical penthouse validated strictly inside polygon edges!
            if h >= 18.0 && ring.len() <= 12 && point_in_poly_2d(cx, cz, &ring) {
                let min_edge_d = min_edge_distance_2d(cx, cz, &ring) as f32;
                let crown_half = (min_edge_d * 0.52).min(8.5);
                let c0 = [cx as f32 - crown_half, cz as f32 - crown_half];
                let c1 = [cx as f32 + crown_half, cz as f32 - crown_half];
                let c2 = [cx as f32 + crown_half, cz as f32 + crown_half];
                let c3 = [cx as f32 - crown_half, cz as f32 + crown_half];
                let crown_fits = crown_half >= 1.6
                    && [c0, c1, c2, c3]
                        .iter()
                        .all(|p| point_in_poly_2d(f64::from(p[0]), f64::from(p[1]), &ring));
                if crown_fits {
                    let crown_h = if h >= 42.0 {
                        (h * 0.10).clamp(3.5, 10.0)
                    } else {
                        2.6
                    };
                    let c_ring = [c0, c3, c2, c1]; // CW in XZ => negative signed area => outward wall normals
                    let cy0 = roof_y;
                    let cy1 = roof_y + crown_h;
                    for ci in 0..4 {
                        let a = c_ring[ci];
                        let d = c_ring[(ci + 1) % 4];
                        let wb = wall_positions.len() as u32;
                        wall_positions.push([a[0], cy0, a[1]]);
                        wall_positions.push([d[0], cy0, d[1]]);
                        wall_positions.push([d[0], cy1, d[1]]);
                        wall_positions.push([a[0], cy1, a[1]]);
                        wall_uvs.extend_from_slice(&[
                            [0.0, 0.5],
                            [1.0, 0.5],
                            [1.0, 0.0],
                            [0.0, 0.0],
                        ]);
                        wall_indices.extend_from_slice(&[wb, wb + 1, wb + 2, wb, wb + 2, wb + 3]);
                    }
                    let rb = roof_positions.len() as u32;
                    for pt in c_ring {
                        roof_positions.push([pt[0], cy1, pt[1]]);
                        roof_uvs.push([pt[0] / 8.0, pt[1] / 8.0]);
                    }
                    // c_ring is already CW in XZ -> (0,1,2) & (0,2,3) yield upward +Y normals!
                    roof_indices.extend_from_slice(&[rb, rb + 1, rb + 2, rb, rb + 2, rb + 3]);
                }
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

fn is_convex_polygon_2d(ring: &[[f64; 2]]) -> bool {
    let n = ring.len();
    if n < 3 {
        return false;
    }
    let mut sign = 0.0f64;
    for i in 0..n {
        let a = ring[i];
        let b = ring[(i + 1) % n];
        let c = ring[(i + 2) % n];
        let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
        if cross.abs() > 1e-6 {
            if sign == 0.0 {
                sign = cross;
            } else if sign * cross < 0.0 {
                return false;
            }
        }
    }
    sign != 0.0
}

fn point_in_poly_2d(px: f64, pz: f64, ring: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let mut j = ring.len().saturating_sub(1);
    for i in 0..ring.len() {
        let (xi, zi) = (ring[i][0], ring[i][1]);
        let (xj, zj) = (ring[j][0], ring[j][1]);
        let dz = zj - zi;
        if (zi > pz) != (zj > pz) && dz.abs() > 1e-12 && px < (xj - xi) * (pz - zi) / dz + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn min_edge_distance_2d(px: f64, pz: f64, ring: &[[f64; 2]]) -> f64 {
    let n = ring.len();
    let mut best = f64::INFINITY;
    for i in 0..n {
        let a = ring[i];
        let b = ring[(i + 1) % n];
        let dx = b[0] - a[0];
        let dz = b[1] - a[1];
        let len2 = dx * dx + dz * dz;
        let d = if len2 < 1e-12 {
            (px - a[0]).hypot(pz - a[1])
        } else {
            let t = (((px - a[0]) * dx + (pz - a[1]) * dz) / len2).clamp(0.0, 1.0);
            (px - (a[0] + dx * t)).hypot(pz - (a[1] + dz * t))
        };
        if d < best {
            best = d;
        }
    }
    if best.is_finite() { best } else { 0.0 }
}
