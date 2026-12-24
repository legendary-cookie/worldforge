pub mod cache;
pub mod elevation;
pub mod enrichers;
pub mod osm;

#[cfg(test)]
mod tests {
    use super::cache::DiskCache;
    use super::elevation::{
        ElevationCascade, ElevationProvider, decode_terrarium_rgb, sample_elevation_grid,
    };
    use super::enrichers::{AttributionCollector, render_attribution_txt};
    use super::osm::parse_overpass_json;
    use wf_ir::projection::LocalProjector;
    use wf_ir::schema::DataPreset;

    struct MockLidarProvider {
        available: bool,
    }

    impl ElevationProvider for MockLidarProvider {
        fn name(&self) -> &'static str {
            "Mock-LiDAR-1m"
        }
        fn sample(&self, _lat: f64, _lon: f64) -> Option<f32> {
            if self.available { Some(42.5) } else { None }
        }
    }

    #[test]
    fn terrarium_rgb_decoding_matches_spec() {
        assert!((decode_terrarium_rgb(128, 0, 0) - 0.0).abs() < 1e-4);
        assert!((decode_terrarium_rgb(128, 100, 128) - 100.5).abs() < 1e-4);
    }

    #[test]
    fn elevation_cascade_falls_back_when_lidar_missing() {
        let cascade = ElevationCascade::new(vec![
            Box::new(MockLidarProvider { available: false }),
            Box::new(MockLidarProvider { available: true }),
        ]);
        let grid = sample_elevation_grid(&cascade, 52.52, 13.405, 4, 4, 4000.0);
        assert_eq!(grid.len(), 16);
        assert!(grid.iter().all(|&v| (v - 42.5).abs() < 1e-4));
    }

    #[test]
    fn overpass_json_parses_roads_and_buildings() {
        let sample = r#"{
            "elements": [
                {"type":"node","id":1,"lat":52.5200,"lon":13.4050},
                {"type":"node","id":2,"lat":52.5210,"lon":13.4060},
                {"type":"node","id":3,"lat":52.5200,"lon":13.4060},
                {"type":"way","id":100,"nodes":[1,2],"tags":{"highway":"primary","lanes":"2","maxspeed":"50","oneway":"yes"}},
                {"type":"way","id":101,"nodes":[1,2,3,1],"tags":{"building":"yes","building:levels":"3","roof:shape":"gabled"}}
            ]
        }"#;
        let proj = LocalProjector::new(52.5200, 13.4050);
        let vectors = parse_overpass_json(sample, &proj).unwrap();
        assert_eq!(vectors.roads.len(), 1);
        assert_eq!(vectors.roads[0].class, "primary");
        assert_eq!(vectors.roads[0].lanes, 2);
        assert_eq!(vectors.buildings.len(), 1);
        assert_eq!(vectors.buildings[0].floors, 3);
    }

    #[test]
    fn disk_cache_and_attribution_guard_work() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::new(dir.path().to_path_buf());
        cache.put_bytes("osm", "bbox1", b"cached-data").unwrap();
        assert_eq!(
            cache.get_bytes("osm", "bbox1").unwrap().unwrap(),
            b"cached-data"
        );

        let mut collector = AttributionCollector::for_preset(DataPreset::Balanced);
        collector.add_optional("FABDEM", "CC BY-NC-SA 4.0", true);
        let entries = collector.entries();
        let txt = render_attribution_txt(&entries);
        assert!(txt.contains("NON-COMMERCIAL"));
        assert!(txt.contains("OpenStreetMap"));
        assert!(txt.contains("Overture Maps"));
    }

    #[test]
    fn multipolygon_assembler_chains_reversed_ways_and_separates_islands() {
        use super::osm::assemble_multipolygon_rings;
        // Island 1 split into 2 segments where segment 2 is reversed
        let seg_a = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]];
        let seg_b = vec![[0.0, 0.0], [0.0, 10.0], [10.0, 10.0]]; // reversed
        // Disconnected Island 2
        let seg_c = vec![
            [100.0, 100.0],
            [110.0, 100.0],
            [110.0, 110.0],
            [100.0, 100.0],
        ];
        let rings = assemble_multipolygon_rings(&[seg_a, seg_b, seg_c]);
        assert_eq!(rings.len(), 2, "must emit 2 separate island rings");
        let island1 = rings.iter().find(|r| r[0][0] < 50.0).unwrap();
        assert_eq!(island1.first(), island1.last());
        assert_eq!(island1.len(), 5);
    }

    #[test]
    fn osm_tag_parsers_handle_units_oneway_reverse_and_driving_side() {
        use super::osm::{
            driving_side_for_country, parse_height_m, parse_lanes, parse_maxspeed_kph,
        };
        assert_eq!(parse_maxspeed_kph(Some("30 mph"), "residential"), 48);
        assert_eq!(parse_maxspeed_kph(Some("80 km/h"), "primary"), 80);
        assert_eq!(parse_maxspeed_kph(Some("DE:urban"), "residential"), 50);
        assert!((parse_height_m(Some("32.8 ft"), 1) - 10.0).abs() < 0.2);
        assert!((parse_height_m(Some("18.5 m"), 1) - 18.5).abs() < 0.01);
        assert_eq!(parse_lanes(Some("2;3")), 3);
        assert_eq!(driving_side_for_country("GB"), "left");
        assert_eq!(driving_side_for_country("JP"), "left");
        assert_eq!(driving_side_for_country("DE"), "right");

        let sample = r#"{
            "elements": [
                {"type":"node","id":1,"lat":52.5200,"lon":13.4050},
                {"type":"node","id":2,"lat":52.5210,"lon":13.4060},
                {"type":"way","id":100,"nodes":[1,2],"tags":{"highway":"primary","oneway":"-1","maxspeed":"60 mph","lanes":"2;4"}}
            ]
        }"#;
        let proj = LocalProjector::new(52.5200, 13.4050);
        let v = parse_overpass_json(sample, &proj).unwrap();
        assert!(v.roads[0].oneway);
        assert_eq!(v.roads[0].lanes, 4);
        assert_eq!(v.roads[0].speed_kph, 97);
        // Reversed: first point should be node 2 (higher x/z than node 1 at origin)
        assert!(v.roads[0].points_xyz[0][0] > v.roads[0].points_xyz[1][0]);
    }

    #[test]
    fn landcover_rasterizer_fills_footprints_water_and_uses_normalized_slope() {
        use super::osm::rasterize_landcover_from_vectors;
        use wf_ir::schema::{BuildingFeature, TileVectors, WaterFeature};

        let vectors = TileVectors {
            buildings: vec![BuildingFeature {
                id: 1,
                height_m: 10.0,
                ground_y: 0.0,
                floors: 3,
                roof_shape: "flat".to_string(),
                roof_color: "#666666".to_string(),
                material: "concrete".to_string(),
                use_kind: "yes".to_string(),
                landmark: false,
                footprint_xy: vec![
                    [1000.0, 1000.0],
                    [2000.0, 1000.0],
                    [2000.0, 2000.0],
                    [1000.0, 2000.0],
                ],
            }],
            water: vec![
                WaterFeature {
                    id: 2,
                    is_polygon: true,
                    width_m: 10.0,
                    points_xy: vec![
                        [2500.0, 2500.0],
                        [3500.0, 2500.0],
                        [3500.0, 3500.0],
                        [2500.0, 3500.0],
                    ],
                },
                WaterFeature {
                    id: 3,
                    is_polygon: false,
                    width_m: 10.0,
                    points_xy: vec![[100.0, 3500.0], [1800.0, 3500.0]],
                },
            ],
            ..Default::default()
        };
        // Flat plateau at 500m should NOT be classified as rock (threshold is >2000m!)
        let elev = vec![500.0f32; 16 * 16];
        let lc = rasterize_landcover_from_vectors(&vectors, &elev, 16, 16, 4000.0);
        assert_eq!(lc[0], 1, "500m flat ground should be grass, not rock");
        // Center of building footprint (~1500, 1500) -> pixel (6, 6)
        assert_eq!(lc[6 * 16 + 6], 4, "interior of building must be urban");
        // Center of lake (~3000, 3000) -> pixel (11, 11)
        assert_eq!(
            lc[11 * 16 + 11],
            5,
            "interior of water polygon must be water"
        );
        // Midpoint of river segment (~950, 3500) -> pixel (4, 13)
        assert_eq!(
            lc[13 * 16 + 4],
            5,
            "river line segment midpoint must be water"
        );
    }

    #[test]
    fn geofabrik_supported_list_matches_url_map() {
        use super::osm::{geofabrik_url_for_country, supported_geofabrik_countries};
        for code in supported_geofabrik_countries() {
            assert!(
                geofabrik_url_for_country(code).is_some(),
                "missing Geofabrik URL for {code}"
            );
        }
    }
}
