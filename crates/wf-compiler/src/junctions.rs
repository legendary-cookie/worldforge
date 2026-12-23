use rstar::{AABB, PointDistance, RTree, RTreeObject};
use wf_ir::schema::{JunctionFeature, JunctionKind, RoadFeature};

#[derive(Clone)]
struct Endpoint {
    idx: usize,
    x: f64,
    y: f64,
    z: f64,
    z_layer: i8,
    angle: f64,
}

impl RTreeObject for Endpoint {
    type Envelope = AABB<[f64; 2]>;
    fn envelope(&self) -> Self::Envelope {
        AABB::from_point([self.x, self.y])
    }
}

impl PointDistance for Endpoint {
    fn distance_2(&self, point: &[f64; 2]) -> f64 {
        (self.x - point[0]).powi(2) + (self.y - point[1]).powi(2)
    }
}

pub fn cluster_junctions(roads: &[RoadFeature], radius_m: f64) -> Vec<JunctionFeature> {
    let mut endpoints = Vec::new();
    for road in roads {
        if road.points_xyz.len() < 2 {
            continue;
        }
        let a = road.points_xyz[0];
        let b = road.points_xyz[1];
        endpoints.push(Endpoint {
            idx: endpoints.len(),
            x: a[0],
            y: a[2],
            z: a[1],
            z_layer: road.z_layer,
            angle: (b[2] - a[2]).atan2(b[0] - a[0]),
        });
        let n = road.points_xyz.len();
        let c = road.points_xyz[n - 2];
        let d = road.points_xyz[n - 1];
        endpoints.push(Endpoint {
            idx: endpoints.len(),
            x: d[0],
            y: d[2],
            z: d[1],
            z_layer: road.z_layer,
            angle: (c[2] - d[2]).atan2(c[0] - d[0]),
        });
    }

    let tree = RTree::bulk_load(endpoints.clone());
    let mut visited = vec![false; endpoints.len()];
    let mut out = Vec::new();
    let r2 = radius_m * radius_m;

    for (idx, ep) in endpoints.iter().enumerate() {
        if visited[idx] {
            continue;
        }
        let nearby: Vec<&Endpoint> = tree
            .locate_within_distance([ep.x, ep.y], r2)
            .filter(|item| !visited[item.idx] && item.z_layer == ep.z_layer)
            .collect();
        if nearby.len() >= 3 {
            let mut sx = 0.0;
            let mut sy = 0.0;
            let mut sz = 0.0;
            let mut angles = Vec::with_capacity(nearby.len());
            for item in &nearby {
                sx += item.x;
                sy += item.y;
                sz += item.z;
                angles.push(item.angle);
                visited[item.idx] = true;
            }
            angles.sort_by(|a, b| a.total_cmp(b));
            let count = nearby.len() as f64;
            let kind = match nearby.len() {
                3 => JunctionKind::ThreeWay,
                4 => JunctionKind::FourWay,
                _ => JunctionKind::Roundabout,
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
    }
    out
}
