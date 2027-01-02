pub mod aerial;
pub mod cache;
pub mod elevation;
pub mod enrichers;
pub mod osm;
pub mod pbf_delta;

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
                min_height_m: 0.0,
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
                ..Default::default()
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

    #[test]
    fn osm_filters_non_drivable_highways_infers_oneway_and_extracts_pois_and_landcover() {
        use super::osm::{parse_overpass_json_full, rasterize_landcover_with_polygons};

        let sample = r#"{
            "elements": [
                {"type":"node","id":1,"lat":52.5200,"lon":13.4050},
                {"type":"node","id":2,"lat":52.5210,"lon":13.4060},
                {"type":"node","id":3,"lat":52.5200,"lon":13.4060},
                {"type":"node","id":4,"lat":52.5205,"lon":13.4055,"tags":{"amenity":"fuel"}},
                {"type":"node","id":5,"lat":52.5206,"lon":13.4056,"tags":{"highway":"rest_area"}},
                {"type":"way","id":10,"nodes":[1,2],"tags":{"highway":"footway"}},
                {"type":"way","id":11,"nodes":[1,2],"tags":{"highway":"cycleway"}},
                {"type":"way","id":12,"nodes":[1,2],"tags":{"highway":"steps"}},
                {"type":"way","id":13,"nodes":[1,2],"tags":{"highway":"track"}},
                {"type":"way","id":14,"nodes":[1,2],"tags":{"highway":"motorway"}},
                {"type":"way","id":15,"nodes":[1,2,3,1],"tags":{"highway":"residential","junction":"roundabout"}},
                {"type":"way","id":20,"nodes":[1,2,3,1],"tags":{"landuse":"forest"}}
            ]
        }"#;
        let proj = LocalProjector::new(52.5200, 13.4050);
        let extract = parse_overpass_json_full(sample, &proj).unwrap();
        assert_eq!(
            extract.vectors.roads.len(),
            2,
            "only motorway + roundabout kept as drivable roads"
        );
        assert!(extract.vectors.roads.iter().all(|r| r.oneway));
        assert!(extract.vectors.props.iter().any(|p| p.kind == "fuel"));
        assert!(extract.vectors.props.iter().any(|p| p.kind == "rest_area"));
        assert_eq!(
            extract
                .vectors
                .props
                .iter()
                .filter(|p| p.kind == "walkway")
                .count(),
            3,
            "footway, cycleway, steps captured as non-drivable walkway props"
        );
        assert_eq!(extract.landcover_polygons.len(), 1);
        assert_eq!(extract.landcover_polygons[0].code, 2);

        // Verify landuse polygon actually rasterizes into forest code 2
        let elev = vec![100.0f32; 16 * 16];
        let poly = super::osm::LandcoverPolygon {
            code: 2,
            points_xy: vec![
                [500.0, 500.0],
                [2500.0, 500.0],
                [2500.0, 2500.0],
                [500.0, 2500.0],
            ],
        };
        let lc = rasterize_landcover_with_polygons(
            &wf_ir::schema::TileVectors::default(),
            &[poly],
            &elev,
            16,
            16,
            4000.0,
        );
        assert_eq!(lc[6 * 16 + 6], 2);
    }

    #[test]
    fn copernicus_tile_id_and_detailed_attribution_work() {
        use super::elevation::CopernicusGlo30Provider;
        let (lat_i, lon_i, id) = CopernicusGlo30Provider::tile_id_for_lat_lon(47.37, 8.54);
        assert_eq!((lat_i, lon_i), (47, 8));
        assert_eq!(id, "Copernicus_DSM_COG_10_N47_00_E008_00_DEM");
        let (_, _, s_id) = CopernicusGlo30Provider::tile_id_for_lat_lon(-33.86, 151.21);
        assert_eq!(s_id, "Copernicus_DSM_COG_10_S34_00_E151_00_DEM");

        let attr = AttributionCollector::for_actual_sources_detailed(true, true, true, true, false)
            .entries();
        let cop = attr
            .iter()
            .find(|a| a.dataset.contains("Copernicus"))
            .expect("Copernicus GLO-30 entry must be recorded");
        assert_eq!(
            cop.dataset,
            "produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved."
        );
        assert_eq!(
            cop.license,
            "Copernicus DEM License (https://dataspace.copernicus.eu/explore-data/data-collections/copernicus-contributing-missions/collections-description/COP-DEM)"
        );
        assert!(!cop.non_commercial);
        assert!(attr.iter().any(|a| a.dataset.contains("Landuse")));
        assert!(attr.iter().any(|a| a.dataset.contains("Terrarium")));
        assert!(attr.iter().any(|a| a.dataset == "OpenStreetMap"));
    }

    #[test]
    fn classify_pbf_way_tags_admits_ordinary_railways() {
        use super::osm::classify_pbf_way_tags;
        let (_, admit_rail) = classify_pbf_way_tags([("railway", "rail")]);
        assert!(admit_rail, "ordinary railway=rail must be admitted");

        let (_, admit_road) = classify_pbf_way_tags([("highway", "primary")]);
        assert!(admit_road, "drivable highway must be admitted");

        let (_, admit_footway) = classify_pbf_way_tags([("highway", "footway")]);
        assert!(
            admit_footway,
            "footway admitted as non-drivable walkway prop"
        );

        let (_, admit_track) = classify_pbf_way_tags([("highway", "track")]);
        assert!(!admit_track, "track must not be admitted");

        let (_, admit_park) = classify_pbf_way_tags([("leisure", "park")]);
        assert!(admit_park, "park polygon must be admitted");

        let (_, admit_bldg) = classify_pbf_way_tags([("building", "yes")]);
        assert!(admit_bldg, "building must be admitted");

        let (keep_untagged, admit_untagged) = classify_pbf_way_tags([] as [(&str, &str); 0]);
        assert!(keep_untagged, "untagged way kept for relation lookup");
        assert!(!admit_untagged, "untagged way not emitted standalone");
    }

    #[test]
    fn osm_infers_tunnel_and_bridge_z_layer_when_layer_tag_omitted() {
        let sample = r#"{
            "elements": [
                {"type":"node","id":1,"lat":47.3700,"lon":8.5400},
                {"type":"node","id":2,"lat":47.3710,"lon":8.5410},
                {"type":"way","id":10,"nodes":[1,2],"tags":{"highway":"primary","tunnel":"yes"}},
                {"type":"way","id":11,"nodes":[1,2],"tags":{"highway":"primary","bridge":"yes"}},
                {"type":"way","id":12,"nodes":[1,2],"tags":{"highway":"primary","tunnel":"yes","layer":"-2"}},
                {"type":"way","id":13,"nodes":[1,2],"tags":{"highway":"primary","tunnel":"no","bridge":"no"}}
            ]
        }"#;
        let proj = LocalProjector::new(47.3700, 8.5400);
        let vectors = parse_overpass_json(sample, &proj).unwrap();
        assert_eq!(vectors.roads.len(), 4);
        assert_eq!(
            vectors.roads[0].z_layer, -1,
            "tunnel=yes without layer => -1"
        );
        assert_eq!(vectors.roads[1].z_layer, 1, "bridge=yes without layer => 1");
        assert_eq!(
            vectors.roads[2].z_layer, -2,
            "explicit non-zero layer must take precedence"
        );
        assert_eq!(vectors.roads[3].z_layer, 0, "tunnel=no/bridge=no => 0");
    }

    #[test]
    fn osm_extracts_v070_landmarks_parks_playgrounds_walkways_footbridges_underpasses_and_driveways()
     {
        use super::osm::parse_overpass_json_full;

        let sample = r#"{
            "elements": [
                {"type":"node","id":1,"lat":52.5200,"lon":13.4050},
                {"type":"node","id":2,"lat":52.5210,"lon":13.4050},
                {"type":"node","id":3,"lat":52.5210,"lon":13.4060},
                {"type":"node","id":4,"lat":52.5200,"lon":13.4060},
                {"type":"node","id":5,"lat":52.5205,"lon":13.4055,"tags":{"amenity":"fountain"}},
                {"type":"node","id":6,"lat":52.5206,"lon":13.4056,"tags":{"historic":"monument"}},
                {"type":"node","id":7,"lat":52.5207,"lon":13.4057,"tags":{"highway":"crossing","crossing":"zebra"}},
                {"type":"way","id":10,"nodes":[1,2,3,4,1],"tags":{"building":"cathedral","height":"65"}},
                {"type":"way","id":11,"nodes":[1,2,3,4,1],"tags":{"leisure":"park"}},
                {"type":"way","id":12,"nodes":[1,2,3,4,1],"tags":{"leisure":"playground"}},
                {"type":"way","id":13,"nodes":[1,2,3,4,1],"tags":{"leisure":"pitch","sport":"basketball"}},
                {"type":"way","id":14,"nodes":[1,2,3,4,1],"tags":{"amenity":"parking"}},
                {"type":"way","id":15,"nodes":[1,2],"tags":{"highway":"footway","bridge":"yes"}},
                {"type":"way","id":16,"nodes":[1,2],"tags":{"highway":"pedestrian","tunnel":"yes"}},
                {"type":"way","id":17,"nodes":[1,2],"tags":{"highway":"service","service":"driveway"}},
                {"type":"way","id":18,"nodes":[1,2],"tags":{"highway":"residential","surface":"cobblestone"}}
            ]
        }"#;
        let proj = LocalProjector::new(52.5200, 13.4050);
        let ext = parse_overpass_json_full(sample, &proj).unwrap();

        // Only the residential cobblestone street enters drivable roads (service/footway/pedestrian stay out!)
        assert_eq!(ext.vectors.roads.len(), 1);
        assert_eq!(ext.vectors.roads[0].surface, "cobblestone");

        // Cathedral classified as church landmark
        assert_eq!(ext.vectors.buildings.len(), 1);
        assert!(ext.vectors.buildings[0].landmark);
        assert_eq!(ext.vectors.buildings[0].use_kind, "church");

        // Rich v0.7.0 props extracted with polygon/polyline geometry and z_layer
        let has = |k: &str| ext.vectors.props.iter().any(|p| p.kind == k);
        assert!(has("park"), "park missing");
        assert!(has("playground"), "playground missing");
        assert!(has("pitch"), "pitch missing");
        assert!(has("parking"), "parking missing");
        assert!(has("fountain"), "fountain missing");
        assert!(has("monument"), "monument missing");
        assert!(has("crosswalk"), "crosswalk missing");
        assert!(has("driveway"), "driveway missing");
        let fb = ext
            .vectors
            .props
            .iter()
            .find(|p| p.kind == "footbridge")
            .expect("footbridge missing");
        assert_eq!(fb.z_layer, 1);
        assert_eq!(fb.points_xy.len(), 2);
        let wt = ext
            .vectors
            .props
            .iter()
            .find(|p| p.kind == "walkway_tunnel")
            .expect("walkway_tunnel missing");
        assert_eq!(wt.z_layer, -1);
        assert_eq!(wt.points_xy.len(), 2);
    }

    #[test]
    fn osm_extracts_v0110_bridge_structure_names_addresses_and_landuse_areas() {
        use super::osm::parse_overpass_json_full;

        let sample = r#"{
            "elements": [
                {"type":"node","id":1,"lat":40.7061,"lon":-73.9969},
                {"type":"node","id":2,"lat":40.7071,"lon":-73.9969},
                {"type":"node","id":3,"lat":40.7071,"lon":-73.9959},
                {"type":"node","id":4,"lat":40.7061,"lon":-73.9959},
                {"type":"way","id":10,"nodes":[1,2],"tags":{"highway":"motorway","name":"Brooklyn Bridge","ref":"I-278","bridge":"yes","bridge:structure":"suspension"}},
                {"type":"way","id":11,"nodes":[1,2,3,4,1],"tags":{"building":"commercial","name":"Empire State Building","addr:housenumber":"350","addr:street":"Fifth Avenue","roof:shape":"dome","height":"381"}},
                {"type":"way","id":12,"nodes":[1,2,3,4,1],"tags":{"natural":"beach"}},
                {"type":"way","id":13,"nodes":[1,2,3,4,1],"tags":{"landuse":"industrial"}}
            ]
        }"#;
        let proj = LocalProjector::new(40.7061, -73.9969);
        let ext = parse_overpass_json_full(sample, &proj).unwrap();

        assert_eq!(ext.vectors.roads.len(), 1);
        assert_eq!(ext.vectors.roads[0].name, "Brooklyn Bridge");
        assert_eq!(ext.vectors.roads[0].route_ref, "I-278");
        assert_eq!(ext.vectors.roads[0].bridge_structure, "suspension");
        assert_eq!(ext.vectors.roads[0].z_layer, 1);

        assert_eq!(ext.vectors.buildings.len(), 1);
        assert_eq!(ext.vectors.buildings[0].name, "Empire State Building");
        assert_eq!(ext.vectors.buildings[0].address, "350 Fifth Avenue");
        assert_eq!(ext.vectors.buildings[0].roof_shape, "dome");

        assert!(
            ext.vectors
                .props
                .iter()
                .any(|p| p.kind == "landuse_area" && p.subkind == "beach")
        );
        assert!(
            ext.vectors
                .props
                .iter()
                .any(|p| p.kind == "landuse_area" && p.subkind == "industrial")
        );

        // P1-05: PBF way admission admits standalone campus, cemetery, retail, railway & beach polygons
        use super::osm::classify_pbf_way_tags;
        assert!(classify_pbf_way_tags([("amenity", "university")]).1);
        assert!(classify_pbf_way_tags([("landuse", "cemetery")]).1);
        assert!(classify_pbf_way_tags([("landuse", "retail")]).1);
        assert!(classify_pbf_way_tags([("natural", "beach")]).1);
    }

    #[test]
    fn osm_extracts_v0180_destination_turn_lanes_brand_storefronts_and_tram_rails() {
        use super::osm::{is_relevant_regional_tag_key, parse_overpass_json_full};

        let sample = r#"{
            "elements": [
                {"type":"node","id":1,"lat":52.5200,"lon":13.4050},
                {"type":"node","id":2,"lat":52.5220,"lon":13.4050},
                {"type":"node","id":3,"lat":52.5210,"lon":13.4060,"tags":{"shop":"supermarket","brand":"REWE"}},
                {"type":"way","id":10,"nodes":[1,2],"tags":{"highway":"motorway","ref":"A100","destination":"Berlin Mitte;Alexanderplatz","turn:lanes":"left|through|through;right","lanes":"3"}},
                {"type":"way","id":11,"nodes":[1,2],"tags":{"railway":"tram"}},
                {"type":"way","id":12,"nodes":[1,2],"tags":{"railway":"tram","bridge":"yes"}},
                {"type":"way","id":13,"nodes":[1,2],"tags":{"railway":"light_rail","tunnel":"yes"}}
            ]
        }"#;
        let proj = LocalProjector::new(52.5200, 13.4050);
        let ext = parse_overpass_json_full(sample, &proj).unwrap();

        assert_eq!(ext.vectors.roads.len(), 1);
        assert_eq!(ext.vectors.roads[0].destination, "Berlin Mitte");
        assert_eq!(
            ext.vectors.roads[0].turn_lanes,
            "left|through|through;right"
        );
        assert_eq!(ext.vectors.rails.len(), 3);
        let surface_tram = ext.vectors.rails.iter().find(|r| r.id == 11).unwrap();
        let bridge_tram = ext.vectors.rails.iter().find(|r| r.id == 12).unwrap();
        let tunnel_lrt = ext.vectors.rails.iter().find(|r| r.id == 13).unwrap();
        assert!(surface_tram.is_tram && surface_tram.electrified && surface_tram.z_layer == 0);
        assert!(
            bridge_tram.is_tram && bridge_tram.z_layer == 1,
            "railway=tram + bridge=yes without explicit layer must infer z_layer=1 (P2-02)"
        );
        assert!(
            tunnel_lrt.is_tram && tunnel_lrt.z_layer == -1,
            "railway=light_rail + tunnel=yes without explicit layer must infer z_layer=-1 (P2-02)"
        );
        assert!(
            ext.vectors
                .props
                .iter()
                .any(|p| p.kind == "shop_sign" && p.subkind == "REWE|market"),
            "brand tag must populate shop_sign when name is absent"
        );
        assert!(is_relevant_regional_tag_key("turn:lanes"));
        assert!(is_relevant_regional_tag_key("destination:en"));
        assert!(is_relevant_regional_tag_key("brand"));
        assert!(super::osm::is_relevant_pbf_node_tag_key("brand"));
    }
}
