use rstar::{AABB, RTree, RTreeObject};
use wf_ir::schema::{BuildingFeature, RoadFeature};

struct RoadSeg {
    p0: [f64; 2],
    p1: [f64; 2],
    half_width: f64,
}

impl RTreeObject for RoadSeg {
    type Envelope = AABB<[f64; 2]>;
    fn envelope(&self) -> Self::Envelope {
        let min_x = self.p0[0].min(self.p1[0]) - self.half_width;
        let min_y = self.p0[1].min(self.p1[1]) - self.half_width;
        let max_x = self.p0[0].max(self.p1[0]) + self.half_width;
        let max_y = self.p0[1].max(self.p1[1]) + self.half_width;
        AABB::from_corners([min_x, min_y], [max_x, max_y])
    }
}

fn closest_point_on_segment(pt: [f64; 2], a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len2 = abx * abx + aby * aby;
    if len2 < 1e-9 {
        return a;
    }
    let t = (((pt[0] - a[0]) * abx + (pt[1] - a[1]) * aby) / len2).clamp(0.0, 1.0);
    [a[0] + abx * t, a[1] + aby * t]
}

pub fn clear_and_align_buildings(
    roads: &[RoadFeature],
    buildings: &mut [BuildingFeature],
    margin_m: f64,
) {
    let mut segs = Vec::new();
    for road in roads {
        let hw = f64::from(road.width_m) * 0.5 + margin_m;
        for win in road.points_xyz.windows(2) {
            segs.push(RoadSeg {
                p0: [win[0][0], win[0][2]],
                p1: [win[1][0], win[1][2]],
                half_width: hw,
            });
        }
    }
    let tree = RTree::bulk_load(segs);

    for b in buildings.iter_mut() {
        // Elevated building:part tiers (e.g. skybridges / cantilevered crowns >= 5.5m above street)
        // clear trucks naturally and must not be displaced away from their supporting podium/towers.
        if b.footprint_xy.is_empty() || b.min_height_m >= 5.5 {
            continue;
        }
        let min_x = b
            .footprint_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::INFINITY, f64::min);
        let max_x = b
            .footprint_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::NEG_INFINITY, f64::max);
        let min_y = b
            .footprint_xy
            .iter()
            .map(|p| p[1])
            .fold(f64::INFINITY, f64::min);
        let max_y = b
            .footprint_xy
            .iter()
            .map(|p| p[1])
            .fold(f64::NEG_INFINITY, f64::max);
        let env = AABB::from_corners([min_x, min_y], [max_x, max_y]);

        for seg in tree.locate_in_envelope_intersecting(env) {
            let n_pts = b.footprint_xy.len() as f64;
            let cx = b.footprint_xy.iter().map(|p| p[0]).sum::<f64>() / n_pts;
            let cy = b.footprint_xy.iter().map(|p| p[1]).sum::<f64>() / n_pts;

            let closest = closest_point_on_segment([cx, cy], seg.p0, seg.p1);
            let mut nx = cx - closest[0];
            let mut ny = cy - closest[1];
            let dist = nx.hypot(ny);
            if dist > 1e-6 {
                nx /= dist;
                ny /= dist;
            } else {
                // Centroid sits directly on segment: push along perpendicular normal (+90 deg)
                let dx = seg.p1[0] - seg.p0[0];
                let dy = seg.p1[1] - seg.p0[1];
                let len = dx.hypot(dy).max(1e-6);
                nx = -dy / len;
                ny = dx / len;
            }

            // Compute minimum signed projection of all footprint vertices along normal from closest point
            let mut min_proj = f64::INFINITY;
            for pt in &b.footprint_xy {
                let c = closest_point_on_segment(*pt, seg.p0, seg.p1);
                let proj = (pt[0] - c[0]) * nx + (pt[1] - c[1]) * ny;
                min_proj = min_proj.min(proj);
            }
            if min_proj < seg.half_width {
                let shift = seg.half_width - min_proj;
                for pt in &mut b.footprint_xy {
                    pt[0] += nx * shift;
                    pt[1] += ny * shift;
                }
            }
        }
    }
}

/// When OSM/Overture has fewer than 40 buildings in a tile with roads, synthesize
/// oriented roadside buildings along urban/secondary/residential streets so
/// data-sparse regions (e.g. rural China, Korea, North Korea) aren't empty.
pub fn synthesize_sparse_buildings(
    roads: &[RoadFeature],
    buildings: &mut Vec<BuildingFeature>,
    landcover: &[u8],
    w: u32,
    h: u32,
    tile_size_m: f64,
) {
    synthesize_sparse_buildings_with_seed(roads, buildings, landcover, w, h, tile_size_m, 0);
}

pub fn synthesize_sparse_buildings_with_seed(
    roads: &[RoadFeature],
    buildings: &mut Vec<BuildingFeature>,
    landcover: &[u8],
    w: u32,
    h: u32,
    tile_size_m: f64,
    tile_seed: u64,
) {
    if roads.is_empty() || buildings.len() >= 40 {
        return;
    }

    let mut segs = Vec::new();
    for road in roads {
        let hw = f64::from(road.width_m) * 0.5 + 16.0;
        for win in road.points_xyz.windows(2) {
            segs.push(RoadSeg {
                p0: [win[0][0], win[0][2]],
                p1: [win[1][0], win[1][2]],
                half_width: hw,
            });
        }
    }
    let tree = RTree::bulk_load(segs);

    let mut existing_centers: Vec<[f64; 2]> = buildings
        .iter()
        .filter(|b| !b.footprint_xy.is_empty())
        .map(|b| {
            let n = b.footprint_xy.len() as f64;
            [
                b.footprint_xy.iter().map(|p| p[0]).sum::<f64>() / n,
                b.footprint_xy.iter().map(|p| p[1]).sum::<f64>() / n,
            ]
        })
        .collect();

    let avg_width = roads.iter().map(|r| f64::from(r.width_m)).sum::<f64>() / (roads.len() as f64);
    let offset_scale = (avg_width / 7.0).clamp(0.75, 1.5);
    let spacing_m = 75.0 * offset_scale;
    let lateral_offset = 22.0 * offset_scale;

    let mut next_id = 900_000_000u64.saturating_add(tile_seed.wrapping_mul(1_000));
    let mut added = 0usize;

    let sample_lc = |cx: f64, cz: f64| -> u8 {
        if landcover.is_empty() || w == 0 || h == 0 || tile_size_m <= 0.0 {
            return 1;
        }
        let px = ((cx / tile_size_m) * f64::from(w.saturating_sub(1)))
            .round()
            .clamp(0.0, f64::from(w.saturating_sub(1))) as usize;
        let pz = ((cz / tile_size_m) * f64::from(h.saturating_sub(1)))
            .round()
            .clamp(0.0, f64::from(h.saturating_sub(1))) as usize;
        landcover.get(pz * (w as usize) + px).copied().unwrap_or(1)
    };

    for road in roads {
        if added >= 120 {
            break;
        }
        if !matches!(
            road.class.as_str(),
            "residential" | "tertiary" | "secondary" | "unclassified" | "primary"
        ) {
            continue;
        }
        let is_major = matches!(road.class.as_str(), "primary" | "secondary");
        for win in road.points_xyz.windows(2) {
            if added >= 120 {
                break;
            }
            let dx = win[1][0] - win[0][0];
            let dz = win[1][2] - win[0][2];
            let len = (dx * dx + dz * dz).sqrt();
            if len < 30.0 {
                continue;
            }
            let ux = dx / len;
            let uz = dz / len;
            let nx = -uz;
            let nz = ux;

            let steps = ((len / spacing_m).floor() as usize).max(1);
            for s in 0..steps {
                if added >= 120 {
                    break;
                }
                let t = (s as f64 + 0.5) / (steps as f64);
                let side = if (s + added).is_multiple_of(2) {
                    1.0
                } else {
                    -1.0
                };
                let cx = win[0][0] + dx * t + nx * (lateral_offset * side);
                let cz = win[0][2] + dz * t + nz * (lateral_offset * side);
                if cx < 20.0 || cz < 20.0 || cx > tile_size_m - 20.0 || cz > tile_size_m - 20.0 {
                    continue;
                }
                // Skip water (5) and steep alpine rock (6)
                let lc = sample_lc(cx, cz);
                if lc == 5 || lc == 6 {
                    continue;
                }

                let half_l = (if is_major { 12.0 } else { 8.0 }) * offset_scale.min(1.1);
                let half_w = (if is_major { 7.0 } else { 6.0 }) * offset_scale.min(1.1);
                let env =
                    AABB::from_corners([cx - half_l, cz - half_w], [cx + half_l, cz + half_w]);
                if tree.locate_in_envelope_intersecting(env).next().is_some() {
                    continue;
                }
                let min_clear = (half_l * 2.2).max(20.0);
                if existing_centers
                    .iter()
                    .any(|c| (c[0] - cx).powi(2) + (c[1] - cz).powi(2) < min_clear * min_clear)
                {
                    continue;
                }

                let footprint = vec![
                    [
                        cx - ux * half_l - nx * half_w,
                        cz - uz * half_l - nz * half_w,
                    ],
                    [
                        cx + ux * half_l - nx * half_w,
                        cz + uz * half_l - nz * half_w,
                    ],
                    [
                        cx + ux * half_l + nx * half_w,
                        cz + uz * half_l + nz * half_w,
                    ],
                    [
                        cx - ux * half_l + nx * half_w,
                        cz - uz * half_l + nz * half_w,
                    ],
                ];
                buildings.push(BuildingFeature {
                    id: next_id,
                    height_m: if is_major { 16.0 } else { 8.0 },
                    min_height_m: 0.0,
                    ground_y: 0.0,
                    floors: if is_major { 5 } else { 2 },
                    roof_shape: "flat".to_string(),
                    roof_color: "#777777".to_string(),
                    material: "concrete".to_string(),
                    use_kind: if is_major {
                        "apartments".to_string()
                    } else {
                        "residential".to_string()
                    },
                    landmark: false,
                    footprint_xy: footprint,
                    ..Default::default()
                });
                existing_centers.push([cx, cz]);
                next_id += 1;
                added += 1;
            }
        }
    }
}
