pub mod io;
pub mod projection;
pub mod schema;

#[cfg(test)]
mod tests {
    use super::io::{
        read_manifest, read_tile_rasters, read_tile_vectors, write_manifest, write_tile_rasters,
        write_tile_vectors,
    };
    use super::projection::{LocalProjector, tile_id_for_xy};
    use super::schema::{
        AttributionEntry, BuildingFeature, DataPreset, JunctionFeature, JunctionKind, RoadFeature,
        ScaleMode, TileRasters, TileVectors, WorldManifest,
    };
    use tempfile::tempdir;

    #[test]
    fn projector_centers_origin_unprojects_and_maps_tiles() {
        let proj = LocalProjector::new(52.5200, 13.4050);
        let (x0, y0) = proj.project(52.5200, 13.4050);
        assert!(x0.abs() < 1e-6);
        assert!(y0.abs() < 1e-6);

        let (x1, y1) = proj.project(52.5560, 13.4640);
        assert!(x1 > 3000.0 && x1 < 5000.0);
        assert!(y1 > 3000.0 && y1 < 5000.0);

        let (lat, lon) = proj.unproject(x1, y1);
        assert!((lat - 52.5560).abs() < 1e-6);
        assert!((lon - 13.4640).abs() < 1e-6);

        assert_eq!(tile_id_for_xy(0.0, 0.0, 4000.0), "t+0000+0000");
        assert_eq!(tile_id_for_xy(4500.0, -100.0, 4000.0), "t+0001-0001");

        // P1-09: Variable-width 5-digit Earth-scale tile IDs parse cleanly alongside 4-digit IDs
        use super::projection::{TileCoord, parse_tile_id};
        for (tx, ty) in [
            (0, 0),
            (-1, 42),
            (9999, 0),
            (10000, 0),
            (10018, -5),
            (-10018, 12345),
        ] {
            let id = TileCoord { tx, ty }.to_id();
            assert_eq!(
                parse_tile_id(&id),
                Some((tx, ty)),
                "failed round-trip for {id}"
            );
        }
        assert_eq!(parse_tile_id("t-0000+0000"), None);
        assert_eq!(parse_tile_id("t+0000-0000"), None);
        assert_eq!(parse_tile_id("t+00001+0000"), None); // P2-D: reject non-canonical overpadded alias
        assert_eq!(parse_tile_id("../t+0000+0000"), None);
        assert_eq!(parse_tile_id("t+123+0000"), None);

        // P1-C: High-polar narrow polygon above 84°N projects & round-trips accurately without 84° clamp!
        let polar = LocalProjector::new_for_span(84.2, 10.0, 0.1);
        let (px, py) = polar.project(84.4, 10.1);
        let (plat, plon) = polar.unproject(px, py);
        assert!(
            (plat - 84.4).abs() < 1e-4 && (plon - 10.1).abs() < 1e-4,
            "Polar 84.4°N round-trip failed: ({plat}, {plon})"
        );
        assert!(polar.web_circumference_m().is_some());
    }

    #[test]
    fn ir_v1_round_trip_manifest_rasters_and_vectors() {
        let dir = tempdir().unwrap();
        let ir_root = dir.path().join("ir/v1");
        let manifest = WorldManifest {
            schema_version: "1.0.0".to_string(),
            origin_lat: 52.52,
            origin_lon: 13.405,
            origin_sw_lat: Some(52.50),
            origin_sw_lon: Some(13.38),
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
        let loaded_manifest = read_manifest(&ir_root).unwrap();
        assert_eq!(loaded_manifest.tiles, vec!["t+0000+0000"]);

        let tile_dir = ir_root.join("tiles/t+0000+0000");
        let rasters = TileRasters {
            width: 4,
            height: 4,
            elevation_m: vec![10.0; 16],
            landcover: vec![1; 16],
            canopy_m: vec![12; 16],
            environment_rgba: vec![128; 64],
        };
        write_tile_rasters(&tile_dir, &rasters).unwrap();
        let loaded_rasters = read_tile_rasters(&tile_dir).unwrap();
        assert_eq!(loaded_rasters.elevation_m, rasters.elevation_m);
        assert_eq!(loaded_rasters.landcover, rasters.landcover);
        assert_eq!(loaded_rasters.canopy_m, rasters.canopy_m);
        assert_eq!(loaded_rasters.environment_rgba, rasters.environment_rgba);

        let vectors = TileVectors {
            roads: vec![RoadFeature {
                id: 1,
                class: "motorway".to_string(),
                lanes: 2,
                width_m: 8.5,
                surface: "asphalt".to_string(),
                speed_kph: 120,
                z_layer: 0,
                oneway: true,
                points_xyz: vec![[0.0, 10.0, 0.0], [100.0, 10.0, 50.0]],
                ..Default::default()
            }],
            junctions: vec![JunctionFeature {
                id: 10,
                kind: JunctionKind::FourWay,
                x: 100.0,
                y: 10.0,
                z: 50.0,
                edge_angles_rad: vec![
                    0.0,
                    std::f64::consts::FRAC_PI_2,
                    std::f64::consts::PI,
                    3.0 * std::f64::consts::FRAC_PI_2,
                ],
            }],
            rails: vec![],
            water: vec![],
            buildings: vec![BuildingFeature {
                id: 20,
                height_m: 15.0,
                min_height_m: 0.0,
                ground_y: 0.0,
                floors: 4,
                roof_shape: "gabled".to_string(),
                roof_color: "#8b4513".to_string(),
                material: "brick".to_string(),
                use_kind: "residential".to_string(),
                landmark: false,
                footprint_xy: vec![[10.0, 10.0], [20.0, 10.0], [20.0, 20.0], [10.0, 20.0]],
                ..Default::default()
            }],
            props: vec![],
            economy_admin: vec![],
        };
        write_tile_vectors(&tile_dir, &vectors).unwrap();
        let loaded_vectors = read_tile_vectors(&tile_dir).unwrap();
        assert_eq!(loaded_vectors.roads.len(), 1);
        assert_eq!(loaded_vectors.buildings[0].roof_shape, "gabled");
    }

    #[test]
    fn wide_span_projector_round_trips_globally_without_divergence() {
        let proj = LocalProjector::new_for_span(20.0, 10.0, 359.8);
        assert_eq!(
            proj.kind,
            super::projection::ProjectionKind::WebMercatorLocal
        );
        for (lat, lon) in [
            (-56.0, -170.0),
            (0.0, 0.0),
            (47.3769, 8.5417),
            (35.6762, 139.6503),
            (71.0, 160.0),
        ] {
            let (x, y) = proj.project(lat, lon);
            assert!(x.is_finite() && y.is_finite());
            let (rlat, rlon) = proj.unproject(x, y);
            assert!((rlat - lat).abs() < 1e-6, "lat mismatch: {rlat} vs {lat}");
            assert!((rlon - lon).abs() < 1e-6, "lon mismatch: {rlon} vs {lon}");
        }
    }

    #[test]
    fn tm_projector_wraps_longitude_across_antimeridian() {
        let proj = LocalProjector::new(0.0, 179.5);
        let (x, y) = proj.project(0.0, -179.5); // 1.0 deg east across antimeridian
        assert!(
            x > 0.0,
            "expected positive easting across antimeridian, got {x}"
        );
        let (rlat, rlon) = proj.unproject(x, y);
        assert!(rlat.abs() < 1e-5, "lat mismatch: {rlat}");
        assert!(
            (rlon - (-179.5)).abs() < 1e-4,
            "expected wrapped lon -179.5, got {rlon}"
        );
    }

    #[test]
    fn vector_parquet_uses_snappy_compression_and_payload_column() {
        let dir = tempdir().unwrap();
        let tile_dir = dir.path().join("tiles/t+0000+0000");
        let roads: Vec<RoadFeature> = (0..64)
            .map(|i| RoadFeature {
                id: i,
                class: "primary".to_string(),
                lanes: 2,
                width_m: 7.0,
                surface: "asphalt".to_string(),
                speed_kph: 80,
                z_layer: 0,
                oneway: false,
                points_xyz: vec![[i as f64, 0.0, 0.0], [i as f64 + 100.0, 0.0, 50.0]],
                ..Default::default()
            })
            .collect();
        let vectors = TileVectors {
            roads,
            ..Default::default()
        };
        write_tile_vectors(&tile_dir, &vectors).unwrap();

        let p = tile_dir.join("roads.parquet");
        let file = std::fs::File::open(&p).unwrap();
        let builder =
            parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder::try_new(file).unwrap();
        let schema = builder.schema();
        assert_eq!(schema.field(0).name(), "payload");
        let rg = builder.metadata().row_group(0);
        assert_eq!(
            rg.column(0).compression(),
            parquet::basic::Compression::SNAPPY
        );

        let loaded = read_tile_vectors(&tile_dir).unwrap();
        assert_eq!(loaded.roads.len(), 64);
    }
}
