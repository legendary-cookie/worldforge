pub mod buildings;
pub mod junctions;
pub mod pipeline;
pub mod scale;
pub mod smoothing;

#[cfg(test)]
mod tests {
    use super::buildings::clear_and_align_buildings;
    use super::junctions::cluster_junctions;
    use super::pipeline::{TileInput, compile_tiles_parallel};
    use super::scale::apply_scale_and_prune;
    use super::smoothing::smooth_and_clamp_roads;
    use wf_ir::schema::{
        BuildingFeature, DataPreset, RoadFeature, ScaleMode, TileRasters, TileVectors,
        WorldManifest,
    };

    #[test]
    fn road_smoothing_clamps_grades_and_elevates_bridges() {
        let mut roads = vec![
            RoadFeature {
                id: 1,
                class: "primary".to_string(),
                lanes: 2,
                width_m: 7.0,
                surface: "asphalt".to_string(),
                speed_kph: 80,
                z_layer: 0,
                oneway: false,
                points_xyz: vec![[0.0, 0.0, 0.0], [100.0, 50.0, 0.0]],
            },
            RoadFeature {
                id: 2,
                class: "motorway".to_string(),
                lanes: 2,
                width_m: 8.5,
                surface: "asphalt".to_string(),
                speed_kph: 120,
                z_layer: 1,
                oneway: true,
                points_xyz: vec![[0.0, 10.0, 0.0], [100.0, 10.0, 0.0]],
            },
        ];
        smooth_and_clamp_roads(&mut roads, 0.08);
        assert!((roads[0].points_xyz[1][1] - 8.0).abs() < 1e-4);
        assert!((roads[1].points_xyz[0][1] - 16.0).abs() < 1e-4);
    }

    #[test]
    fn junction_clustering_merges_nearby_intersections() {
        let roads = vec![
            RoadFeature {
                id: 1,
                class: "primary".to_string(),
                lanes: 2,
                width_m: 7.0,
                surface: "asphalt".to_string(),
                speed_kph: 50,
                z_layer: 0,
                oneway: false,
                points_xyz: vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]],
            },
            RoadFeature {
                id: 2,
                class: "primary".to_string(),
                lanes: 2,
                width_m: 7.0,
                surface: "asphalt".to_string(),
                speed_kph: 50,
                z_layer: 0,
                oneway: false,
                points_xyz: vec![[105.0, 0.0, 2.0], [105.0, 0.0, 100.0]],
            },
            RoadFeature {
                id: 3,
                class: "secondary".to_string(),
                lanes: 2,
                width_m: 6.0,
                surface: "asphalt".to_string(),
                speed_kph: 50,
                z_layer: 0,
                oneway: false,
                points_xyz: vec![[102.0, 0.0, -100.0], [102.0, 0.0, 0.0]],
            },
        ];
        let junctions = cluster_junctions(&roads, 18.0);
        assert_eq!(junctions.len(), 1);
    }

    #[test]
    fn building_clearance_nudges_overlapping_building_off_road() {
        let roads = vec![RoadFeature {
            id: 1,
            class: "primary".to_string(),
            lanes: 2,
            width_m: 10.0,
            surface: "asphalt".to_string(),
            speed_kph: 50,
            z_layer: 0,
            oneway: false,
            points_xyz: vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]],
        }];
        let mut buildings = vec![BuildingFeature {
            id: 1,
            height_m: 10.0,
            ground_y: 0.0,
            floors: 3,
            roof_shape: "flat".to_string(),
            roof_color: "#555555".to_string(),
            material: "concrete".to_string(),
            use_kind: "yes".to_string(),
            landmark: false,
            footprint_xy: vec![[40.0, 1.0], [50.0, 1.0], [50.0, 11.0], [40.0, 11.0]],
        }];
        clear_and_align_buildings(&roads, &mut buildings, 2.0);
        assert!(buildings[0].footprint_xy[0][1] >= 7.0);
    }

    #[test]
    fn compressed_scale_prunes_residential_roads() {
        let mut vectors = TileVectors {
            roads: vec![
                RoadFeature {
                    id: 1,
                    class: "motorway".to_string(),
                    lanes: 2,
                    width_m: 8.5,
                    surface: "asphalt".to_string(),
                    speed_kph: 120,
                    z_layer: 0,
                    oneway: true,
                    points_xyz: vec![[0.0, 0.0, 0.0], [1000.0, 0.0, 0.0]],
                },
                RoadFeature {
                    id: 2,
                    class: "residential".to_string(),
                    lanes: 2,
                    width_m: 6.0,
                    surface: "asphalt".to_string(),
                    speed_kph: 30,
                    z_layer: 0,
                    oneway: false,
                    points_xyz: vec![[0.0, 0.0, 10.0], [100.0, 0.0, 10.0]],
                },
            ],
            ..Default::default()
        };
        apply_scale_and_prune(&mut vectors, ScaleMode::OneToNineteen);
        assert_eq!(vectors.roads.len(), 1);
        assert_eq!(vectors.roads[0].class, "motorway");
    }

    #[test]
    fn parallel_pipeline_compiles_and_skips_cached_tiles() {
        let dir = tempfile::tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 52.52,
            origin_lon: 13.405,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![],
        };
        let inputs = vec![TileInput {
            tile_id: "t+0000+0000".to_string(),
            rasters: TileRasters {
                width: 4,
                height: 4,
                elevation_m: vec![0.0; 16],
                landcover: vec![1; 16],
                canopy_m: vec![5; 16],
                environment_rgba: vec![100; 64],
            },
            vectors: TileVectors::default(),
        }];
        let first = compile_tiles_parallel(&ir_root, &manifest, inputs.clone()).unwrap();
        assert_eq!(first.compiled_count, 1);
        let second = compile_tiles_parallel(&ir_root, &manifest, inputs).unwrap();
        assert_eq!(second.skipped_count, 1);
    }

    #[test]
    fn cache_invalidates_on_building_height_middle_road_vertex_and_missing_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 47.37,
            origin_lon: 8.54,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![],
        };
        let make_input = |height_m: f32, mid_x: f64| {
            vec![TileInput {
                tile_id: "t+0000+0000".to_string(),
                rasters: TileRasters {
                    width: 4,
                    height: 4,
                    elevation_m: vec![0.0; 16],
                    landcover: vec![1; 16],
                    canopy_m: vec![5; 16],
                    environment_rgba: vec![100; 64],
                },
                vectors: TileVectors {
                    roads: vec![RoadFeature {
                        id: 1,
                        class: "primary".to_string(),
                        lanes: 2,
                        width_m: 7.0,
                        surface: "asphalt".to_string(),
                        speed_kph: 60,
                        z_layer: 0,
                        oneway: false,
                        points_xyz: vec![
                            [100.0, 0.0, 100.0],
                            [mid_x, 0.0, 500.0],
                            [900.0, 0.0, 900.0],
                        ],
                    }],
                    buildings: vec![BuildingFeature {
                        id: 10,
                        height_m,
                        ground_y: 0.0,
                        floors: 4,
                        roof_shape: "flat".to_string(),
                        roof_color: "#666666".to_string(),
                        material: "concrete".to_string(),
                        use_kind: "yes".to_string(),
                        landmark: false,
                        footprint_xy: vec![
                            [200.0, 200.0],
                            [220.0, 200.0],
                            [220.0, 220.0],
                            [200.0, 220.0],
                        ],
                    }],
                    ..Default::default()
                },
            }]
        };

        let r1 = compile_tiles_parallel(&ir_root, &manifest, make_input(12.0, 500.0)).unwrap();
        assert_eq!(r1.compiled_count, 1);

        // Changing building height from 12m -> 32m MUST invalidate cache and persist 32m
        let r2 = compile_tiles_parallel(&ir_root, &manifest, make_input(32.0, 500.0)).unwrap();
        assert_eq!(r2.compiled_count, 1);
        assert_eq!(r2.skipped_count, 0);
        let stored = wf_ir::io::read_tile_vectors(&ir_root.join("tiles/t+0000+0000")).unwrap();
        assert!((stored.buildings[0].height_m - 32.0).abs() < 1e-3);

        // Changing only middle road vertex MUST invalidate cache
        let r3 = compile_tiles_parallel(&ir_root, &manifest, make_input(32.0, 620.0)).unwrap();
        assert_eq!(r3.compiled_count, 1);

        // Deleting a sidecar Parquet file MUST invalidate cache
        std::fs::remove_file(ir_root.join("tiles/t+0000+0000/buildings.parquet")).unwrap();
        let r4 = compile_tiles_parallel(&ir_root, &manifest, make_input(32.0, 620.0)).unwrap();
        assert_eq!(r4.compiled_count, 1);
    }

    #[test]
    fn compressed_scale_scales_rails_alongside_roads() {
        let mut vectors = TileVectors {
            rails: vec![wf_ir::schema::RailFeature {
                id: 7,
                electrified: true,
                z_layer: 0,
                points_xyz: vec![[1000.0, 5.0, 2000.0], [3000.0, 5.0, 4000.0]],
            }],
            ..Default::default()
        };
        apply_scale_and_prune(&mut vectors, ScaleMode::OneToTen);
        assert!((vectors.rails[0].points_xyz[0][0] - 100.0).abs() < 1e-6);
        assert!((vectors.rails[0].points_xyz[0][2] - 200.0).abs() < 1e-6);
    }
}
