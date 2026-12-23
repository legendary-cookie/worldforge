use wf_ir::schema::RoadFeature;

pub fn build_road_and_water_meshes(roads: &[RoadFeature]) -> (Vec<[f32; 3]>, Vec<u32>) {
    let mut positions = Vec::new();
    let mut indices = Vec::new();
    for road in roads {
        let hw = road.width_m * 0.5;
        for win in road.points_xyz.windows(2) {
            let a = win[0];
            let b = win[1];
            let dx = (b[0] - a[0]) as f32;
            let dz = (b[2] - a[2]) as f32;
            let len = (dx * dx + dz * dz).sqrt().max(0.01);
            let nx = -dz / len * hw;
            let nz = dx / len * hw;
            let base = positions.len() as u32;
            positions.push([a[0] as f32 + nx, a[1] as f32 + 0.05, a[2] as f32 + nz]);
            positions.push([a[0] as f32 - nx, a[1] as f32 + 0.05, a[2] as f32 - nz]);
            positions.push([b[0] as f32 + nx, b[1] as f32 + 0.05, b[2] as f32 + nz]);
            positions.push([b[0] as f32 - nx, b[1] as f32 + 0.05, b[2] as f32 - nz]);
            indices.extend_from_slice(&[base, base + 1, base + 2, base + 2, base + 1, base + 3]);
        }
    }
    (positions, indices)
}
