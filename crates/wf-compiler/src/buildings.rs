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
