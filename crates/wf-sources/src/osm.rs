use crate::cache::DiskCache;
use anyhow::Result;
use osmpbf::{Element, ElementReader, RelMemberType};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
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

pub fn driving_side_for_country(code: &str) -> &'static str {
    match code.trim().to_ascii_uppercase().as_str() {
        "UK" | "GB" | "IE" | "JP" | "AU" | "NZ" | "MT" | "CY" | "SG" | "HK" | "MY" | "TH"
        | "IN" | "ZA" => "left",
        _ => "right",
    }
}

pub fn parse_lanes(raw: Option<&str>) -> u8 {
    let Some(s) = raw else { return 2 };
    let mut best = 0u8;
    for part in s.split(';') {
        if let Ok(v) = part.trim().parse::<u8>()
            && v > 0
        {
            best = best.max(v);
        }
    }
    if best == 0 { 2 } else { best.clamp(1, 12) }
}

pub fn parse_maxspeed_kph(raw: Option<&str>, highway_class: &str) -> u16 {
    let default_kph = match highway_class {
        "motorway" => 120,
        "trunk" => 100,
        "primary" | "secondary" => 80,
        "tertiary" => 60,
        "living_street" => 20,
        _ => 50,
    };
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return default_kph;
    };
    let lower = s.to_ascii_lowercase();
    if let Some(val_str) = lower.strip_suffix("mph") {
        if let Ok(mph) = val_str.trim().parse::<f64>() {
            return (mph * 1.609_344).round().clamp(5.0, 300.0) as u16;
        }
    } else if let Some(val_str) = lower
        .strip_suffix("km/h")
        .or_else(|| lower.strip_suffix("kph"))
        .or_else(|| lower.strip_suffix("kmh"))
    {
        if let Ok(kph) = val_str.trim().parse::<f64>() {
            return kph.round().clamp(5.0, 300.0) as u16;
        }
    } else if let Ok(kph) = lower.parse::<f64>() {
        return kph.round().clamp(5.0, 300.0) as u16;
    } else if let Some((_, kind)) = lower.split_once(':') {
        return match kind {
            "motorway" => 120,
            "rural" => 90,
            "urban" => 50,
            "walk" | "living_street" => 20,
            _ => default_kph,
        };
    }
    default_kph
}

pub fn parse_height_m(raw: Option<&str>, floors: u16) -> f32 {
    let fallback = f32::from(floors.max(1)) * 3.2;
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return fallback;
    };
    let lower = s.to_ascii_lowercase();
    if let Some(v) = lower
        .strip_suffix("ft")
        .or_else(|| lower.strip_suffix('\''))
    {
        if let Ok(ft) = v.trim().parse::<f32>()
            && ft > 0.0
        {
            return (ft * 0.3048).clamp(2.5, 900.0);
        }
    } else if let Some(v) = lower.strip_suffix('m') {
        if let Ok(m) = v.trim().parse::<f32>()
            && m > 0.0
        {
            return m.clamp(2.5, 900.0);
        }
    } else if let Ok(m) = lower.parse::<f32>()
        && m > 0.0
    {
        return m.clamp(2.5, 900.0);
    }
    fallback
}

/// Assembles unordered OSM multipolygon outer way polylines into properly chained continuous
/// closed rings by matching endpoints (reversing reversed ways). Emits separate rings for
/// disconnected outer islands so concave/multi-island polygons never form bow-tie edges.
pub fn assemble_multipolygon_rings(segments: &[Vec<[f64; 2]>]) -> Vec<Vec<[f64; 2]>> {
    const EPS2: f64 = 1e-4; // ~1 cm squared in local meters
    fn dist2(a: [f64; 2], b: [f64; 2]) -> f64 {
        (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
    }

    let mut remaining: Vec<Vec<[f64; 2]>> =
        segments.iter().filter(|s| s.len() >= 2).cloned().collect();
    let mut rings = Vec::new();

    while !remaining.is_empty() {
        let mut current = remaining.swap_remove(0);
        while let Some(&start) = current.first() {
            let Some(&end) = current.last() else { break };
            if current.len() >= 4 && dist2(start, end) <= EPS2 {
                break;
            }
            let mut best_match: Option<(usize, bool, f64)> = None;
            for (i, seg) in remaining.iter().enumerate() {
                let s0 = seg[0];
                let s1 = seg[seg.len() - 1];
                let d_fwd = dist2(end, s0);
                if d_fwd <= EPS2 && best_match.is_none_or(|b| d_fwd < b.2) {
                    best_match = Some((i, false, d_fwd));
                }
                let d_rev = dist2(end, s1);
                if d_rev <= EPS2 && best_match.is_none_or(|b| d_rev < b.2) {
                    best_match = Some((i, true, d_rev));
                }
            }
            let Some((idx, reverse, _)) = best_match else {
                break;
            };
            let mut next = remaining.swap_remove(idx);
            if reverse {
                next.reverse();
            }
            // Skip duplicate shared vertex
            current.extend_from_slice(&next[1..]);
        }
        if current.len() >= 3 {
            rings.push(current);
        }
    }
    rings
}

fn push_road_from_tags(
    roads: &mut Vec<RoadFeature>,
    id: u64,
    highway: &str,
    tags: &HashMap<String, String>,
    pts_xy: Vec<[f64; 2]>,
) {
    let lanes = parse_lanes(tags.get("lanes").map(String::as_str));
    let speed_kph = parse_maxspeed_kph(tags.get("maxspeed").map(String::as_str), highway);
    let z_layer = tags
        .get("layer")
        .and_then(|v| v.parse::<i8>().ok())
        .unwrap_or(0);
    let oneway_tag = tags.get("oneway").map(String::as_str).unwrap_or("");
    let oneway = matches!(oneway_tag, "yes" | "true" | "1" | "-1");
    let surface = tags
        .get("surface")
        .cloned()
        .unwrap_or_else(|| "asphalt".to_string());
    let mut points_xyz: Vec<[f64; 3]> = pts_xy.into_iter().map(|[x, y]| [x, 0.0, y]).collect();
    if oneway_tag == "-1" {
        points_xyz.reverse();
    }
    roads.push(RoadFeature {
        id,
        class: highway.to_string(),
        lanes,
        width_m: f32::from(lanes) * 3.5,
        surface,
        speed_kph,
        z_layer,
        oneway,
        points_xyz,
    });
}

fn make_building_from_tags(
    id: u64,
    tags: &HashMap<String, String>,
    footprint_xy: Vec<[f64; 2]>,
) -> BuildingFeature {
    let floors = tags
        .get("building:levels")
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(2);
    let height_m = parse_height_m(tags.get("height").map(String::as_str), floors);
    BuildingFeature {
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
        footprint_xy,
    }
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
                let cc = tags
                    .get("addr:country")
                    .or_else(|| tags.get("is_in:country_code"))
                    .cloned()
                    .unwrap_or_default();
                let side = driving_side_for_country(&cc).to_string();
                vectors.economy_admin.push(EconomyAdminFeature {
                    id: *id,
                    kind: place.clone(),
                    name,
                    country_code: cc,
                    driving_side: side,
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
                    push_road_from_tags(&mut vectors.roads, id, highway, &tags, pts_xy);
                } else if tags.contains_key("building") {
                    vectors
                        .buildings
                        .push(make_building_from_tags(id, &tags, pts_xy));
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
                        width_m: tags
                            .get("width")
                            .and_then(|v| v.parse::<f32>().ok())
                            .unwrap_or(10.0),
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
        let outer_segs: Vec<Vec<[f64; 2]>> = members
            .into_iter()
            .filter(|m| m.kind == "way" && (m.role == "outer" || m.role.is_empty()))
            .filter_map(|m| ways_by_id.get(&m.ref_id).cloned())
            .collect();
        let rings = assemble_multipolygon_rings(&outer_segs);
        for (ring_idx, ring) in rings.into_iter().enumerate() {
            let feat_id = id.wrapping_mul(1000).wrapping_add(ring_idx as u64);
            if is_water {
                vectors.water.push(WaterFeature {
                    id: if ring_idx == 0 { id } else { feat_id },
                    is_polygon: true,
                    width_m: 10.0,
                    points_xy: ring,
                });
            } else if is_building {
                let mut bf =
                    make_building_from_tags(if ring_idx == 0 { id } else { feat_id }, &tags, ring);
                if !tags.contains_key("building:levels") && !tags.contains_key("height") {
                    bf.floors = 3;
                    bf.height_m = 10.0;
                }
                vectors.buildings.push(bf);
            }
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
    let mut ways_by_id: HashMap<u64, Vec<[f64; 2]>> = HashMap::new();
    type RawWay = (u64, Vec<[f64; 2]>, HashMap<String, String>);
    let mut raw_ways: Vec<RawWay> = Vec::new();
    let mut raw_relations: Vec<(u64, Vec<u64>, HashMap<String, String>)> = Vec::new();
    let mut rel_way_refs: HashSet<u64> = HashSet::new();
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
            let mut country_code = String::new();
            for (k, v) in n.tags() {
                if k == "place" && matches!(v, "city" | "town" | "village" | "suburb") {
                    place_kind = Some(v.to_string());
                } else if (k == "name:en"
                    || ((k == "int_name" || k == "name") && place_name.is_none()))
                    && !v.trim().is_empty()
                {
                    place_name = Some(v.trim().to_string());
                } else if (k == "addr:country" || k == "is_in:country_code")
                    && country_code.is_empty()
                {
                    country_code = v.trim().to_string();
                }
            }
            if let (Some(kind), Some(name)) = (place_kind, place_name) {
                let side = driving_side_for_country(&country_code).to_string();
                economy_admin.push(EconomyAdminFeature {
                    id: n.id() as u64,
                    kind,
                    name,
                    country_code,
                    driving_side: side,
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
            let mut country_code = String::new();
            for (k, v) in n.tags() {
                if k == "place" && matches!(v, "city" | "town" | "village" | "suburb") {
                    place_kind = Some(v.to_string());
                } else if (k == "name:en"
                    || ((k == "int_name" || k == "name") && place_name.is_none()))
                    && !v.trim().is_empty()
                {
                    place_name = Some(v.trim().to_string());
                } else if (k == "addr:country" || k == "is_in:country_code")
                    && country_code.is_empty()
                {
                    country_code = v.trim().to_string();
                }
            }
            if let (Some(kind), Some(name)) = (place_kind, place_name) {
                let side = driving_side_for_country(&country_code).to_string();
                economy_admin.push(EconomyAdminFeature {
                    id: n.id() as u64,
                    kind,
                    name,
                    country_code,
                    driving_side: side,
                    x,
                    y,
                });
            }
        }
        Element::Way(w) => {
            // Filter by bbox node membership BEFORE allocating any tag HashMap
            // to prevent OOM on country-sized .osm.pbf extracts (Germany, France, Japan).
            if !w.refs().any(|nid| nodes.contains_key(&nid)) {
                return;
            }
            let pts_xy: Vec<[f64; 2]> = w
                .refs()
                .filter_map(|nid| nodes.get(&nid).map(|&(x, y)| [x, y]))
                .collect();
            if pts_xy.len() < 2 {
                return;
            }
            let wid = w.id() as u64;
            let mut is_interesting = false;
            for (k, v) in w.tags() {
                if k == "highway"
                    || k == "building"
                    || k == "railway"
                    || k == "waterway"
                    || (k == "natural" && v == "water")
                {
                    is_interesting = true;
                    break;
                }
            }
            ways_by_id.insert(wid, pts_xy.clone());
            if is_interesting {
                let tags: HashMap<String, String> = w
                    .tags()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect();
                raw_ways.push((wid, pts_xy, tags));
            }
        }
        Element::Relation(rel) => {
            let mut is_water = false;
            let mut is_building = false;
            for (k, v) in rel.tags() {
                if (k == "natural" && v == "water") || k == "waterway" {
                    is_water = true;
                } else if k == "building" {
                    is_building = true;
                }
            }
            if !is_water && !is_building {
                return;
            }
            let outer_ids: Vec<u64> = rel
                .members()
                .filter(|m| {
                    m.member_type == RelMemberType::Way
                        && matches!(m.role().unwrap_or(""), "outer" | "")
                        && ways_by_id.contains_key(&(m.member_id as u64))
                })
                .map(|m| m.member_id as u64)
                .collect();
            if outer_ids.is_empty() {
                return;
            }
            for &wid in &outer_ids {
                rel_way_refs.insert(wid);
            }
            let tags: HashMap<String, String> = rel
                .tags()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
            raw_relations.push((rel.id() as u64, outer_ids, tags));
        }
    })?;

    // Release unneeded ways before assembling vectors
    ways_by_id.retain(|wid, _| rel_way_refs.contains(wid));

    let mut vectors = TileVectors {
        economy_admin,
        ..Default::default()
    };
    for (id, pts_xy, tags) in raw_ways {
        if let Some(highway) = tags.get("highway") {
            push_road_from_tags(&mut vectors.roads, id, highway, &tags, pts_xy);
        } else if tags.contains_key("building") {
            vectors
                .buildings
                .push(make_building_from_tags(id, &tags, pts_xy));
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
                width_m: tags
                    .get("width")
                    .and_then(|v| v.parse::<f32>().ok())
                    .unwrap_or(10.0),
                points_xy: pts_xy,
            });
        }
    }

    for (id, outer_ids, tags) in raw_relations {
        let is_water = tags.get("natural").map(|v| v == "water").unwrap_or(false)
            || tags.contains_key("waterway");
        let is_building = tags.contains_key("building");
        let outer_segs: Vec<Vec<[f64; 2]>> = outer_ids
            .into_iter()
            .filter_map(|wid| ways_by_id.get(&wid).cloned())
            .collect();
        let rings = assemble_multipolygon_rings(&outer_segs);
        for (ring_idx, ring) in rings.into_iter().enumerate() {
            let feat_id = id.wrapping_mul(1000).wrapping_add(ring_idx as u64);
            if is_water {
                vectors.water.push(WaterFeature {
                    id: if ring_idx == 0 { id } else { feat_id },
                    is_polygon: true,
                    width_m: 10.0,
                    points_xy: ring,
                });
            } else if is_building {
                let mut bf =
                    make_building_from_tags(if ring_idx == 0 { id } else { feat_id }, &tags, ring);
                if !tags.contains_key("building:levels") && !tags.contains_key("height") {
                    bf.floors = 3;
                    bf.height_m = 10.0;
                }
                vectors.buildings.push(bf);
            }
        }
    }
    Ok(vectors)
}

fn point_in_poly_2d(x: f64, y: f64, poly: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let mut j = poly.len().saturating_sub(1);
    for i in 0..poly.len() {
        let xi = poly[i][0];
        let yi = poly[i][1];
        let xj = poly[j][0];
        let yj = poly[j][1];
        let dy = yj - yi;
        if (yi > y) != (yj > y) && dy.abs() > 1e-12 && x < (xj - xi) * (y - yi) / dy + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn fill_polygon_in_grid(
    lc: &mut [u8],
    poly: &[[f64; 2]],
    w: usize,
    h: usize,
    tile_size_m: f64,
    code: u8,
) {
    if poly.len() < 3 || w < 2 || h < 2 || tile_size_m <= 0.0 {
        return;
    }
    let scale_x = (w - 1) as f64 / tile_size_m;
    let scale_y = (h - 1) as f64 / tile_size_m;
    let min_px = (poly.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min) * scale_x)
        .floor()
        .clamp(0.0, (w - 1) as f64) as usize;
    let max_px = (poly.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max) * scale_x)
        .ceil()
        .clamp(0.0, (w - 1) as f64) as usize;
    let min_py = (poly.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min) * scale_y)
        .floor()
        .clamp(0.0, (h - 1) as f64) as usize;
    let max_py = (poly.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max) * scale_y)
        .ceil()
        .clamp(0.0, (h - 1) as f64) as usize;

    let mut filled_any = false;
    for py in min_py..=max_py {
        let wy = py as f64 / scale_y;
        for px in min_px..=max_px {
            let wx = px as f64 / scale_x;
            if point_in_poly_2d(wx, wy, poly) {
                lc[py * w + px] = code;
                filled_any = true;
            }
        }
    }
    if !filled_any {
        let cx = poly.iter().map(|p| p[0]).sum::<f64>() / poly.len() as f64;
        let cy = poly.iter().map(|p| p[1]).sum::<f64>() / poly.len() as f64;
        let px = (cx * scale_x).round().clamp(0.0, (w - 1) as f64) as usize;
        let py = (cy * scale_y).round().clamp(0.0, (h - 1) as f64) as usize;
        lc[py * w + px] = code;
    }
}

fn rasterize_line_in_grid(
    lc: &mut [u8],
    pts: &[[f64; 2]],
    w: usize,
    h: usize,
    tile_size_m: f64,
    code: u8,
) {
    if w < 2 || h < 2 || tile_size_m <= 0.0 {
        return;
    }
    let scale_x = (w - 1) as f64 / tile_size_m;
    let scale_y = (h - 1) as f64 / tile_size_m;
    for win in pts.windows(2) {
        let x0 = win[0][0] * scale_x;
        let y0 = win[0][1] * scale_y;
        let x1 = win[1][0] * scale_x;
        let y1 = win[1][1] * scale_y;
        let steps = ((x1 - x0).abs().max((y1 - y0).abs()).ceil() as usize).max(1);
        for s in 0..=steps {
            let t = s as f64 / steps as f64;
            let px = (x0 + (x1 - x0) * t).round().clamp(0.0, (w - 1) as f64) as usize;
            let py = (y0 + (y1 - y0) * t).round().clamp(0.0, (h - 1) as f64) as usize;
            lc[py * w + px] = code;
        }
    }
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
    let wu = w as usize;
    let hu = h as usize;
    let cell_m = (tile_size_m / (wu.saturating_sub(1).max(1) as f64)).max(1.0) as f32;

    for row in 0..hu {
        for col in 0..wu {
            let idx = row * wu + col;
            let e = elev.get(idx).copied().unwrap_or(0.0);
            let e_right = elev
                .get(row * wu + (col + 1).min(wu - 1))
                .copied()
                .unwrap_or(e);
            let e_down = elev
                .get((row + 1).min(hu - 1) * wu + col)
                .copied()
                .unwrap_or(e);
            let grade = ((e_right - e).abs().max((e_down - e).abs())) / cell_m;
            if grade > 0.55 || e > 2000.0 {
                lc[idx] = 6; // rock (alpine or steep cliff)
            } else if grade > 0.16 {
                lc[idx] = 2; // forest
            } else if e < 25.0 {
                lc[idx] = 3; // farmland
            }
        }
    }

    for b in &vectors.buildings {
        if b.footprint_xy.len() >= 3 {
            fill_polygon_in_grid(&mut lc, &b.footprint_xy, wu, hu, tile_size_m, 4);
        }
    }

    for water in &vectors.water {
        if water.is_polygon && water.points_xy.len() >= 3 {
            fill_polygon_in_grid(&mut lc, &water.points_xy, wu, hu, tile_size_m, 5);
        } else {
            rasterize_line_in_grid(&mut lc, &water.points_xy, wu, hu, tile_size_m, 5);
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
    let key = format!("v2:{south:.5},{west:.5},{north:.5},{east:.5}");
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
        .user_agent("WorldForge/0.3.3 (+https://github.com/worldforge)")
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

pub fn supported_geofabrik_countries() -> &'static [&'static str] {
    &[
        "LI", "LU", "MT", "AD", "MC", "CH", "AT", "NL", "DE", "FR", "GB", "UK", "IT", "ES", "NO",
        "SE", "PL", "KR", "KP", "JP", "US", "CA", "AU", "BR", "CN",
    ]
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
        "US" => Some("https://download.geofabrik.de/north-america/us-latest.osm.pbf"),
        "CA" => Some("https://download.geofabrik.de/north-america/canada-latest.osm.pbf"),
        "AU" => Some("https://download.geofabrik.de/australia-oceania/australia-latest.osm.pbf"),
        "BR" => Some("https://download.geofabrik.de/south-america/brazil-latest.osm.pbf"),
        "CN" => Some("https://download.geofabrik.de/asia/china-latest.osm.pbf"),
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
    let mut rand_bytes = [0u8; 8];
    let _ = getrandom::fill(&mut rand_bytes);
    let part_path = dest_dir.join(format!(
        "{}-latest.osm.pbf.part.{}",
        country_code.to_ascii_lowercase(),
        hex::encode(rand_bytes)
    ));
    let out_clone = out_path.clone();
    let len = tokio::task::spawn_blocking(move || -> Result<u64> {
        let client = reqwest::blocking::Client::builder()
            .user_agent("WorldForge/0.3.3 (+https://github.com/legendary-cookie/worldforge)")
            .timeout(std::time::Duration::from_secs(600))
            .build()?;
        let mut resp = client.get(url).send()?.error_for_status()?;
        let mut writer = std::io::BufWriter::new(std::fs::File::create(&part_path)?);
        let copy_res = std::io::copy(&mut resp, &mut writer);
        drop(writer);
        let bytes_copied = match copy_res {
            Ok(n) => n,
            Err(e) => {
                let _ = std::fs::remove_file(&part_path);
                return Err(e.into());
            }
        };
        std::fs::rename(&part_path, &out_clone)?;
        Ok(bytes_copied)
    })
    .await??;
    Ok((out_path, len, false))
}
