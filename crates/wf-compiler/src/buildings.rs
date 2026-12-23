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
        if b.footprint_xy.is_empty() {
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
        for seg in tree.locate_in_envelope_intersecting(&env) {
            let road_y = (seg.p0[1] + seg.p1[1]) * 0.5;
            let cur_min_y = b
                .footprint_xy
                .iter()
                .map(|p| p[1])
                .fold(f64::INFINITY, f64::min);
            let shift = (road_y + seg.half_width) - cur_min_y;
            if shift > 0.0 {
                for pt in &mut b.footprint_xy {
                    pt[1] += shift;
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
    _landcover: &[u8],
    _w: u32,
    _h: u32,
    tile_size_m: f64,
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

    let mut next_id = 900_000_000u64;
    let mut added = 0usize;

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

            let steps = ((len / 75.0).floor() as usize).max(1);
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
                let cx = win[0][0] + dx * t + nx * (22.0 * side);
                let cz = win[0][2] + dz * t + nz * (22.0 * side);
                if cx < 20.0 || cz < 20.0 || cx > tile_size_m - 20.0 || cz > tile_size_m - 20.0 {
                    continue;
                }

                let env = AABB::from_corners([cx - 10.0, cz - 10.0], [cx + 10.0, cz + 10.0]);
                if tree.locate_in_envelope_intersecting(&env).next().is_some() {
                    continue;
                }
                if existing_centers
                    .iter()
                    .any(|c| (c[0] - cx).powi(2) + (c[1] - cz).powi(2) < 24.0 * 24.0)
                {
                    continue;
                }

                let half_l = if is_major { 12.0 } else { 8.0 };
                let half_w = if is_major { 7.0 } else { 6.0 };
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
                });
                existing_centers.push([cx, cz]);
                next_id += 1;
                added += 1;
            }
        }
    }
}
