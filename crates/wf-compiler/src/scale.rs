use wf_ir::schema::{ScaleMode, TileVectors};

pub fn apply_scale_and_prune(vectors: &mut TileVectors, scale: ScaleMode) {
    if scale == ScaleMode::OneToOne {
        return;
    }
    let div = scale.divisor();
    vectors.roads.retain(|r| match scale {
        ScaleMode::OneToFive => matches!(
            r.class.as_str(),
            "motorway"
                | "motorway_link"
                | "trunk"
                | "trunk_link"
                | "primary"
                | "primary_link"
                | "secondary"
                | "secondary_link"
                | "tertiary"
                | "tertiary_link"
        ),
        ScaleMode::OneToTen => matches!(
            r.class.as_str(),
            "motorway"
                | "motorway_link"
                | "trunk"
                | "trunk_link"
                | "primary"
                | "primary_link"
                | "secondary"
                | "secondary_link"
        ),
        ScaleMode::OneToNineteen => matches!(
            r.class.as_str(),
            "motorway" | "motorway_link" | "trunk" | "trunk_link" | "primary" | "primary_link"
        ),
        ScaleMode::OneToFifty | ScaleMode::OneToOneHundred | ScaleMode::OneToTwoHundredFifty => {
            matches!(
                r.class.as_str(),
                "motorway" | "motorway_link" | "trunk" | "trunk_link" | "primary"
            )
        }
        ScaleMode::OneToOne => true,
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
    for ea in &mut vectors.economy_admin {
        ea.x /= div;
        ea.y /= div;
    }
    for w in &mut vectors.water {
        for pt in &mut w.points_xy {
            pt[0] /= div;
            pt[1] /= div;
        }
    }
    for rail in &mut vectors.rails {
        for pt in &mut rail.points_xyz {
            pt[0] /= div;
            pt[2] /= div;
        }
    }
    for prop in &mut vectors.props {
        prop.x /= div;
        prop.z /= div;
        for pt in &mut prop.points_xy {
            pt[0] /= div;
            pt[1] /= div;
        }
    }
}
