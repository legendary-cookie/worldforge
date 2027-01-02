pub mod buildings;
pub mod glb;
pub mod roads;
pub mod terrain;
pub mod textures;

pub use glb::{
    GlbExportOptions, LodLevel, export_stitched_world_glb_bytes, export_tile_glb,
    export_tile_glb_bytes,
};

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
            projection_span_lon_deg: None,
            scale: ScaleMode::OneToOne,
            preset: DataPreset::Balanced,
            tile_size_m: 4000.0,
            tiles: vec!["t+0000+0000".to_string()],
            attribution: vec![AttributionEntry {
                dataset: "OpenStreetMap".to_string(),
                license: "ODbL".to_string(),
                non_commercial: false,
            }],
            build_generation_id: None,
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
                    ..Default::default()
                }],
                rails: vec![wf_ir::schema::RailFeature {
                    id: 3,
                    electrified: true,
                    z_layer: 0,
                    points_xyz: vec![[0.0, 5.0, 50.0], [100.0, 5.0, 50.0]],
                    is_tram: false,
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
                    min_height_m: 0.0,
                    ground_y: 0.0,
                    floors: 4,
                    roof_shape: "gabled".to_string(),
                    roof_color: "#8b4513".to_string(),
                    material: "brick".to_string(),
                    use_kind: "residential".to_string(),
                    landmark: false,
                    footprint_xy: vec![[20.0, 20.0], [30.0, 20.0], [30.0, 30.0], [20.0, 30.0]],
                    ..Default::default()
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
        let nodes: Vec<_> = parsed.nodes().collect();
        let node_names: Vec<_> = nodes.iter().filter_map(|n| n.name()).collect();
        // terrain + water + roads + rails + buildings = 5 named scene nodes
        assert_eq!(
            node_names,
            vec!["terrain", "water", "roads", "rails", "buildings"]
        );
        for node in &nodes {
            let mesh = node.mesh().unwrap();
            let prims: Vec<_> = mesh.primitives().collect();
            assert!(!prims.is_empty());
            if node.name() == Some("buildings") {
                assert_eq!(
                    prims.len(),
                    2,
                    "buildings mesh must split walls (facade texture) and roofs (shingle texture)"
                );
            }
            for prim in prims {
                assert!(
                    prim.get(&gltf::Semantic::Normals).is_some(),
                    "node {:?} must emit NORMAL attribute",
                    node.name()
                );
                assert!(
                    prim.get(&gltf::Semantic::TexCoords(0)).is_some(),
                    "node {:?} must emit TEXCOORD_0 UVs",
                    node.name()
                );
                assert!(
                    prim.material()
                        .pbr_metallic_roughness()
                        .base_color_texture()
                        .is_some(),
                    "node {:?} material must embed a procedural PBR baseColorTexture",
                    node.name()
                );
                if node.name() == Some("terrain") {
                    assert!(
                        prim.get(&gltf::Semantic::Colors(0)).is_some(),
                        "terrain must emit COLOR_0 vertex colors"
                    );
                }
            }
        }
        assert_eq!(parsed.samplers().count(), 1);
        assert_eq!(parsed.images().count(), 6);
        assert_eq!(parsed.textures().count(), 6);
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

    #[test]
    fn exports_stitched_multi_tile_world_glb() {
        let dir = tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let tiles = vec!["t+0000+0000".to_string(), "t+0001+0000".to_string()];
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
            tiles: tiles.clone(),
            attribution: vec![],
            build_generation_id: None,
        };
        write_manifest(&ir_root, &manifest).unwrap();
        for tid in &tiles {
            let td = ir_root.join("tiles").join(tid);
            write_tile_rasters(
                &td,
                &TileRasters {
                    width: 4,
                    height: 4,
                    elevation_m: vec![10.0; 16],
                    landcover: vec![2; 16],
                    canopy_m: vec![0; 16],
                    environment_rgba: vec![120; 64],
                },
            )
            .unwrap();
            write_tile_vectors(&td, &TileVectors::default()).unwrap();
        }
        let (glb, _) = super::export_stitched_world_glb_bytes(
            &ir_root,
            GlbExportOptions {
                lod: LodLevel::Lod0,
            },
        )
        .unwrap();
        let parsed = Gltf::from_slice(&glb).unwrap();
        let terrain_node = parsed
            .nodes()
            .find(|n| n.name() == Some("terrain"))
            .unwrap();
        let prim = terrain_node.mesh().unwrap().primitives().next().unwrap();
        let pos_acc = prim.get(&gltf::Semantic::Positions).unwrap();
        assert_eq!(pos_acc.count(), 32, "2 stitched 4x4 tiles = 32 vertices");
        let max_x = pos_acc.max().unwrap().as_array().unwrap()[0]
            .as_f64()
            .unwrap();
        assert!(max_x > 7900.0, "stitched X must span 8000m, got {max_x}");
    }

    #[test]
    fn lod1_even_grid_96x96_reaches_exact_tile_boundary() {
        let rasters = TileRasters {
            width: 96,
            height: 96,
            elevation_m: vec![0.0; 96 * 96],
            landcover: vec![1; 96 * 96],
            canopy_m: vec![0; 96 * 96],
            environment_rgba: vec![120; 96 * 96 * 4],
        };
        let (pos, _indices) = build_terrain_mesh(&rasters, 4000.0, LodLevel::Lod1);
        assert_eq!(pos.len(), 49 * 49);
        let max_x = pos.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max);
        let max_z = pos.iter().map(|p| p[2]).fold(f32::NEG_INFINITY, f32::max);
        assert!(
            (max_x - 4000.0).abs() < 1e-4,
            "96x96 Lod1 max_x must be 4000.0, got {max_x}"
        );
        assert!(
            (max_z - 4000.0).abs() < 1e-4,
            "96x96 Lod1 max_z must be 4000.0, got {max_z}"
        );
    }

    #[test]
    fn stitched_world_glb_deduplicates_buildings_by_id() {
        let dir = tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let tiles = vec!["t+0000+0000".to_string(), "t+0001+0000".to_string()];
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
            tiles: tiles.clone(),
            attribution: vec![],
            build_generation_id: None,
        };
        write_manifest(&ir_root, &manifest).unwrap();
        let shared_bldg = BuildingFeature {
            id: 4242,
            height_m: 10.0,
            min_height_m: 0.0,
            ground_y: 0.0,
            floors: 3,
            roof_shape: "flat".to_string(),
            roof_color: "#888888".to_string(),
            material: "concrete".to_string(),
            use_kind: "residential".to_string(),
            landmark: false,
            footprint_xy: vec![[10.0, 10.0], [20.0, 10.0], [20.0, 20.0], [10.0, 20.0]],
            ..Default::default()
        };
        for tid in &tiles {
            let td = ir_root.join("tiles").join(tid);
            write_tile_rasters(
                &td,
                &TileRasters {
                    width: 4,
                    height: 4,
                    elevation_m: vec![0.0; 16],
                    landcover: vec![1; 16],
                    canopy_m: vec![0; 16],
                    environment_rgba: vec![120; 64],
                },
            )
            .unwrap();
            write_tile_vectors(
                &td,
                &TileVectors {
                    buildings: vec![shared_bldg.clone()],
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let (glb_dup, _) = super::export_stitched_world_glb_bytes(
            &ir_root,
            GlbExportOptions {
                lod: LodLevel::Lod0,
            },
        )
        .unwrap();
        let parsed = Gltf::from_slice(&glb_dup).unwrap();
        let b_node = parsed
            .nodes()
            .find(|n| n.name() == Some("buildings"))
            .unwrap();
        let prim = b_node.mesh().unwrap().primitives().next().unwrap();
        let pos_acc = prim.get(&gltf::Semantic::Positions).unwrap();
        let (single_glb, _) = super::export_tile_glb_bytes(
            &ir_root,
            "t+0000+0000",
            GlbExportOptions {
                lod: LodLevel::Lod0,
            },
        )
        .unwrap();
        let single_parsed = Gltf::from_slice(&single_glb).unwrap();
        let single_b = single_parsed
            .nodes()
            .find(|n| n.name() == Some("buildings"))
            .unwrap();
        let single_count = single_b
            .mesh()
            .unwrap()
            .primitives()
            .next()
            .unwrap()
            .get(&gltf::Semantic::Positions)
            .unwrap()
            .count();
        assert_eq!(
            pos_acc.count(),
            single_count,
            "duplicate building id across tiles must only be emitted once"
        );
    }

    #[test]
    fn gltf_roofs_and_polygon_water_face_up_and_walls_face_outward_for_both_windings() {
        let rasters = TileRasters {
            width: 4,
            height: 4,
            elevation_m: vec![10.0; 16],
            landcover: vec![1; 16],
            canopy_m: vec![0; 16],
            environment_rgba: vec![128; 64],
        };
        let cw_poly = vec![
            [10.0, 10.0],
            [20.0, 10.0],
            [20.0, 20.0],
            [10.0, 20.0],
            [10.0, 10.0],
        ];
        let ccw_poly = vec![[30.0, 10.0], [30.0, 20.0], [40.0, 20.0], [40.0, 10.0]];
        let buildings = vec![
            BuildingFeature {
                id: 1,
                height_m: 12.0,
                min_height_m: 0.0,
                ground_y: 10.0,
                floors: 4,
                roof_shape: "flat".to_string(),
                roof_color: "#666666".to_string(),
                material: "concrete".to_string(),
                use_kind: "yes".to_string(),
                landmark: false,
                footprint_xy: cw_poly,
                ..Default::default()
            },
            BuildingFeature {
                id: 2,
                height_m: 12.0,
                min_height_m: 0.0,
                ground_y: 10.0,
                floors: 4,
                roof_shape: "flat".to_string(),
                roof_color: "#666666".to_string(),
                material: "concrete".to_string(),
                use_kind: "yes".to_string(),
                landmark: false,
                footprint_xy: ccw_poly,
                ..Default::default()
            },
        ];
        let sub = crate::buildings::build_building_submeshes_with_uvs(&buildings, &rasters, 100.0);
        assert!(!sub.roof_indices.is_empty());
        for tri in sub.roof_indices.as_chunks::<3>().0 {
            let a = sub.roof_positions[tri[0] as usize];
            let b = sub.roof_positions[tri[1] as usize];
            let c = sub.roof_positions[tri[2] as usize];
            let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let ny = e1[2] * e2[0] - e1[0] * e2[2];
            assert!(ny > 0.0, "roof triangle must face +Y up, got ny={ny}");
        }
        // Check every wall triangle points away from its building centroid (15,15) or (35,15)
        for tri in sub.wall_indices.as_chunks::<3>().0 {
            let a = sub.wall_positions[tri[0] as usize];
            let b = sub.wall_positions[tri[1] as usize];
            let c = sub.wall_positions[tri[2] as usize];
            let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let nx = e1[1] * e2[2] - e1[2] * e2[1];
            let nz = e1[0] * e2[1] - e1[1] * e2[0];
            let mx = (a[0] + b[0] + c[0]) / 3.0;
            let mz = (a[2] + b[2] + c[2]) / 3.0;
            let cx = if mx < 25.0 { 15.0 } else { 35.0 };
            let dot = nx * (mx - cx) + nz * (mz - 15.0);
            assert!(dot > 0.0, "wall triangle must face outward, got dot={dot}");
        }

        let water = vec![wf_ir::schema::WaterFeature {
            id: 9,
            is_polygon: true,
            width_m: 10.0,
            points_xy: vec![[50.0, 50.0], [80.0, 50.0], [80.0, 80.0], [50.0, 80.0]],
        }];
        let (w_pos, _w_uv, w_idx) =
            crate::roads::build_water_meshes_with_uvs(&water, &rasters, 100.0);
        assert!(!w_idx.is_empty());
        for tri in w_idx.as_chunks::<3>().0 {
            let a = w_pos[tri[0] as usize];
            let b = w_pos[tri[1] as usize];
            let c = w_pos[tri[2] as usize];
            let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let ny = e1[2] * e2[0] - e1[0] * e2[2];
            assert!(ny > 0.0, "water polygon must face +Y up, got ny={ny}");
        }
    }

    #[test]
    fn gltf_export_preserves_complete_eox_cc_by_nc_sa_attribution_and_copyright() {
        let dir = tempdir().unwrap();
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
            attribution: vec![
                AttributionEntry {
                    dataset: "OpenStreetMap".to_string(),
                    license: "ODbL 1.0".to_string(),
                    non_commercial: false,
                },
                AttributionEntry {
                    dataset: wf_sources::aerial::EOX_SENTINEL2_2024_ATTRIBUTION.to_string(),
                    license: wf_sources::aerial::EOX_SENTINEL2_2024_LICENSE.to_string(),
                    non_commercial: true,
                },
            ],
            build_generation_id: Some("eox_test_gen_001".to_string()),
        };
        write_manifest(&ir_root, &manifest).unwrap();
        let tile_dir = ir_root.join("tiles/t+0000+0000");
        let rasters = TileRasters {
            width: 4,
            height: 4,
            elevation_m: vec![10.0; 16],
            landcover: vec![1; 16],
            canopy_m: vec![0; 16],
            environment_rgba: [90u8, 125, 82, 255].repeat(16),
        };
        write_tile_rasters(&tile_dir, &rasters).unwrap();
        write_tile_vectors(&tile_dir, &TileVectors::default()).unwrap();

        let out_glb = dir.path().join("out/eox_tile.glb");
        export_tile_glb(
            &ir_root,
            "t+0000+0000",
            &out_glb,
            GlbExportOptions {
                lod: LodLevel::Lod0,
            },
        )
        .unwrap();

        let attr_txt = std::fs::read_to_string(dir.path().join("out/ATTRIBUTION.txt")).unwrap();
        assert!(attr_txt.contains("https://s2maps.eu"));
        assert!(attr_txt.contains("EOX IT Services GmbH"));
        assert!(attr_txt.contains("https://creativecommons.org/licenses/by-nc-sa/4.0/"));
        assert!(attr_txt.contains("Modifications by WorldForge"));
        assert!(attr_txt.contains("ShareAlike"));
        assert!(attr_txt.contains("NON-COMMERCIAL"));

        let glb_bytes = std::fs::read(&out_glb).unwrap();
        let parsed = Gltf::from_slice(&glb_bytes).unwrap();
        let copyright = parsed
            .as_json()
            .asset
            .copyright
            .as_deref()
            .expect("GLB asset.copyright must preserve EOX attribution");
        assert!(copyright.contains("https://s2maps.eu"));
        assert!(copyright.contains("https://creativecommons.org/licenses/by-nc-sa/4.0/"));
        assert!(copyright.contains("Modified by WorldForge"));
        assert!(copyright.contains("ShareAlike"));

        // P1-01: Single-tile export MUST reject tiles absent from the current manifest!
        let missing_tile_res = super::export_tile_glb_bytes(
            &ir_root,
            "t+0099+0099",
            GlbExportOptions {
                lod: LodLevel::Lod0,
            },
        );
        assert!(
            missing_tile_res.is_err(),
            "export_tile_glb_bytes must reject tiles not present in manifest.tiles"
        );
    }
}
