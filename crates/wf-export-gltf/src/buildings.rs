use earcutr::earcut;
use wf_ir::schema::BuildingFeature;

pub fn build_building_meshes(buildings: &[BuildingFeature]) -> (Vec<[f32; 3]>, Vec<u32>) {
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    for b in buildings {
        if b.footprint_xy.len() < 3 {
            continue;
        }
        let mut flat = Vec::with_capacity(b.footprint_xy.len() * 2);
        for pt in &b.footprint_xy {
            flat.push(pt[0]);
            flat.push(pt[1]);
        }
        let Ok(roof_tris) = earcut(&flat, &[], 2) else {
            continue;
        };
        let base = positions.len() as u32;
        for pt in &b.footprint_xy {
            positions.push([pt[0] as f32, b.height_m, pt[1] as f32]);
        }
        for idx in roof_tris {
            indices.push(base + idx as u32);
        }
    }
    (positions, indices)
}
