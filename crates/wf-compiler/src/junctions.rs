use rstar::{AABB, PointDistance, RTree, RTreeObject};
use std::collections::HashMap;
use wf_ir::schema::{JunctionFeature, JunctionKind, RoadFeature};

#[derive(Clone)]
struct VertexRef {
    idx: usize,
    road_id: u64,
    is_interior: bool,
    x: f64,
    y: f64,
    z: f64,
    z_layer: i8,
    angles: Vec<f64>,
}

impl RTreeObject for VertexRef {
    type Envelope = AABB<[f64; 2]>;
    fn envelope(&self) -> Self::Envelope {
        AABB::from_point([self.x, self.y])
    }
}

impl PointDistance for VertexRef {
    fn distance_2(&self, point: &[f64; 2]) -> f64 {
        (self.x - point[0]).powi(2) + (self.y - point[1]).powi(2)
    }
}

pub fn cluster_junctions(roads: &[RoadFeature], radius_m: f64) -> Vec<JunctionFeature> {
    let mut verts = Vec::new();
    for road in roads {
        let n = road.points_xyz.len();
        if n < 2 {
            continue;
        }
        for i in 0..n {
            let p = road.points_xyz[i];
            let mut angles = Vec::with_capacity(2);
            if i > 0 {
                let prev = road.points_xyz[i - 1];
                angles.push((prev[2] - p[2]).atan2(prev[0] - p[0]));
            }
            if i + 1 < n {
                let next = road.points_xyz[i + 1];
                angles.push((next[2] - p[2]).atan2(next[0] - p[0]));
            }
            verts.push(VertexRef {
                idx: verts.len(),
                road_id: road.id,
                is_interior: i > 0 && i + 1 < n,
                x: p[0],
                y: p[2],
                z: p[1],
                z_layer: road.z_layer,
                angles,
            });
        }
    }

    let tree = RTree::bulk_load(verts.clone());
    let mut visited = vec![false; verts.len()];
    let mut out = Vec::new();
    let r2 = radius_m * radius_m;

    for v in &verts {
        if visited[v.idx] {
            continue;
        }
        let nearby: Vec<&VertexRef> = tree
            .locate_within_distance([v.x, v.y], r2)
            .filter(|item| !visited[item.idx] && item.z_layer == v.z_layer)
            .collect();

        // Keep at most ONE vertex per distinct road_id (the closest to the seed vertex)
        // so closely spaced polyline vertices along a curve never inflate degree counts.
        let mut best_by_road: HashMap<u64, (&VertexRef, f64)> = HashMap::new();
        for item in &nearby {
            let d2 = (item.x - v.x).powi(2) + (item.y - v.y).powi(2);
            match best_by_road.get(&item.road_id) {
                Some(&(_, cur_d2)) if cur_d2 <= d2 => {}
                _ => {
                    best_by_road.insert(item.road_id, (*item, d2));
                }
            }
        }

        let distinct_roads = best_by_road.len();
        if distinct_roads < 2 {
            continue;
        }

        // Check genuine connectivity: require either 3+ distinct roads meeting at the cluster,
        // or an endpoint-to-interior T-junction / interior-to-interior 4-way crossing whose
        // closest vertices actually meet closely (<= min(radius_m, 6.0m) for interior-interior,
        // preventing parallel dual carriageways 10m apart from becoming fake crossings).
        let reps: Vec<&VertexRef> = best_by_road.values().map(|(r, _)| *r).collect();
        let has_interior = reps.iter().any(|r| r.is_interior);
        let max_rep_d2 = reps
            .iter()
            .map(|r| (r.x - v.x).powi(2) + (r.y - v.y).powi(2))
            .fold(0.0f64, f64::max);

        if distinct_roads == 2 {
            let both_interior = reps.iter().all(|r| r.is_interior);
            let close_threshold = if both_interior {
                radius_m.min(6.0)
            } else {
                radius_m
            };
            if !has_interior || max_rep_d2 > close_threshold * close_threshold {
                continue;
            }
        }

        let mut angles = Vec::new();
        for item in &reps {
            angles.extend_from_slice(&item.angles);
        }
        let branch_degree = angles.len();
        if branch_degree < 3 {
            continue;
        }

        // For 2-road endpoint-to-interior T-junction, reject nearly collinear parallel continuations
        let mut sx = 0.0;
        let mut sy = 0.0;
        let mut sz = 0.0;
        for item in &reps {
            sx += item.x;
            sy += item.y;
            sz += item.z;
        }
        // Mark all clustered vertices visited so the same intersection isn't emitted twice
        for item in &nearby {
            visited[item.idx] = true;
        }
        angles.sort_by(|a, b| a.total_cmp(b));
        let count = reps.len() as f64;
        let kind = if distinct_roads >= 4 && branch_degree >= 5 {
            JunctionKind::Roundabout
        } else if branch_degree >= 4 {
            JunctionKind::FourWay
        } else {
            JunctionKind::ThreeWay
        };
        out.push(JunctionFeature {
            id: (out.len() + 1) as u64,
            kind,
            x: sx / count,
            y: sz / count,
            z: sy / count,
            edge_angles_rad: angles,
        });
    }
    out
}
