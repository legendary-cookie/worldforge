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
        #[serde(default)]
        members: Vec<OverpassMember>,
        #[serde(default)]
        tags: HashMap<String, String>,
    },
}

#[derive(Deserialize)]
struct OverpassMember {
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "ref")]
    ref_id: u64,
    #[serde(default)]
    role: String,
}

fn pick_display_name(tags: &HashMap<String, String>) -> Option<String> {
    for key in ["name:en", "int_name", "name:latin", "name"] {
        if let Some(v) = tags.get(key) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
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
                && matches!(place.as_str(), "city" | "town" | "village" | "suburb")
                && let Some(name) = pick_display_name(tags)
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

    let mut ways_by_id: HashMap<u64, Vec<[f64; 2]>> = HashMap::new();
    let mut relations: Vec<(u64, Vec<OverpassMember>, HashMap<String, String>)> = Vec::new();
    for el in parsed.elements {
        match el {
            OverpassElement::Way {
                id,
                nodes: refs,
                tags,
            } => {
                let pts_xy: Vec<[f64; 2]> = refs
                    .iter()
                    .filter_map(|nid| nodes.get(nid).map(|&(x, y)| [x, y]))
                    .collect();
                if pts_xy.len() < 2 {
                    continue;
                }
                ways_by_id.insert(id, pts_xy.clone());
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
            OverpassElement::Relation { id, members, tags } => {
                relations.push((id, members, tags));
            }
            OverpassElement::Node { .. } => {}
        }
    }

    for (id, members, tags) in relations {
        let is_water = tags.get("natural").map(|v| v == "water").unwrap_or(false)
            || tags.contains_key("waterway");
        let is_building = tags.contains_key("building");
        if !is_water && !is_building {
            continue;
        }
        let mut ring = Vec::new();
        for m in members {
            if m.kind == "way"
                && (m.role == "outer" || m.role.is_empty())
                && let Some(pts) = ways_by_id.get(&m.ref_id)
            {
                ring.extend_from_slice(pts);
            }
        }
        if ring.len() < 3 {
            continue;
        }
        if is_water {
            vectors.water.push(WaterFeature {
                id,
                is_polygon: true,
                width_m: 10.0,
                points_xy: ring,
            });
        } else if is_building {
            vectors.buildings.push(BuildingFeature {
                id,
                height_m: 10.0,
                ground_y: 0.0,
                floors: 3,
                roof_shape: "flat".to_string(),
                roof_color: "#666666".to_string(),
                material: "concrete".to_string(),
                use_kind: "yes".to_string(),
                landmark: tags.contains_key("wikidata"),
                footprint_xy: ring,
            });
        }
    }
    Ok(vectors)
}

pub fn read_osm_pbf(path: &Path, proj: &LocalProjector) -> Result<TileVectors> {
    read_osm_pbf_bbox(path, proj, -90.0, -180.0, 90.0, 180.0)
}

pub fn read_osm_pbf_bbox(
    path: &Path,
    proj: &LocalProjector,
    south: f64,
    west: f64,
    north: f64,
    east: f64,
) -> Result<TileVectors> {
    let reader = ElementReader::from_path(path)?;
    let mut nodes: HashMap<i64, (f64, f64)> = HashMap::new();
    let mut economy_admin = Vec::new();
    let mut raw_ways: Vec<(u64, Vec<i64>, HashMap<String, String>)> = Vec::new();
    let s_pad = south - 0.02;
    let n_pad = north + 0.02;
    let w_pad = west - 0.02;
    let e_pad = east + 0.02;
    reader.for_each(|el| match el {
        Element::Node(n) => {
            if n.lat() < s_pad || n.lat() > n_pad || n.lon() < w_pad || n.lon() > e_pad {
                return;
            }
            let (x, y) = proj.project(n.lat(), n.lon());
            nodes.insert(n.id(), (x, y));
            let mut place_kind = None;
            let mut place_name = None;
            for (k, v) in n.tags() {
                if k == "place" && matches!(v, "city" | "town" | "village" | "suburb") {
                    place_kind = Some(v.to_string());
                } else if (k == "name:en"
                    || ((k == "int_name" || k == "name") && place_name.is_none()))
                    && !v.trim().is_empty()
                {
                    place_name = Some(v.trim().to_string());
                }
            }
            if let (Some(kind), Some(name)) = (place_kind, place_name) {
                economy_admin.push(EconomyAdminFeature {
                    id: n.id() as u64,
                    kind,
                    name,
                    country_code: String::new(),
                    driving_side: "right".to_string(),
                    x,
                    y,
                });
            }
        }
        Element::DenseNode(n) => {
            if n.lat() < s_pad || n.lat() > n_pad || n.lon() < w_pad || n.lon() > e_pad {
                return;
            }
            let (x, y) = proj.project(n.lat(), n.lon());
            nodes.insert(n.id(), (x, y));
            let mut place_kind = None;
            let mut place_name = None;
            for (k, v) in n.tags() {
                if k == "place" && matches!(v, "city" | "town" | "village" | "suburb") {
                    place_kind = Some(v.to_string());
                } else if (k == "name:en"
                    || ((k == "int_name" || k == "name") && place_name.is_none()))
                    && !v.trim().is_empty()
                {
                    place_name = Some(v.trim().to_string());
                }
            }
            if let (Some(kind), Some(name)) = (place_kind, place_name) {
                economy_admin.push(EconomyAdminFeature {
                    id: n.id() as u64,
                    kind,
                    name,
                    country_code: String::new(),
                    driving_side: "right".to_string(),
                    x,
                    y,
                });
            }
        }
        Element::Way(w) => {
            let tags: HashMap<String, String> = w
                .tags()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            if tags.contains_key("highway")
                || tags.contains_key("building")
                || tags.contains_key("railway")
                || tags.contains_key("waterway")
                || tags.get("natural").map(|v| v == "water").unwrap_or(false)
            {
                raw_ways.push((w.id() as u64, w.refs().collect(), tags));
            }
        }
        Element::Relation(_) => {}
    })?;

    let mut vectors = TileVectors {
        economy_admin,
        ..Default::default()
    };
    for (id, refs, tags) in raw_ways {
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
    Ok(vectors)
}

/// Rasterize biome codes into a `w × h` grid:
/// `1` = grass, `2` = forest, `3` = farmland, `4` = urban, `5` = water, `6` = rock.
pub fn rasterize_landcover_from_vectors(
    vectors: &TileVectors,
    elev: &[f32],
    w: u32,
    h: u32,
    tile_size_m: f64,
) -> Vec<u8> {
    let total = (w as usize) * (h as usize);
    let mut lc = vec![1u8; total];
    if w == 0 || h == 0 {
        return lc;
    }

    for row in 0..(h as usize) {
        for col in 0..(w as usize) {
            let idx = row * (w as usize) + col;
            let e = elev.get(idx).copied().unwrap_or(0.0);
            let e_right = elev
                .get(row * (w as usize) + (col + 1).min(w as usize - 1))
                .copied()
                .unwrap_or(e);
            let e_down = elev
                .get((row + 1).min(h as usize - 1) * (w as usize) + col)
                .copied()
                .unwrap_or(e);
            let slope = (e_right - e).abs().max((e_down - e).abs());
            if slope > 14.0 || e > 220.0 {
                lc[idx] = 6; // rock
            } else if slope > 4.0 {
                lc[idx] = 2; // forest
            } else if e < 25.0 {
                lc[idx] = 3; // farmland
            }
        }
    }

    for b in &vectors.buildings {
        if let Some(first) = b.footprint_xy.first() {
            let px =
                ((first[0] / tile_size_m) * f64::from(w - 1)).clamp(0.0, f64::from(w - 1)) as usize;
            let py =
                ((first[1] / tile_size_m) * f64::from(h - 1)).clamp(0.0, f64::from(h - 1)) as usize;
            lc[py * (w as usize) + px] = 4; // urban
        }
    }

    for water in &vectors.water {
        for pt in &water.points_xy {
            let px =
                ((pt[0] / tile_size_m) * f64::from(w - 1)).clamp(0.0, f64::from(w - 1)) as usize;
            let py =
                ((pt[1] / tile_size_m) * f64::from(h - 1)).clamp(0.0, f64::from(h - 1)) as usize;
            lc[py * (w as usize) + px] = 5; // water
        }
    }

    lc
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
    let query = if span > 0.40 {
        format!(
            "[out:json][timeout:35];(way[\"highway\"~\"motorway|motorway_link|trunk|trunk_link|primary|primary_link|secondary|secondary_link\"]({south},{west},{north},{east});way[\"waterway\"~\"river\"]({south},{west},{north},{east});node[\"place\"~\"city|town\"]({south},{west},{north},{east}););(._;>;);out body;"
        )
    } else {
        format!(
            "[out:json][timeout:35];(way[\"highway\"~\"motorway|motorway_link|trunk|trunk_link|primary|primary_link|secondary|secondary_link|tertiary|tertiary_link|residential|unclassified|living_street\"]({south},{west},{north},{east});way[\"building\"]({south},{west},{north},{east});relation[\"building\"]({south},{west},{north},{east});way[\"railway\"]({south},{west},{north},{east});way[\"waterway\"]({south},{west},{north},{east});way[\"natural\"=\"water\"]({south},{west},{north},{east});relation[\"natural\"=\"water\"]({south},{west},{north},{east});node[\"place\"~\"city|town|village|suburb\"]({south},{west},{north},{east}););(._;>;);out body;"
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

pub fn geofabrik_url_for_country(code: &str) -> Option<&'static str> {
    match code.trim().to_ascii_uppercase().as_str() {
        "LI" => Some("https://download.geofabrik.de/europe/liechtenstein-latest.osm.pbf"),
        "LU" => Some("https://download.geofabrik.de/europe/luxembourg-latest.osm.pbf"),
        "MT" => Some("https://download.geofabrik.de/europe/malta-latest.osm.pbf"),
        "AD" => Some("https://download.geofabrik.de/europe/andorra-latest.osm.pbf"),
        "MC" => Some("https://download.geofabrik.de/europe/monaco-latest.osm.pbf"),
        "CH" => Some("https://download.geofabrik.de/europe/switzerland-latest.osm.pbf"),
        "AT" => Some("https://download.geofabrik.de/europe/austria-latest.osm.pbf"),
        "NL" => Some("https://download.geofabrik.de/europe/netherlands-latest.osm.pbf"),
        "DE" => Some("https://download.geofabrik.de/europe/germany-latest.osm.pbf"),
        "FR" => Some("https://download.geofabrik.de/europe/france-latest.osm.pbf"),
        "GB" | "UK" => Some("https://download.geofabrik.de/europe/great-britain-latest.osm.pbf"),
        "IT" => Some("https://download.geofabrik.de/europe/italy-latest.osm.pbf"),
        "ES" => Some("https://download.geofabrik.de/europe/spain-latest.osm.pbf"),
        "NO" => Some("https://download.geofabrik.de/europe/norway-latest.osm.pbf"),
        "SE" => Some("https://download.geofabrik.de/europe/sweden-latest.osm.pbf"),
        "PL" => Some("https://download.geofabrik.de/europe/poland-latest.osm.pbf"),
        "KR" => Some("https://download.geofabrik.de/asia/south-korea-latest.osm.pbf"),
        "KP" => Some("https://download.geofabrik.de/asia/north-korea-latest.osm.pbf"),
        "JP" => Some("https://download.geofabrik.de/asia/japan-latest.osm.pbf"),
        _ => None,
    }
}

pub async fn download_geofabrik_pbf(
    country_code: &str,
    dest_dir: &Path,
) -> Result<(std::path::PathBuf, u64, bool)> {
    let url = geofabrik_url_for_country(country_code)
        .ok_or_else(|| anyhow::anyhow!("No Geofabrik extract mapped for {country_code}"))?;
    std::fs::create_dir_all(dest_dir)?;
    let out_path = dest_dir.join(format!(
        "{}-latest.osm.pbf",
        country_code.to_ascii_lowercase()
    ));
    if let Ok(meta) = std::fs::metadata(&out_path)
        && meta.len() > 1024
    {
        return Ok((out_path, meta.len(), true));
    }
    let part_path = dest_dir.join(format!(
        "{}-latest.osm.pbf.part",
        country_code.to_ascii_lowercase()
    ));
    let out_clone = out_path.clone();
    let len = tokio::task::spawn_blocking(move || -> Result<u64> {
        let client = reqwest::blocking::Client::builder()
            .user_agent("WorldForge/0.2 (+https://github.com/legendary-cookie/worldforge)")
            .timeout(std::time::Duration::from_secs(600))
            .build()?;
        let mut resp = client.get(url).send()?.error_for_status()?;
        let mut writer = std::io::BufWriter::new(std::fs::File::create(&part_path)?);
        let bytes_copied = std::io::copy(&mut resp, &mut writer)?;
        drop(writer);
        std::fs::rename(&part_path, &out_clone)?;
        Ok(bytes_copied)
    })
    .await??;
    Ok((out_path, len, false))
}
