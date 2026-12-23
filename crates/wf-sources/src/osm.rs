use crate::cache::DiskCache;
use anyhow::Result;
use osmpbf::{Element, ElementReader};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;
use wf_ir::projection::LocalProjector;
use wf_ir::schema::{
    BuildingFeature, EconomyAdminFeature, RailFeature, RoadFeature, TileVectors, WaterFeature,
};

#[derive(Deserialize)]
struct OverpassResponse {
    elements: Vec<OverpassElement>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum OverpassElement {
    Node {
        id: u64,
        lat: f64,
        lon: f64,
        #[serde(default)]
        tags: HashMap<String, String>,
    },
    Way {
        id: u64,
        nodes: Vec<u64>,
        #[serde(default)]
        tags: HashMap<String, String>,
    },
    Relation {
        #[allow(dead_code)]
        id: u64,
    },
}

pub fn parse_overpass_json(raw: &str, proj: &LocalProjector) -> Result<TileVectors> {
    let parsed: OverpassResponse = serde_json::from_str(raw)?;
    let mut nodes: HashMap<u64, (f64, f64)> = HashMap::new();
    let mut vectors = TileVectors::default();
    for el in &parsed.elements {
        if let OverpassElement::Node { id, lat, lon, tags } = el {
            let (x, y) = proj.project(*lat, *lon);
            nodes.insert(*id, (x, y));
            if let Some(place) = tags.get("place")
                && matches!(place.as_str(), "city" | "town" | "village")
                && let Some(name) = tags.get("name").filter(|n| !n.trim().is_empty())
            {
                vectors.economy_admin.push(EconomyAdminFeature {
                    id: *id,
                    kind: place.clone(),
                    name: name.clone(),
                    country_code: String::new(),
                    driving_side: "right".to_string(),
                    x,
                    y,
                });
            }
        }
    }

    for el in parsed.elements {
        if let OverpassElement::Way {
            id,
            nodes: refs,
            tags,
        } = el
        {
            let pts_xy: Vec<[f64; 2]> = refs
                .iter()
                .filter_map(|nid| nodes.get(nid).map(|&(x, y)| [x, y]))
                .collect();
            if pts_xy.len() < 2 {
                continue;
            }
            if let Some(highway) = tags.get("highway") {
                let lanes = tags
                    .get("lanes")
                    .and_then(|v| v.parse::<u8>().ok())
                    .unwrap_or(2);
                let speed_kph = tags
                    .get("maxspeed")
                    .and_then(|v| v.parse::<u16>().ok())
                    .unwrap_or(50);
                let z_layer = tags
                    .get("layer")
                    .and_then(|v| v.parse::<i8>().ok())
                    .unwrap_or(0);
                let oneway = tags.get("oneway").map(|v| v == "yes").unwrap_or(false);
                let surface = tags
                    .get("surface")
                    .cloned()
                    .unwrap_or_else(|| "asphalt".to_string());
                vectors.roads.push(RoadFeature {
                    id,
                    class: highway.clone(),
                    lanes,
                    width_m: f32::from(lanes) * 3.5,
                    surface,
                    speed_kph,
                    z_layer,
                    oneway,
                    points_xyz: pts_xy.into_iter().map(|[x, y]| [x, 0.0, y]).collect(),
                });
            } else if tags.contains_key("building") {
                let floors = tags
                    .get("building:levels")
                    .and_then(|v| v.parse::<u16>().ok())
                    .unwrap_or(2);
                let height_m = tags
                    .get("height")
                    .and_then(|v| v.parse::<f32>().ok())
                    .unwrap_or_else(|| f32::from(floors) * 3.2);
                vectors.buildings.push(BuildingFeature {
                    id,
                    height_m,
                    ground_y: 0.0,
                    floors,
                    roof_shape: tags
                        .get("roof:shape")
                        .cloned()
                        .unwrap_or_else(|| "flat".to_string()),
                    roof_color: tags
                        .get("roof:colour")
                        .cloned()
                        .unwrap_or_else(|| "#666666".to_string()),
                    material: tags
                        .get("building:material")
                        .cloned()
                        .unwrap_or_else(|| "concrete".to_string()),
                    use_kind: tags
                        .get("building")
                        .cloned()
                        .unwrap_or_else(|| "yes".to_string()),
                    landmark: tags.contains_key("wikidata"),
                    footprint_xy: pts_xy,
                });
            } else if tags.contains_key("railway") {
                vectors.rails.push(RailFeature {
                    id,
                    electrified: tags.get("electrified").map(|v| v != "no").unwrap_or(false),
                    z_layer: tags
                        .get("layer")
                        .and_then(|v| v.parse::<i8>().ok())
                        .unwrap_or(0),
                    points_xyz: pts_xy.into_iter().map(|[x, y]| [x, 0.0, y]).collect(),
                });
            } else if tags.contains_key("waterway")
                || tags.get("natural").map(|v| v == "water").unwrap_or(false)
            {
                vectors.water.push(WaterFeature {
                    id,
                    is_polygon: tags.get("natural").map(|v| v == "water").unwrap_or(false),
                    width_m: 10.0,
                    points_xy: pts_xy,
                });
            }
        }
    }
    Ok(vectors)
}

pub fn read_osm_pbf(path: &Path, proj: &LocalProjector) -> Result<TileVectors> {
    let reader = ElementReader::from_path(path)?;
    let mut nodes: HashMap<i64, (f64, f64)> = HashMap::new();
    let mut raw_ways: Vec<(u64, Vec<i64>, HashMap<String, String>)> = Vec::new();
    reader.for_each(|el| match el {
        Element::Node(n) => {
            nodes.insert(n.id(), proj.project(n.lat(), n.lon()));
        }
        Element::DenseNode(n) => {
            nodes.insert(n.id(), proj.project(n.lat(), n.lon()));
        }
        Element::Way(w) => {
            let tags: HashMap<String, String> = w
                .tags()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            if tags.contains_key("highway") || tags.contains_key("building") {
                raw_ways.push((w.id() as u64, w.refs().collect(), tags));
            }
        }
        Element::Relation(_) => {}
    })?;

    let mut vectors = TileVectors::default();
    for (id, refs, tags) in raw_ways {
        let pts_xy: Vec<[f64; 2]> = refs
            .iter()
            .filter_map(|nid| nodes.get(nid).map(|&(x, y)| [x, y]))
            .collect();
        if pts_xy.len() < 2 {
            continue;
        }
        if let Some(highway) = tags.get("highway") {
            vectors.roads.push(RoadFeature {
                id,
                class: highway.clone(),
                lanes: 2,
                width_m: 7.0,
                surface: "asphalt".to_string(),
                speed_kph: 50,
                z_layer: 0,
                oneway: false,
                points_xyz: pts_xy.into_iter().map(|[x, y]| [x, 0.0, y]).collect(),
            });
        } else if tags.contains_key("building") {
            vectors.buildings.push(BuildingFeature {
                id,
                height_m: 8.0,
                ground_y: 0.0,
                floors: 2,
                roof_shape: "flat".to_string(),
                roof_color: "#666666".to_string(),
                material: "concrete".to_string(),
                use_kind: "yes".to_string(),
                landmark: false,
                footprint_xy: pts_xy,
            });
        }
    }
    Ok(vectors)
}

pub async fn fetch_osm_bbox(
    south: f64,
    west: f64,
    north: f64,
    east: f64,
    cache: &DiskCache,
    proj: &LocalProjector,
) -> Result<TileVectors> {
    let key = format!("{south:.5},{west:.5},{north:.5},{east:.5}");
    if let Some(cached) = cache.get_bytes("overpass", &key)? {
        let raw = String::from_utf8(cached)?;
        return parse_overpass_json(&raw, proj);
    }
    let span = (north - south).abs().max((east - west).abs());
    let query = if span > 0.30 {
        format!(
            "[out:json][timeout:30];(way[\"highway\"~\"motorway|motorway_link|trunk|trunk_link|primary|primary_link|secondary|secondary_link\"]({south},{west},{north},{east});way[\"waterway\"~\"river\"]({south},{west},{north},{east});node[\"place\"~\"city|town\"]({south},{west},{north},{east}););(._;>;);out body;"
        )
    } else {
        format!(
            "[out:json][timeout:30];(way[\"highway\"~\"motorway|motorway_link|trunk|trunk_link|primary|primary_link|secondary|secondary_link|tertiary|tertiary_link|residential|unclassified|living_street\"]({south},{west},{north},{east});way[\"building\"]({south},{west},{north},{east});way[\"waterway\"]({south},{west},{north},{east});way[\"natural\"=\"water\"]({south},{west},{north},{east});node[\"place\"~\"city|town|village\"]({south},{west},{north},{east}););(._;>;);out body;"
        )
    };
    let client = reqwest::Client::builder()
        .user_agent("WorldForge/0.1 (+https://github.com/worldforge)")
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let endpoints = [
        "https://overpass.private.coffee/api/interpreter",
        "https://overpass-api.de/api/interpreter",
        "https://maps.mail.ru/osm/tools/overpass/api/interpreter",
        "https://overpass.kumi.systems/api/interpreter",
    ];
    let mut last_err = None;
    let mut resp_text = None;
    for ep in endpoints {
        match client.post(ep).body(query.clone()).send().await {
            Ok(r) if r.status().is_success() => {
                if let Ok(t) = r.text().await {
                    if serde_json::from_str::<OverpassResponse>(&t).is_ok() {
                        resp_text = Some(t);
                        break;
                    }
                    last_err = Some(anyhow::anyhow!("Overpass {} returned non-JSON body", ep));
                }
            }
            Ok(r) => {
                last_err = Some(anyhow::anyhow!("Overpass {} returned {}", ep, r.status()));
            }
            Err(e) => {
                last_err = Some(e.into());
            }
        }
    }
    let resp = match resp_text {
        Some(t) => t,
        None => {
            return Err(
                last_err.unwrap_or_else(|| anyhow::anyhow!("All Overpass endpoints failed"))
            );
        }
    };
    cache.put_bytes("overpass", &key, resp.as_bytes())?;
    parse_overpass_json(&resp, proj)
}
