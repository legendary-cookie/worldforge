use wf_ir::schema::{ScaleMode, TileVectors};

pub fn apply_scale_and_prune(vectors: &mut TileVectors, scale: ScaleMode) {
    if scale == ScaleMode::OneToOne {
        return;
    }
    let div = scale.divisor();
    vectors.roads.retain(|r| {
        matches!(
            r.class.as_str(),
            "motorway" | "motorway_link" | "trunk" | "trunk_link" | "primary" | "primary_link"
        )
    });
    for r in &mut vectors.roads {
        for pt in &mut r.points_xyz {
            pt[0] /= div;
            pt[2] /= div;
        }
    }
    for b in &mut vectors.buildings {
        for pt in &mut b.footprint_xy {
            pt[0] /= div;
            pt[1] /= div;
        }
    }
}
