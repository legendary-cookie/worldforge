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
}
