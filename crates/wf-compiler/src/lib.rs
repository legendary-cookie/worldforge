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
                ..Default::default()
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
                ..Default::default()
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
                ..Default::default()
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
                ..Default::default()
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
                ..Default::default()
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
            ..Default::default()
        }];
        let mut buildings = vec![BuildingFeature {
            id: 1,
            height_m: 10.0,
            min_height_m: 0.0,
            ground_y: 0.0,
            floors: 3,
            roof_shape: "flat".to_string(),
            roof_color: "#555555".to_string(),
            material: "concrete".to_string(),
            use_kind: "yes".to_string(),
            landmark: false,
            footprint_xy: vec![[40.0, 1.0], [50.0, 1.0], [50.0, 11.0], [40.0, 11.0]],
            ..Default::default()
        }];
        clear_and_align_buildings(&roads, &mut buildings, 2.0);
        assert!(buildings[0].footprint_xy[0][1] >= 7.0);

        // Elevated building:part (min_height_m >= 5.5m skybridge) must NOT be displaced off its supports!
        let mut elevated = vec![BuildingFeature {
            id: 2,
            height_m: 40.0,
            min_height_m: 12.0,
            ground_y: 0.0,
            floors: 8,
            roof_shape: "flat".to_string(),
            roof_color: "#555555".to_string(),
            material: "glass".to_string(),
            use_kind: "yes".to_string(),
            landmark: false,
            footprint_xy: vec![[40.0, -4.0], [50.0, -4.0], [50.0, 4.0], [40.0, 4.0]],
            ..Default::default()
        }];
        clear_and_align_buildings(&roads, &mut elevated, 2.0);
        assert!((elevated[0].footprint_xy[0][1] - (-4.0)).abs() < 1e-6);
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
                    ..Default::default()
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
                    ..Default::default()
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
            origin_sw_lat: None,
            origin_sw_lon: None,
            projection_span_lon_deg: None,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![],
            build_generation_id: None,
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
            origin_sw_lat: None,
            origin_sw_lon: None,
            projection_span_lon_deg: None,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![],
            build_generation_id: None,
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
                        ..Default::default()
                    }],
                    buildings: vec![BuildingFeature {
                        id: 10,
                        height_m,
                        min_height_m: 0.0,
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
                        ..Default::default()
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
                is_tram: false,
            }],
            ..Default::default()
        };
        apply_scale_and_prune(&mut vectors, ScaleMode::OneToTen);
        assert!((vectors.rails[0].points_xyz[0][0] - 100.0).abs() < 1e-6);
        assert!((vectors.rails[0].points_xyz[0][2] - 200.0).abs() < 1e-6);
    }

    #[test]
    fn cache_invalidates_on_prop_move_and_missing_binary_rasters() {
        let dir = tempfile::tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 47.37,
            origin_lon: 8.54,
            origin_sw_lat: None,
            origin_sw_lon: None,
            projection_span_lon_deg: None,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![],
            build_generation_id: None,
        };
        let make_input = |prop_x: f64| {
            vec![TileInput {
                tile_id: "t+0000+0000".to_string(),
                rasters: TileRasters {
                    width: 4,
                    height: 4,
                    elevation_m: vec![10.0; 16],
                    landcover: vec![1; 16],
                    canopy_m: vec![5; 16],
                    environment_rgba: vec![100; 64],
                },
                vectors: TileVectors {
                    props: vec![wf_ir::schema::PropFeature {
                        id: 42,
                        kind: "sign".to_string(),
                        x: prop_x,
                        y: 10.0,
                        z: 20.0,
                        heading_rad: 0.5,
                        subkind: String::new(),
                        points_xy: Vec::new(),
                        z_layer: 0,
                    }],
                    ..Default::default()
                },
            }]
        };

        let r1 = compile_tiles_parallel(&ir_root, &manifest, make_input(1.0)).unwrap();
        assert_eq!(r1.compiled_count, 1);

        // Moving a prop from x=1 to x=2 MUST recompile and persist x=2
        let r2 = compile_tiles_parallel(&ir_root, &manifest, make_input(2.0)).unwrap();
        assert_eq!(r2.compiled_count, 1);
        assert_eq!(r2.skipped_count, 0);
        let stored = wf_ir::io::read_tile_vectors(&ir_root.join("tiles/t+0000+0000")).unwrap();
        assert!((stored.props[0].x - 2.0).abs() < 1e-6);

        // Removing elevation.f32, landcover.u8, or props.parquet MUST invalidate cache & restore them
        for missing_file in ["elevation.f32", "landcover.u8", "props.parquet"] {
            let p = ir_root.join("tiles/t+0000+0000").join(missing_file);
            std::fs::remove_file(&p).unwrap();
            let rebuild = compile_tiles_parallel(&ir_root, &manifest, make_input(2.0)).unwrap();
            assert_eq!(
                rebuild.compiled_count, 1,
                "missing {missing_file} should force recompile"
            );
            assert!(p.is_file(), "{missing_file} must be restored");
        }
    }

    #[test]
    fn compressed_mountain_terrain_scales_vertically_and_clamps_cliffs() {
        let dir = tempfile::tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 47.16,
            origin_lon: 9.555,
            origin_sw_lat: None,
            origin_sw_lon: None,
            projection_span_lon_deg: None,
            scale: ScaleMode::OneToFive,
            preset: DataPreset::Ultra,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![],
            build_generation_id: None,
        };
        // Simulate Liechtenstein Alpine relief: 2,122m elevation jump across a 4km compressed tile
        let w = 64u32;
        let h = 64u32;
        let mut elev = vec![0.0f32; (w * h) as usize];
        for row in 0..h {
            for col in 0..w {
                let cliff = if col >= w / 2 { 2122.0 } else { 0.0 };
                elev[(row * w + col) as usize] = cliff;
            }
        }
        let inputs = vec![TileInput {
            tile_id: "t+0000+0000".to_string(),
            rasters: TileRasters {
                width: w,
                height: h,
                elevation_m: elev,
                landcover: vec![1; (w * h) as usize],
                canopy_m: vec![6; (w * h) as usize],
                environment_rgba: vec![128; (w * h * 4) as usize],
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
                    points_xyz: vec![[500.0, 0.0, 2000.0], [1000.0, 2122.0, 2000.0]],
                    ..Default::default()
                }],
                ..Default::default()
            },
        }];

        compile_tiles_parallel(&ir_root, &manifest, inputs).unwrap();
        let rasters = wf_ir::io::read_tile_rasters(&ir_root.join("tiles/t+0000+0000")).unwrap();
        let vectors = wf_ir::io::read_tile_vectors(&ir_root.join("tiles/t+0000+0000")).unwrap();

        let min_e = rasters
            .elevation_m
            .iter()
            .copied()
            .fold(f32::INFINITY, f32::min);
        let max_e = rasters
            .elevation_m
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            max_e - min_e < 600.0,
            "1:5 vertical relief should compress 2122m cliff below 600m, got {}",
            max_e - min_e
        );

        let spacing = (4000.0 / (w - 1) as f64) as f32;
        let mut steep_pairs = 0usize;
        for row in 0..(h as usize) {
            for col in 0..(w as usize - 1) {
                let d = (rasters.elevation_m[row * (w as usize) + col + 1]
                    - rasters.elevation_m[row * (w as usize) + col])
                    .abs();
                if d > spacing {
                    steep_pairs += 1;
                }
            }
        }
        assert_eq!(steep_pairs, 0, "no terrain pairs should exceed 100% grade");

        let rpts = &vectors.roads[0].points_xyz;
        let horiz = (rpts[1][0] - rpts[0][0]).hypot(rpts[1][2] - rpts[0][2]);
        let grade = (rpts[1][1] - rpts[0][1]).abs() / horiz.max(1.0);
        assert!(grade <= 0.081, "road grade must stay <= 8%, got {grade}");
    }

    #[test]
    fn building_clearance_pushes_perpendicular_on_vertical_road() {
        // Vertical road along X = 50; building overlaps slightly on the -X side (x = 40..52)
        let roads = vec![RoadFeature {
            id: 1,
            class: "primary".to_string(),
            lanes: 2,
            width_m: 10.0,
            surface: "asphalt".to_string(),
            speed_kph: 50,
            z_layer: 0,
            oneway: false,
            points_xyz: vec![[50.0, 0.0, 0.0], [50.0, 0.0, 100.0]],
            ..Default::default()
        }];
        let mut buildings = vec![BuildingFeature {
            id: 1,
            height_m: 10.0,
            min_height_m: 0.0,
            ground_y: 0.0,
            floors: 3,
            roof_shape: "flat".to_string(),
            roof_color: "#555555".to_string(),
            material: "concrete".to_string(),
            use_kind: "yes".to_string(),
            landmark: false,
            footprint_xy: vec![[40.0, 40.0], [52.0, 40.0], [52.0, 50.0], [40.0, 50.0]],
            ..Default::default()
        }];
        clear_and_align_buildings(&roads, &mut buildings, 2.0);
        let max_x = buildings[0]
            .footprint_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(
            max_x <= 43.0 + 1e-6,
            "building should be pushed left (-X) away from road X=50, got max_x={max_x}"
        );
    }

    #[test]
    fn junction_clustering_detects_midway_t_junction() {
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
                points_xyz: vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [200.0, 0.0, 0.0]],
                ..Default::default()
            },
            RoadFeature {
                id: 2,
                class: "secondary".to_string(),
                lanes: 2,
                width_m: 6.0,
                surface: "asphalt".to_string(),
                speed_kph: 50,
                z_layer: 0,
                oneway: false,
                points_xyz: vec![[100.0, 0.0, 0.0], [100.0, 0.0, 100.0]],
                ..Default::default()
            },
        ];
        let junctions = cluster_junctions(&roads, 18.0);
        assert_eq!(junctions.len(), 1);
        assert_eq!(junctions[0].kind, wf_ir::schema::JunctionKind::ThreeWay);
    }

    #[test]
    fn junction_clustering_rejects_curved_road_and_parallel_dual_carriageway() {
        // (a) Single curved road with closely spaced 5m vertices must yield 0 junctions
        let curved = vec![RoadFeature {
            id: 1,
            class: "primary".to_string(),
            lanes: 2,
            width_m: 7.0,
            surface: "asphalt".to_string(),
            speed_kph: 60,
            z_layer: 0,
            oneway: false,
            points_xyz: vec![
                [0.0, 0.0, 0.0],
                [5.0, 0.0, 1.0],
                [10.0, 0.0, 3.0],
                [15.0, 0.0, 6.0],
                [20.0, 0.0, 10.0],
            ],
            ..Default::default()
        }];
        assert_eq!(
            cluster_junctions(&curved, 18.0).len(),
            0,
            "curved single road must produce 0 junctions"
        );

        // (b) Parallel dual-carriageway lanes 10m apart must yield 0 junctions
        let dual = vec![
            RoadFeature {
                id: 10,
                class: "motorway".to_string(),
                lanes: 2,
                width_m: 8.0,
                surface: "asphalt".to_string(),
                speed_kph: 120,
                z_layer: 0,
                oneway: true,
                points_xyz: vec![[0.0, 0.0, 0.0], [50.0, 0.0, 0.0], [100.0, 0.0, 0.0]],
                ..Default::default()
            },
            RoadFeature {
                id: 11,
                class: "motorway".to_string(),
                lanes: 2,
                width_m: 8.0,
                surface: "asphalt".to_string(),
                speed_kph: 120,
                z_layer: 0,
                oneway: true,
                points_xyz: vec![[100.0, 0.0, 10.0], [50.0, 0.0, 10.0], [0.0, 0.0, 10.0]],
                ..Default::default()
            },
        ];
        assert_eq!(
            cluster_junctions(&dual, 18.0).len(),
            0,
            "parallel dual carriageway 10m apart must produce 0 junctions"
        );

        // (c) Genuine 4-way crossing produces FourWay (not Roundabout)
        let cross = vec![
            RoadFeature {
                id: 20,
                class: "primary".to_string(),
                lanes: 2,
                width_m: 7.0,
                surface: "asphalt".to_string(),
                speed_kph: 50,
                z_layer: 0,
                oneway: false,
                points_xyz: vec![[0.0, 0.0, 50.0], [50.0, 0.0, 50.0], [100.0, 0.0, 50.0]],
                ..Default::default()
            },
            RoadFeature {
                id: 21,
                class: "secondary".to_string(),
                lanes: 2,
                width_m: 6.0,
                surface: "asphalt".to_string(),
                speed_kph: 50,
                z_layer: 0,
                oneway: false,
                points_xyz: vec![[50.0, 0.0, 0.0], [50.0, 0.0, 50.0], [50.0, 0.0, 100.0]],
                ..Default::default()
            },
        ];
        let j = cluster_junctions(&cross, 18.0);
        assert_eq!(j.len(), 1);
        assert_eq!(j[0].kind, wf_ir::schema::JunctionKind::FourWay);
    }

    #[test]
    fn multi_tile_border_edges_synchronize_without_cliff_steps() {
        let dir = tempfile::tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 52.52,
            origin_lon: 13.405,
            origin_sw_lat: None,
            origin_sw_lon: None,
            projection_span_lon_deg: None,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string(), "t+0001+0000".to_string()],
            attribution: vec![],
            build_generation_id: None,
        };
        let inputs = vec![
            TileInput {
                tile_id: "t+0000+0000".to_string(),
                rasters: TileRasters {
                    width: 4,
                    height: 4,
                    elevation_m: vec![10.0; 16],
                    landcover: vec![1; 16],
                    canopy_m: vec![4; 16],
                    environment_rgba: vec![128; 64],
                },
                vectors: TileVectors::default(),
            },
            TileInput {
                tile_id: "t+0001+0000".to_string(),
                rasters: TileRasters {
                    width: 4,
                    height: 4,
                    elevation_m: vec![30.0; 16],
                    landcover: vec![1; 16],
                    canopy_m: vec![4; 16],
                    environment_rgba: vec![128; 64],
                },
                vectors: TileVectors::default(),
            },
        ];
        compile_tiles_parallel(&ir_root, &manifest, inputs).unwrap();
        let left = wf_ir::io::read_tile_rasters(&ir_root.join("tiles/t+0000+0000")).unwrap();
        let right = wf_ir::io::read_tile_rasters(&ir_root.join("tiles/t+0001+0000")).unwrap();
        for r in 0..4usize {
            assert!(
                (left.elevation_m[r * 4 + 3] - right.elevation_m[r * 4]).abs() < 1e-4,
                "shared border seam mismatch at row {r}"
            );
            assert!((left.elevation_m[r * 4 + 3] - 20.0).abs() < 1e-4);
        }
    }

    #[test]
    fn rdp_3d_preserves_hillcrest_on_straight_road() {
        use super::smoothing::simplify_roads_rdp;
        let mut roads = vec![RoadFeature {
            id: 1,
            class: "primary".to_string(),
            lanes: 2,
            width_m: 7.0,
            surface: "asphalt".to_string(),
            speed_kph: 80,
            z_layer: 0,
            oneway: false,
            points_xyz: vec![[0.0, 0.0, 0.0], [50.0, 10.0, 0.0], [100.0, 0.0, 0.0]],
            ..Default::default()
        }];
        simplify_roads_rdp(&mut roads, 2.0);
        assert_eq!(
            roads[0].points_xyz.len(),
            3,
            "straight road hillcrest must be preserved by 3D RDP"
        );
    }

    #[test]
    fn tunnel_offsets_downward_and_reconcile_reclamps_grade() {
        let mut roads = vec![
            RoadFeature {
                id: 1,
                class: "motorway".to_string(),
                lanes: 2,
                width_m: 7.0,
                surface: "asphalt".to_string(),
                speed_kph: 100,
                z_layer: -1,
                oneway: true,
                points_xyz: vec![[0.0, 20.0, 0.0], [100.0, 20.0, 0.0]],
                ..Default::default()
            },
            RoadFeature {
                id: 2,
                class: "primary".to_string(),
                lanes: 2,
                width_m: 7.0,
                surface: "asphalt".to_string(),
                speed_kph: 60,
                z_layer: 0,
                oneway: false,
                points_xyz: vec![[0.0, 0.0, 0.0], [50.0, 0.0, 0.0]],
                ..Default::default()
            },
            RoadFeature {
                id: 3,
                class: "primary".to_string(),
                lanes: 2,
                width_m: 7.0,
                surface: "asphalt".to_string(),
                speed_kph: 60,
                z_layer: 0,
                oneway: false,
                points_xyz: vec![[0.0, 40.0, 0.0], [50.0, 40.0, 0.0]],
                ..Default::default()
            },
        ];
        smooth_and_clamp_roads(&mut roads, 0.08);
        assert!(
            (roads[0].points_xyz[0][1] - 15.0).abs() < 1e-4,
            "tunnel z_layer=-1 must lower road by -5m"
        );
        // After endpoint reconciliation at (0,0), grade across road 2 must still be <= 0.08
        let r2 = &roads[1].points_xyz;
        let g2 = (r2[1][1] - r2[0][1]).abs() / (r2[1][0] - r2[0][0]).hypot(r2[1][2] - r2[0][2]);
        assert!(
            g2 <= 0.0801,
            "post-reconciliation grade on road 2 must stay <= 8%, got {g2}"
        );
    }

    #[test]
    fn carve_roadbeds_uses_smooth_cosine_embankment_apron() {
        use super::smoothing::carve_roadbeds_into_dem;
        let w = 21u32;
        let h = 21u32;
        let mut rasters = TileRasters {
            width: w,
            height: h,
            elevation_m: vec![100.0; (w * h) as usize],
            landcover: vec![1; (w * h) as usize],
            canopy_m: vec![0; (w * h) as usize],
            environment_rgba: vec![0; (w * h * 4) as usize],
        };
        let roads = vec![RoadFeature {
            id: 1,
            class: "primary".to_string(),
            lanes: 2,
            width_m: 10.0,
            surface: "asphalt".to_string(),
            speed_kph: 60,
            z_layer: 0,
            oneway: false,
            points_xyz: vec![[0.0, 0.0, 100.0], [200.0, 0.0, 100.0]],
            ..Default::default()
        }];
        carve_roadbeds_into_dem(&mut rasters, &roads, 200.0);
        // Row 10 is road centerline (z=100), cell_m=10, apron=20m -> row 11 is halfway down cosine apron
        let center = rasters.elevation_m[10 * 21 + 10];
        let apron_mid = rasters.elevation_m[11 * 21 + 10];
        let far = rasters.elevation_m[15 * 21 + 10];
        assert!(
            center.abs() < 1e-3,
            "road center carved to 0.0, got {center}"
        );
        assert!(
            apron_mid > 1.0 && apron_mid < 99.0,
            "embankment apron must feather smoothly instead of 90-degree step, got {apron_mid}"
        );
        assert!(
            (far - 100.0).abs() < 1e-3,
            "far terrain untouched, got {far}"
        );
    }

    #[test]
    fn compile_tiles_parallel_cancellable_aborts_and_cleans_stage() {
        use super::pipeline::compile_tiles_parallel_cancellable;
        use std::sync::atomic::AtomicBool;
        let dir = tempfile::tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 52.52,
            origin_lon: 13.405,
            origin_sw_lat: None,
            origin_sw_lon: None,
            projection_span_lon_deg: None,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![],
            build_generation_id: None,
        };
        let inputs = vec![TileInput {
            tile_id: "t+0000+0000".to_string(),
            rasters: TileRasters {
                width: 4,
                height: 4,
                elevation_m: vec![10.0; 16],
                landcover: vec![1; 16],
                canopy_m: vec![0; 16],
                environment_rgba: vec![128; 64],
            },
            vectors: TileVectors::default(),
        }];
        let cancel = AtomicBool::new(true);
        let res = compile_tiles_parallel_cancellable(&ir_root, &manifest, inputs, Some(&cancel));
        assert!(res.is_err(), "cancelled compile must return an error");
        assert!(
            !ir_root.join("manifest.json").exists(),
            "cancelled compile must not publish manifest"
        );
        let leftover_stages: Vec<_> = std::fs::read_dir(&ir_root)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".staging_batch")
            })
            .collect();
        assert!(
            leftover_stages.is_empty(),
            "cancelled compile must remove .staging_batch directory"
        );
    }

    #[test]
    fn cache_invalidates_on_v0180_destination_turn_lanes_and_is_tram() {
        use super::pipeline::compute_tile_input_hash;
        let base_input = TileInput {
            tile_id: "t+0000+0000".to_string(),
            rasters: TileRasters {
                width: 4,
                height: 4,
                elevation_m: vec![10.0; 16],
                landcover: vec![1; 16],
                canopy_m: vec![0; 16],
                environment_rgba: vec![128; 64],
            },
            vectors: TileVectors {
                roads: vec![RoadFeature {
                    id: 1,
                    class: "motorway".to_string(),
                    lanes: 2,
                    width_m: 10.0,
                    surface: "asphalt".to_string(),
                    speed_kph: 100,
                    z_layer: 0,
                    oneway: true,
                    points_xyz: vec![[0.0, 10.0, 0.0], [100.0, 10.0, 0.0]],
                    destination: "Berlin".to_string(),
                    turn_lanes: "left|through".to_string(),
                    ..Default::default()
                }],
                rails: vec![wf_ir::schema::RailFeature {
                    id: 2,
                    electrified: true,
                    z_layer: 0,
                    points_xyz: vec![[0.0, 10.0, 20.0], [100.0, 10.0, 20.0]],
                    is_tram: false,
                }],
                ..Default::default()
            },
        };
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 52.52,
            origin_lon: 13.405,
            origin_sw_lat: None,
            origin_sw_lon: None,
            projection_span_lon_deg: None,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![],
            build_generation_id: None,
        };
        let h0 = compute_tile_input_hash(&manifest, &base_input);

        let mut mod_dest = base_input.clone();
        mod_dest.vectors.roads[0].destination = "Munich".to_string();
        assert_ne!(h0, compute_tile_input_hash(&manifest, &mod_dest));

        let mut mod_turns = base_input.clone();
        mod_turns.vectors.roads[0].turn_lanes = "left|through|right".to_string();
        assert_ne!(h0, compute_tile_input_hash(&manifest, &mod_turns));

        let mut mod_tram = base_input.clone();
        mod_tram.vectors.rails[0].is_tram = true;
        assert_ne!(h0, compute_tile_input_hash(&manifest, &mod_tram));
    }

    #[test]
    fn preexisting_publish_marker_survives_failed_rebuild_and_forces_clean_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 52.52,
            origin_lon: 13.405,
            origin_sw_lat: None,
            origin_sw_lon: None,
            projection_span_lon_deg: None,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Fast,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![],
            build_generation_id: Some("gen_clean".to_string()),
        };
        let make_inputs = || {
            vec![TileInput {
                tile_id: "t+0000+0000".to_string(),
                rasters: TileRasters {
                    width: 4,
                    height: 4,
                    elevation_m: vec![10.0; 16],
                    landcover: vec![1; 16],
                    canopy_m: vec![0; 16],
                    environment_rgba: vec![128; 64],
                },
                vectors: TileVectors::default(),
            }]
        };
        // 1. Clean initial publish creates & clears `.publish_in_progress`
        let s1 = compile_tiles_parallel(&ir_root, &manifest, make_inputs()).unwrap();
        assert_eq!(s1.compiled_count, 1);
        let marker = ir_root.join(crate::pipeline::PUBLISH_IN_PROGRESS_MARKER);
        assert!(!marker.exists());

        // 2. Simulate a pre-existing crash marker, then run a rebuild that fails during manifest
        //    swap (by placing a directory at manifest.json) — marker MUST survive rollback!
        std::fs::write(&marker, "nonce=prior_crash\n").unwrap();
        let manifest_path = ir_root.join("manifest.json");
        std::fs::remove_file(&manifest_path).unwrap();
        std::fs::create_dir(&manifest_path).unwrap();
        let failed = compile_tiles_parallel(&ir_root, &manifest, make_inputs());
        assert!(failed.is_err());
        assert!(
            marker.exists(),
            "Pre-existing interruption marker MUST survive a failed rebuild rollback (Pass-6 P1-02)"
        );

        // 3. Remove the blocking directory and run a clean rebuild -> forces recompilation (0 skipped!)
        //    and removes `.publish_in_progress` only after full clean publication!
        std::fs::remove_dir(&manifest_path).unwrap();
        let s2 = compile_tiles_parallel(&ir_root, &manifest, make_inputs()).unwrap();
        assert_eq!(s2.compiled_count, 1);
        assert_eq!(s2.skipped_count, 0);
        assert!(!marker.exists());
    }
}
