pub mod buildings;
pub mod glb;
pub mod roads;
pub mod terrain;

pub use glb::{GlbExportOptions, LodLevel, export_tile_glb, export_tile_glb_bytes};

#[cfg(test)]
mod tests {
    use super::terrain::build_terrain_mesh;
    use super::{GlbExportOptions, LodLevel, export_tile_glb};
    use gltf::Gltf;
    use tempfile::tempdir;
    use wf_ir::io::{write_manifest, write_tile_rasters, write_tile_vectors};
    use wf_ir::schema::{
        AttributionEntry, BuildingFeature, DataPreset, RoadFeature, ScaleMode, TileRasters,
        TileVectors, WorldManifest,
    };

    #[test]
    fn exports_valid_glb_with_terrain_roads_and_buildings() {
        let dir = tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 52.52,
            origin_lon: 13.405,
            origin_sw_lat: None,
            origin_sw_lon: None,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![AttributionEntry {
                dataset: "OpenStreetMap".to_string(),
                license: "ODbL".to_string(),
                non_commercial: false,
            }],
        };
        write_manifest(&ir_root, &manifest).unwrap();
        let tile_dir = ir_root.join("tiles/t+0000+0000");
        let rasters = TileRasters {
            width: 4,
            height: 4,
            elevation_m: vec![5.0; 16],
            landcover: vec![1; 16],
            canopy_m: vec![0; 16],
            environment_rgba: vec![120; 64],
        };
        write_tile_rasters(&tile_dir, &rasters).unwrap();
        write_tile_vectors(
            &tile_dir,
            &TileVectors {
                roads: vec![RoadFeature {
                    id: 1,
                    class: "primary".to_string(),
                    lanes: 2,
                    width_m: 7.0,
                    surface: "asphalt".to_string(),
                    speed_kph: 50,
                    z_layer: 0,
                    oneway: false,
                    points_xyz: vec![[0.0, 5.0, 0.0], [100.0, 5.0, 0.0]],
                }],
                rails: vec![wf_ir::schema::RailFeature {
                    id: 3,
                    electrified: true,
                    z_layer: 0,
                    points_xyz: vec![[0.0, 5.0, 50.0], [100.0, 5.0, 50.0]],
                }],
                water: vec![wf_ir::schema::WaterFeature {
                    id: 4,
                    is_polygon: true,
                    width_m: 10.0,
                    points_xy: vec![[50.0, 50.0], [90.0, 50.0], [90.0, 90.0], [50.0, 90.0]],
                }],
                buildings: vec![BuildingFeature {
                    id: 2,
                    height_m: 12.0,
                    ground_y: 0.0,
                    floors: 4,
                    roof_shape: "gabled".to_string(),
                    roof_color: "#8b4513".to_string(),
                    material: "brick".to_string(),
                    use_kind: "residential".to_string(),
                    landmark: false,
                    footprint_xy: vec![[20.0, 20.0], [30.0, 20.0], [30.0, 30.0], [20.0, 30.0]],
                }],
                ..Default::default()
            },
        )
        .unwrap();

        let (lod0_pos, _) = build_terrain_mesh(&rasters, 4000.0, LodLevel::Lod0);
        let (lod1_pos, _) = build_terrain_mesh(&rasters, 4000.0, LodLevel::Lod1);
        assert!(lod1_pos.len() < lod0_pos.len());

        let out_glb = dir.path().join("out/tile.glb");
        export_tile_glb(
            &ir_root,
            "t+0000+0000",
            &out_glb,
            GlbExportOptions {
                lod: LodLevel::Lod0,
            },
        )
        .unwrap();

        let bytes = std::fs::read(&out_glb).unwrap();
        let parsed = Gltf::from_slice(&bytes).unwrap();
        let meshes: Vec<_> = parsed.meshes().collect();
        assert!(!meshes.is_empty());
        // terrain + water + roads + rails + buildings = 5 primitives
        assert_eq!(meshes[0].primitives().count(), 5);
        assert!(parsed.default_scene().is_some());
        assert!(dir.path().join("out/ATTRIBUTION.txt").exists());
        let (mem_bytes, _) = super::export_tile_glb_bytes(
            &ir_root,
            "t+0000+0000",
            GlbExportOptions {
                lod: LodLevel::Lod0,
            },
        )
        .unwrap();
        assert_eq!(mem_bytes, bytes);
    }
}
