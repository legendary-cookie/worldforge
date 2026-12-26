use crate::cache::DiskCache;
use anyhow::Result;
use osmpbf::{BlobDecode, BlobReader, Element, RelMemberType};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use wf_ir::projection::LocalProjector;
use wf_ir::schema::{
    BuildingFeature, EconomyAdminFeature, PropFeature, RailFeature, RoadFeature, TileVectors,
    WaterFeature,
};

/// Real OSM landuse/natural polygon extracted alongside `TileVectors` for rasterization
/// into `landcover.tif` / `landcover.u8` without altering the persisted Parquet contract.
#[derive(Debug, Clone)]
pub struct LandcoverPolygon {
    pub code: u8,
    pub points_xy: Vec<[f64; 2]>,
}

/// Complete OSM extraction bundle including vector features and landcover polygons.
#[derive(Debug, Clone, Default)]
pub struct OsmExtract {
    pub vectors: TileVectors,
    pub landcover_polygons: Vec<LandcoverPolygon>,
}

/// Returns `true` only for motor-vehicle-drivable highway classes.
pub fn is_drivable_highway(highway: &str) -> bool {
    !matches!(
        highway,
        "footway"
            | "cycleway"
            | "path"
            | "steps"
            | "pedestrian"
            | "corridor"
            | "bridleway"
            | "elevator"
            | "platform"
            | "bus_stop"
            | "proposed"
            | "construction"
            | "track"
            | "raceway"
    )
}

/// Returns `true` for pedestrian/cycling walkways rendered visually as non-drivable paths,
/// footbridges (`bridge=yes`), or walkway tunnels/underpasses (`tunnel=yes`).
pub fn is_walkway_highway(highway: &str) -> bool {
    matches!(highway, "footway" | "pedestrian" | "cycleway" | "steps")
}

/// Maps OSM `landuse` / `natural` / `leisure` tags to WorldForge landcover codes:
/// `1` = grass/meadow/heath/park, `2` = forest/wood/scrub, `3` = farmland/vineyard/orchard/sand/beach,
/// `4` = urban (residential/industrial/commercial), `5` = water/wetland, `6` = rock/quarry/glacier.
pub fn landcover_code_from_tag(k: &str, v: &str) -> Option<u8> {
    match (k, v) {
        ("landuse", "forest") | ("natural", "wood") | ("natural", "scrub") => Some(2),
        ("landuse", "farmland" | "vineyard" | "orchard") | ("natural", "sand" | "beach") => Some(3),
        ("landuse", "residential" | "industrial" | "commercial") => Some(4),
        ("landuse", "meadow" | "grass" | "recreation_ground")
        | ("natural", "heath" | "grassland")
        | ("leisure", "park" | "garden" | "nature_reserve" | "recreation_ground") => Some(1),
        ("landuse", "quarry") | ("natural", "bare_rock" | "glacier") => Some(6),
        ("natural", "wetland" | "water") => Some(5),
        _ => None,
    }
}

pub fn landcover_code_from_tags(tags: &HashMap<String, String>) -> Option<u8> {
    if let Some(v) = tags.get("natural")
        && let Some(code) = landcover_code_from_tag("natural", v)
    {
        return Some(code);
    }
    if let Some(v) = tags.get("leisure")
        && let Some(code) = landcover_code_from_tag("leisure", v)
    {
        return Some(code);
    }
    if let Some(v) = tags.get("landuse")
        && let Some(code) = landcover_code_from_tag("landuse", v)
    {
        return Some(code);
    }
    None
}

/// Classifies real OSM architectural/civic/historic landmarks so ETS2/ATS exporters can place
/// authentic cathedrals, churches, castles, towers, monuments, stadiums, stations, and museums.
pub fn classify_landmark_use_kind(tags: &HashMap<String, String>) -> Option<&'static str> {
    let bld = tags.get("building").map(String::as_str).unwrap_or("");
    let amen = tags.get("amenity").map(String::as_str).unwrap_or("");
    let hist = tags.get("historic").map(String::as_str).unwrap_or("");
    let tour = tags.get("tourism").map(String::as_str).unwrap_or("");
    let leis = tags.get("leisure").map(String::as_str).unwrap_or("");
    let man = tags.get("man_made").map(String::as_str).unwrap_or("");
    let rail = tags.get("railway").map(String::as_str).unwrap_or("");

    if matches!(
        bld,
        "church"
            | "cathedral"
            | "chapel"
            | "basilica"
            | "mosque"
            | "temple"
            | "abbey"
            | "monastery"
    ) || amen == "place_of_worship"
    {
        return Some("church");
    }
    if matches!(bld, "castle" | "palace")
        || matches!(hist, "castle" | "fort" | "manor" | "palace" | "citadel")
    {
        return Some("castle");
    }
    if matches!(bld, "stadium" | "grandstand") || matches!(leis, "stadium" | "sports_centre") {
        return Some("stadium");
    }
    if matches!(bld, "train_station" | "transportation") || rail == "station" {
        return Some("station");
    }
    if bld == "tower"
        || matches!(
            man,
            "tower" | "lighthouse" | "water_tower" | "obelisk" | "communications_tower"
        )
        || hist == "city_gate"
    {
        return Some("tower");
    }
    if matches!(hist, "monument" | "memorial") || matches!(tour, "monument" | "artwork") {
        return Some("monument");
    }
    if matches!(
        bld,
        "museum" | "civic" | "government" | "hospital" | "university" | "public" | "theatre"
    ) || matches!(
        amen,
        "townhall"
            | "theatre"
            | "arts_centre"
            | "courthouse"
            | "hospital"
            | "university"
            | "library"
    ) || tour == "museum"
    {
        return Some("civic");
    }
    None
}

fn infer_z_layer(tags: &HashMap<String, String>) -> i8 {
    let explicit_layer = tags.get("layer").and_then(|v| v.parse::<i8>().ok());
    let is_tunnel = tags
        .get("tunnel")
        .map(|v| !matches!(v.as_str(), "no" | "false" | "0" | ""))
        .unwrap_or(false);
    let is_bridge = tags
        .get("bridge")
        .map(|v| !matches!(v.as_str(), "no" | "false" | "0" | ""))
        .unwrap_or(false);
    match explicit_layer {
        Some(l) if l != 0 => l,
        _ if is_tunnel => -1,
        _ if is_bridge => 1,
        _ => 0,
    }
}

fn make_geom_prop(
    id: u64,
    kind: &str,
    subkind: &str,
    points_xy: Vec<[f64; 2]>,
    z_layer: i8,
) -> PropFeature {
    let (cx, cz, heading) = centroid_and_heading(&points_xy);
    PropFeature {
        id,
        kind: kind.to_string(),
        x: cx,
        y: 0.0,
        z: cz,
        heading_rad: heading,
        subkind: subkind.to_string(),
        points_xy,
        z_layer,
    }
}

fn centroid_and_heading(pts: &[[f64; 2]]) -> (f64, f64, f32) {
    if pts.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let n = pts.len() as f64;
    let cx = pts.iter().map(|p| p[0]).sum::<f64>() / n;
    let cz = pts.iter().map(|p| p[1]).sum::<f64>() / n;
    let heading = if pts.len() >= 2 {
        let dx = pts[pts.len() - 1][0] - pts[0][0];
        let dz = pts[pts.len() - 1][1] - pts[0][1];
        (dx.atan2(dz)) as f32
    } else {
        0.0
    };
    (cx, cz, heading)
}

fn is_decorative_service_way(highway: &str, tags: &HashMap<String, String>) -> bool {
    highway == "service"
        && matches!(
            tags.get("service").map(String::as_str),
            Some("driveway" | "parking_aisle")
        )
}

fn push_walkway_or_area_prop(
    props: &mut Vec<PropFeature>,
    id: u64,
    tags: &HashMap<String, String>,
    pts_xy: Vec<[f64; 2]>,
) -> bool {
    if pts_xy.len() < 2 {
        return false;
    }
    if let Some(highway) = tags.get("highway").map(String::as_str) {
        if is_decorative_service_way(highway, tags) {
            let sub = tags
                .get("service")
                .map(String::as_str)
                .unwrap_or("driveway");
            props.push(make_geom_prop(id, "driveway", sub, pts_xy, 0));
            return true;
        }
        if is_walkway_highway(highway) {
            let is_area = tags.get("area").map(String::as_str) == Some("yes") && pts_xy.len() >= 3;
            if is_area {
                props.push(make_geom_prop(id, "plaza", highway, pts_xy, 0));
                return true;
            }
            let z_layer = infer_z_layer(tags);
            let kind = if z_layer > 0 {
                "footbridge"
            } else if z_layer < 0 {
                "walkway_tunnel"
            } else {
                "walkway"
            };
            props.push(make_geom_prop(id, kind, highway, pts_xy, z_layer));
            return true;
        }
    }
    if pts_xy.len() >= 3 {
        if let Some(leis) = tags.get("leisure").map(String::as_str) {
            match leis {
                "park" | "garden" | "recreation_ground" | "nature_reserve" => {
                    props.push(make_geom_prop(id, "park", leis, pts_xy, 0));
                    return true;
                }
                "playground" => {
                    props.push(make_geom_prop(id, "playground", "playground", pts_xy, 0));
                    return true;
                }
                "pitch" => {
                    let sport = tags.get("sport").map(String::as_str).unwrap_or("pitch");
                    props.push(make_geom_prop(id, "pitch", sport, pts_xy, 0));
                    return true;
                }
                _ => {}
            }
        }
        if tags.get("amenity").map(String::as_str) == Some("parking") {
            let psub = tags.get("parking").map(String::as_str).unwrap_or("surface");
            props.push(make_geom_prop(id, "parking", psub, pts_xy, 0));
            return true;
        }
        if tags.get("place").map(String::as_str) == Some("square") {
            props.push(make_geom_prop(id, "plaza", "square", pts_xy, 0));
            return true;
        }
        if matches!(
            tags.get("natural").map(String::as_str),
            Some("beach" | "sand")
        ) {
            props.push(make_geom_prop(id, "landuse_area", "beach", pts_xy, 0));
            return true;
        }
        if matches!(
            tags.get("amenity").map(String::as_str),
            Some("university" | "college" | "school")
        ) {
            props.push(make_geom_prop(id, "landuse_area", "campus", pts_xy, 0));
            return true;
        }
        if let Some(lu) = tags.get("landuse").map(String::as_str) {
            let sub = match lu {
                "industrial" | "commercial" | "retail" | "railway" => Some("industrial"),
                "grass" | "meadow" | "village_green" | "cemetery" => Some("meadow"),
                "forest" => Some("forest"),
                _ => None,
            };
            if let Some(sub) = sub {
                props.push(make_geom_prop(id, "landuse_area", sub, pts_xy, 0));
                return true;
            }
        }
        if tags.get("natural").map(String::as_str) == Some("wood") {
            props.push(make_geom_prop(id, "landuse_area", "forest", pts_xy, 0));
            return true;
        }
    }
    if pts_xy.len() >= 2
        && let Some(bar) = tags.get("barrier").map(String::as_str)
        && matches!(bar, "hedge" | "fence" | "wall")
    {
        let kind = if bar == "hedge" {
            "garden_hedge"
        } else {
            "garden_fence"
        };
        props.push(make_geom_prop(id, kind, bar, pts_xy, 0));
        return true;
    }
    false
}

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

const PROP_ID_NODE: u64 = 1u64 << 60;
const PROP_ID_WAY: u64 = 2u64 << 60;
const PROP_ID_REL: u64 = 3u64 << 60;
const PROP_ID_SIGN: u64 = 4u64 << 60;
const PROP_ID_SHOP: u64 = 6u64 << 60;
const BUILDING_PART_ID_BIT: u64 = 1u64 << 61;

fn is_active_building_part(tags: &HashMap<String, String>) -> bool {
    tags.get("building:part")
        .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "" | "no" | "false"))
        .unwrap_or(false)
}

pub fn parse_min_height_m(tags: &HashMap<String, String>, height_m: f32) -> f32 {
    let raw = if let Some(mh) = tags
        .get("min_height")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let lower = mh.to_ascii_lowercase();
        if let Some(v) = lower
            .strip_suffix("ft")
            .or_else(|| lower.strip_suffix('\''))
        {
            v.trim().parse::<f32>().ok().map(|ft| ft * 0.3048)
        } else if let Some(v) = lower.strip_suffix('m') {
            v.trim().parse::<f32>().ok()
        } else {
            lower.parse::<f32>().ok()
        }
    } else {
        tags.get("building:min_level")
            .and_then(|v| v.trim().parse::<f32>().ok())
            .map(|ml| ml * 3.2)
    };
    raw.unwrap_or(0.0).clamp(0.0, (height_m - 1.5).max(0.0))
}

fn classify_shop_or_poi_category(tags: &HashMap<String, String>) -> Option<&'static str> {
    if let Some(shop) = tags.get("shop").map(|s| s.trim())
        && !shop.is_empty()
        && shop != "no"
    {
        return Some(match shop {
            "supermarket" | "convenience" | "department_store" | "mall" => "market",
            "bakery" | "coffee" | "tea" | "confectionery" => "cafe",
            _ => "shop",
        });
    }
    if let Some(amen) = tags.get("amenity").map(String::as_str) {
        return match amen {
            "restaurant" | "cafe" | "fast_food" | "pub" | "bar" | "food_court" => Some("food"),
            "bank" | "pharmacy" | "cinema" | "theatre" | "library" | "post_office" => Some("civic"),
            "hospital" | "clinic" => Some("hospital"),
            "school" | "university" | "college" => Some("school"),
            _ => None,
        };
    }
    if let Some(tour) = tags.get("tourism").map(String::as_str) {
        return match tour {
            "hotel" | "motel" | "hostel" | "guest_house" => Some("hotel"),
            "museum" | "gallery" | "attraction" => Some("museum"),
            _ => None,
        };
    }
    None
}

fn push_shop_sign_prop(
    props: &mut Vec<PropFeature>,
    id: u64,
    x: f64,
    y: f64,
    tags: &HashMap<String, String>,
) {
    let Some(cat) = classify_shop_or_poi_category(tags) else {
        return;
    };
    let Some(name) = pick_display_name(tags) else {
        return;
    };
    let clean: String = name.replace('|', " ").trim().chars().take(22).collect();
    if clean.len() < 2 {
        return;
    }
    props.push(PropFeature {
        id: PROP_ID_SHOP | (id & 0x0FFF_FFFF_FFFF_FFFF),
        kind: "shop_sign".to_string(),
        x,
        y: 0.0,
        z: y,
        heading_rad: 0.0,
        subkind: format!("{clean}|{cat}"),
        points_xy: Vec::new(),
        z_layer: 0,
    });
}

/// Applies the OSM Simple 3D Buildings rule: when a full-height outer `building=*` shell contains
/// `>= 2` stepped `building:part` centroids inside its footprint, drop the redundant outer box so
/// multi-tier landmarks (Empire State, Marina Bay Sands, One WTC) render their real 3D silhouettes.
pub fn dedup_building_parts(buildings: &mut Vec<BuildingFeature>) {
    const CELL_M: f64 = 100.0;
    let mut part_grid: HashMap<(i32, i32), Vec<[f64; 2]>> = HashMap::new();
    let mut part_count = 0usize;
    for b in buildings.iter() {
        if (b.id & BUILDING_PART_ID_BIT) == 0 || b.footprint_xy.len() < 3 {
            continue;
        }
        let n = b.footprint_xy.len() as f64;
        let cx = b.footprint_xy.iter().map(|p| p[0]).sum::<f64>() / n;
        let cy = b.footprint_xy.iter().map(|p| p[1]).sum::<f64>() / n;
        let gx = (cx / CELL_M).floor() as i32;
        let gy = (cy / CELL_M).floor() as i32;
        part_grid.entry((gx, gy)).or_default().push([cx, cy]);
        part_count += 1;
    }
    if part_count < 2 {
        return;
    }
    buildings.retain(|b| {
        if (b.id & BUILDING_PART_ID_BIT) != 0 || b.footprint_xy.len() < 3 {
            return true;
        }
        let min_x = b
            .footprint_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::INFINITY, f64::min);
        let max_x = b
            .footprint_xy
            .iter()
            .map(|p| p[0])
            .fold(f64::NEG_INFINITY, f64::max);
        let min_y = b
            .footprint_xy
            .iter()
            .map(|p| p[1])
            .fold(f64::INFINITY, f64::min);
        let max_y = b
            .footprint_xy
            .iter()
            .map(|p| p[1])
            .fold(f64::NEG_INFINITY, f64::max);
        let gx0 = (min_x / CELL_M).floor() as i32;
        let gx1 = (max_x / CELL_M).floor() as i32;
        let gy0 = (min_y / CELL_M).floor() as i32;
        let gy1 = (max_y / CELL_M).floor() as i32;
        let mut inside_parts = 0usize;
        for gy in gy0..=gy1 {
            for gx in gx0..=gx1 {
                if let Some(cell) = part_grid.get(&(gx, gy)) {
                    for c in cell {
                        if c[0] >= min_x
                            && c[0] <= max_x
                            && c[1] >= min_y
                            && c[1] <= max_y
                            && point_in_poly_2d(c[0], c[1], &b.footprint_xy)
                        {
                            inside_parts += 1;
                            if inside_parts >= 2 {
                                return false;
                            }
                        }
                    }
                }
            }
        }
        true
    });
}

fn make_point_prop(id: u64, kind: &str, subkind: &str, x: f64, y: f64) -> PropFeature {
    PropFeature {
        id: PROP_ID_NODE | (id & 0x0FFF_FFFF_FFFF_FFFF),
        kind: kind.to_string(),
        x,
        y: 0.0,
        z: y,
        heading_rad: 0.0,
        subkind: subkind.to_string(),
        points_xy: Vec::new(),
        z_layer: 0,
    }
}

fn push_road_name_sign_prop(
    props: &mut Vec<PropFeature>,
    id: u64,
    highway: &str,
    tags: &HashMap<String, String>,
    pts_xy: &[[f64; 2]],
) {
    if pts_xy.len() < 2 {
        return;
    }
    let name = tags
        .get("name:en")
        .or_else(|| tags.get("int_name"))
        .or_else(|| tags.get("name"))
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let route_ref = tags
        .get("ref")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.split(';').next().unwrap_or(s).trim());
    let dest = tags
        .get("destination")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.split(';').next().unwrap_or(s).trim());

    let is_highway = matches!(
        highway,
        "motorway" | "motorway_link" | "trunk" | "trunk_link" | "primary" | "primary_link"
    );
    let label = if is_highway {
        dest.or(name).or(route_ref)
    } else {
        name.or(route_ref)
    };
    let Some(lbl) = label else {
        return;
    };
    // Keep clean short readable sign labels (<= 26 chars) and strip '|' separator so Split('|') never fails!
    let clean_lbl: String = lbl.replace('|', " ").trim().chars().take(26).collect();
    let clean_ref: String = route_ref
        .unwrap_or("")
        .replace('|', " ")
        .trim()
        .chars()
        .take(10)
        .collect();
    if clean_lbl.is_empty() && clean_ref.is_empty() {
        return;
    }
    let subkind = if clean_lbl.is_empty() {
        clean_ref
    } else if clean_ref.is_empty() || clean_ref.eq_ignore_ascii_case(&clean_lbl) {
        clean_lbl
    } else {
        format!("{clean_lbl}|{clean_ref}")
    };
    let kind = if is_highway {
        "highway_sign"
    } else {
        "street_sign"
    };
    let mid_idx = pts_xy.len() / 2;
    let p0 = pts_xy[mid_idx.saturating_sub(1)];
    let p1 = pts_xy[mid_idx.min(pts_xy.len() - 1)];
    let cx = (p0[0] + p1[0]) * 0.5;
    let cz = (p0[1] + p1[1]) * 0.5;
    let heading = ((p1[0] - p0[0]).atan2(p1[1] - p0[1])) as f32;
    props.push(PropFeature {
        id: PROP_ID_SIGN | (id & 0x0FFF_FFFF_FFFF_FFFF),
        kind: kind.to_string(),
        x: cx,
        y: 0.0,
        z: cz,
        heading_rad: heading,
        subkind,
        points_xy: vec![p0, p1],
        z_layer: infer_z_layer(tags),
    });
}

fn push_road_from_tags(
    roads: &mut Vec<RoadFeature>,
    props: &mut Vec<PropFeature>,
    id: u64,
    highway: &str,
    tags: &HashMap<String, String>,
    pts_xy: Vec<[f64; 2]>,
) {
    if !is_drivable_highway(highway) {
        return;
    }
    push_road_name_sign_prop(props, id, highway, tags, &pts_xy);
    let lanes = parse_lanes(tags.get("lanes").map(String::as_str));
    let speed_kph = parse_maxspeed_kph(tags.get("maxspeed").map(String::as_str), highway);
    let z_layer = infer_z_layer(tags);
    let oneway_tag = tags.get("oneway").map(String::as_str).unwrap_or("");
    let oneway = match oneway_tag {
        "yes" | "true" | "1" | "-1" => true,
        "no" | "false" | "0" => false,
        _ => {
            highway == "motorway" || tags.get("junction").map(String::as_str) == Some("roundabout")
        }
    };
    let surface = tags
        .get("surface")
        .cloned()
        .unwrap_or_else(|| "asphalt".to_string());
    let name = pick_display_name(tags).unwrap_or_default();
    let route_ref = tags
        .get("ref")
        .map(|s| s.split(';').next().unwrap_or(s).trim().to_string())
        .unwrap_or_default();
    let bridge_structure = tags
        .get("bridge:structure")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            tags.get("bridge")
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| {
                    matches!(
                        s.as_str(),
                        "suspension" | "cable-stayed" | "arch" | "truss" | "viaduct"
                    )
                })
        })
        .unwrap_or_default();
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
        name,
        route_ref,
        bridge_structure,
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
    let min_height_m = parse_min_height_m(tags, height_m);
    let landmark_cls = classify_landmark_use_kind(tags);
    let raw_use = tags
        .get("building")
        .or_else(|| tags.get("building:part"))
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "yes".to_string());
    let use_kind = if let Some(lm) = landmark_cls {
        lm.to_string()
    } else if raw_use == "yes" || raw_use.is_empty() {
        if tags.contains_key("shop") {
            "shop".to_string()
        } else if matches!(
            tags.get("tourism").map(String::as_str),
            Some("hotel" | "motel" | "guest_house" | "hostel")
        ) {
            "hotel".to_string()
        } else if matches!(
            tags.get("amenity").map(String::as_str),
            Some("school" | "kindergarten" | "college")
        ) {
            "school".to_string()
        } else if matches!(
            tags.get("amenity").map(String::as_str),
            Some("hospital" | "clinic")
        ) {
            "hospital".to_string()
        } else if matches!(
            tags.get("amenity").map(String::as_str),
            Some("restaurant" | "cafe" | "fast_food" | "bank" | "pharmacy" | "supermarket")
        ) {
            "shop".to_string()
        } else {
            "yes".to_string()
        }
    } else {
        raw_use
    };
    let wall_col = tags
        .get("building:colour")
        .map(|s| s.trim().to_ascii_lowercase());
    let roof_col = tags
        .get("roof:colour")
        .map(|s| s.trim().to_ascii_lowercase());
    let combined_color = match (wall_col.as_deref(), roof_col.as_deref()) {
        (Some(w), Some(r)) if !w.is_empty() && !r.is_empty() => format!("wall:{w}|roof:{r}"),
        (Some(w), _) if !w.is_empty() => format!("wall:{w}"),
        (_, Some(r)) if !r.is_empty() => format!("roof:{r}"),
        _ => String::new(),
    };
    let material = tags
        .get("building:material")
        .or_else(|| tags.get("building:facade:material"))
        .or_else(|| tags.get("roof:material"))
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let bld_name = pick_display_name(tags).unwrap_or_default();
    let house_no = tags.get("addr:housenumber").map(|s| s.trim()).unwrap_or("");
    let street = tags.get("addr:street").map(|s| s.trim()).unwrap_or("");
    let address = match (house_no.is_empty(), street.is_empty()) {
        (false, false) => format!("{house_no} {street}"),
        (true, false) => street.to_string(),
        _ => String::new(),
    };
    BuildingFeature {
        id,
        height_m,
        min_height_m,
        ground_y: 0.0,
        floors,
        roof_shape: tags
            .get("roof:shape")
            .cloned()
            .unwrap_or_else(|| "flat".to_string()),
        roof_color: combined_color,
        material,
        use_kind,
        landmark: landmark_cls.is_some() || tags.contains_key("wikidata"),
        footprint_xy,
        name: bld_name,
        address,
    }
}

pub fn parse_overpass_json(raw: &str, proj: &LocalProjector) -> Result<TileVectors> {
    Ok(parse_overpass_json_full(raw, proj)?.vectors)
}

pub fn parse_overpass_json_full(raw: &str, proj: &LocalProjector) -> Result<OsmExtract> {
    let parsed: OverpassResponse = serde_json::from_str(raw)?;
    let mut nodes: HashMap<u64, (f64, f64)> = HashMap::new();
    let mut vectors = TileVectors::default();
    let mut landcover_polygons = Vec::new();
    for el in &parsed.elements {
        if let OverpassElement::Node { id, lat, lon, tags } = el {
            let (x, y) = proj.project(*lat, *lon);
            nodes.insert(*id, (x, y));
            if let Some(place) = tags.get("place")
                && matches!(
                    place.as_str(),
                    "city" | "town" | "village" | "suburb" | "quarter" | "neighbourhood" | "hamlet"
                )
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
            let amen = tags.get("amenity").map(String::as_str);
            let hwy = tags.get("highway").map(String::as_str);
            let hist = tags.get("historic").map(String::as_str);
            let tour = tags.get("tourism").map(String::as_str);
            let leis = tags.get("leisure").map(String::as_str);
            if amen == Some("fuel") {
                vectors.props.push(make_point_prop(*id, "fuel", "", x, y));
            } else if amen == Some("ferry_terminal") {
                vectors
                    .props
                    .push(make_point_prop(*id, "ferry_terminal", "", x, y));
            } else if matches!(hwy, Some("services" | "rest_area")) {
                vectors
                    .props
                    .push(make_point_prop(*id, "rest_area", "", x, y));
            } else if amen == Some("fountain") {
                vectors
                    .props
                    .push(make_point_prop(*id, "fountain", "fountain", x, y));
            } else if matches!(hist, Some("monument" | "memorial"))
                || matches!(tour, Some("monument" | "artwork"))
            {
                vectors.props.push(make_point_prop(
                    *id,
                    "monument",
                    hist.or(tour).unwrap_or("monument"),
                    x,
                    y,
                ));
            } else if leis == Some("playground") {
                vectors
                    .props
                    .push(make_point_prop(*id, "playground", "playground", x, y));
            } else if hwy == Some("bus_stop") {
                vectors
                    .props
                    .push(make_point_prop(*id, "bus_stop", "bus_stop", x, y));
            } else if amen == Some("cafe") {
                vectors
                    .props
                    .push(make_point_prop(*id, "cafe", "cafe", x, y));
            } else if amen == Some("bicycle_parking") {
                vectors
                    .props
                    .push(make_point_prop(*id, "bike_parking", "bike_parking", x, y));
            } else if tags.get("shop").map(String::as_str) == Some("kiosk") {
                vectors
                    .props
                    .push(make_point_prop(*id, "kiosk", "kiosk", x, y));
            } else if hwy == Some("crossing") {
                vectors.props.push(make_point_prop(
                    *id,
                    "crosswalk",
                    tags.get("crossing").map(String::as_str).unwrap_or("zebra"),
                    x,
                    y,
                ));
            }
            push_shop_sign_prop(&mut vectors.props, *id, x, y, tags);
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
                let is_poly_candidate = tags.contains_key("building")
                    || is_active_building_part(&tags)
                    || tags.contains_key("waterway")
                    || tags.contains_key("natural")
                    || tags.contains_key("landuse")
                    || tags.contains_key("leisure")
                    || tags.contains_key("amenity")
                    || tags.contains_key("place")
                    || tags.is_empty();
                let is_road_or_rail = tags.contains_key("highway") || tags.contains_key("railway");
                if is_poly_candidate || !is_road_or_rail {
                    ways_by_id.insert(id, pts_xy.clone());
                }
                if let Some(highway) = tags.get("highway") {
                    if is_decorative_service_way(highway, &tags) || is_walkway_highway(highway) {
                        push_walkway_or_area_prop(
                            &mut vectors.props,
                            PROP_ID_WAY | (id & 0x0FFF_FFFF_FFFF_FFFF),
                            &tags,
                            pts_xy,
                        );
                    } else {
                        push_road_from_tags(
                            &mut vectors.roads,
                            &mut vectors.props,
                            id,
                            highway,
                            &tags,
                            pts_xy,
                        );
                    }
                } else if tags.contains_key("building") || is_active_building_part(&tags) {
                    let is_part = !tags.contains_key("building") && is_active_building_part(&tags);
                    let bid = if is_part {
                        BUILDING_PART_ID_BIT | (id & 0x1FFF_FFFF_FFFF_FFFF)
                    } else {
                        id
                    };
                    let (cx, cy, _) = centroid_and_heading(&pts_xy);
                    push_shop_sign_prop(&mut vectors.props, id, cx, cy, &tags);
                    vectors
                        .buildings
                        .push(make_building_from_tags(bid, &tags, pts_xy));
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
                } else {
                    if pts_xy.len() >= 3
                        && let Some(code) = landcover_code_from_tags(&tags)
                    {
                        landcover_polygons.push(LandcoverPolygon {
                            code,
                            points_xy: pts_xy.clone(),
                        });
                    }
                    push_walkway_or_area_prop(
                        &mut vectors.props,
                        PROP_ID_WAY | (id & 0x0FFF_FFFF_FFFF_FFFF),
                        &tags,
                        pts_xy,
                    );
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
        let is_bpart = !tags.contains_key("building") && is_active_building_part(&tags);
        let is_building = tags.contains_key("building") || is_bpart;
        let is_area_prop = matches!(
            tags.get("leisure").map(String::as_str),
            Some(
                "park"
                    | "garden"
                    | "playground"
                    | "pitch"
                    | "recreation_ground"
                    | "nature_reserve"
                    | "stadium"
            )
        ) || matches!(
            tags.get("amenity").map(String::as_str),
            Some("parking" | "university" | "college" | "school")
        ) || matches!(
            tags.get("landuse").map(String::as_str),
            Some(
                "industrial"
                    | "commercial"
                    | "retail"
                    | "railway"
                    | "meadow"
                    | "grass"
                    | "village_green"
                    | "forest"
                    | "cemetery"
            )
        ) || matches!(
            tags.get("natural").map(String::as_str),
            Some("beach" | "sand" | "wood")
        ) || tags.get("place").map(String::as_str) == Some("square");
        let lc_code = if !is_water && !is_building {
            landcover_code_from_tags(&tags)
        } else {
            None
        };
        if !is_water && !is_building && !is_area_prop && lc_code.is_none() {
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
            let out_id = if ring_idx == 0 { id } else { feat_id };
            if is_water {
                vectors.water.push(WaterFeature {
                    id: out_id,
                    is_polygon: true,
                    width_m: 10.0,
                    points_xy: ring,
                });
            } else if is_building {
                let bid = if is_bpart {
                    BUILDING_PART_ID_BIT | (out_id & 0x1FFF_FFFF_FFFF_FFFF)
                } else {
                    out_id
                };
                let mut bf = make_building_from_tags(bid, &tags, ring);
                if !tags.contains_key("building:levels") && !tags.contains_key("height") {
                    bf.floors = 3;
                    bf.height_m = 10.0;
                }
                vectors.buildings.push(bf);
            } else {
                if let Some(code) = lc_code {
                    landcover_polygons.push(LandcoverPolygon {
                        code,
                        points_xy: ring.clone(),
                    });
                }
                if is_area_prop {
                    push_walkway_or_area_prop(
                        &mut vectors.props,
                        PROP_ID_REL | (out_id & 0x0FFF_FFFF_FFFF_FFFF),
                        &tags,
                        ring,
                    );
                }
            }
        }
    }
    dedup_building_parts(&mut vectors.buildings);
    Ok(OsmExtract {
        vectors,
        landcover_polygons,
    })
}

fn record_pbf_node_features<'a>(
    id: u64,
    x: f64,
    y: f64,
    tags: impl Iterator<Item = (&'a str, &'a str)>,
    economy_admin: &mut Vec<EconomyAdminFeature>,
    props: &mut Vec<PropFeature>,
) {
    let mut place_kind = None;
    let mut place_name = None;
    let mut country_code = String::new();
    let mut poi_kind: Option<(&'static str, String)> = None;
    let mut shop_cat: Option<&'static str> = None;
    let mut is_crossing = false;
    let mut crossing_sub: Option<String> = None;
    for (k, v) in tags {
        if k == "place"
            && matches!(
                v,
                "city" | "town" | "village" | "suburb" | "quarter" | "neighbourhood" | "hamlet"
            )
        {
            place_kind = Some(v.to_string());
        } else if (k == "name:en" || ((k == "int_name" || k == "name") && place_name.is_none()))
            && !v.trim().is_empty()
        {
            place_name = Some(v.trim().to_string());
        } else if (k == "addr:country" || k == "is_in:country_code") && country_code.is_empty() {
            country_code = v.trim().to_string();
        } else if k == "amenity" && v == "fuel" {
            poi_kind = Some(("fuel", String::new()));
        } else if k == "amenity" && v == "ferry_terminal" {
            poi_kind = Some(("ferry_terminal", String::new()));
        } else if k == "highway" && matches!(v, "services" | "rest_area") && poi_kind.is_none() {
            poi_kind = Some(("rest_area", String::new()));
        } else if k == "amenity" && v == "fountain" && poi_kind.is_none() {
            poi_kind = Some(("fountain", "fountain".to_string()));
        } else if ((k == "historic" && matches!(v, "monument" | "memorial"))
            || (k == "tourism" && matches!(v, "monument" | "artwork")))
            && poi_kind.is_none()
        {
            poi_kind = Some(("monument", v.to_string()));
        } else if k == "leisure" && v == "playground" && poi_kind.is_none() {
            poi_kind = Some(("playground", "playground".to_string()));
        } else if k == "highway" && v == "bus_stop" && poi_kind.is_none() {
            poi_kind = Some(("bus_stop", "bus_stop".to_string()));
        } else if k == "amenity" && v == "cafe" && poi_kind.is_none() {
            poi_kind = Some(("cafe", "cafe".to_string()));
            shop_cat = Some("food");
        } else if k == "amenity" && v == "bicycle_parking" && poi_kind.is_none() {
            poi_kind = Some(("bike_parking", "bike_parking".to_string()));
        } else if k == "shop" && v == "kiosk" && poi_kind.is_none() {
            poi_kind = Some(("kiosk", "kiosk".to_string()));
            shop_cat = Some("shop");
        } else if k == "highway" && v == "crossing" {
            is_crossing = true;
        } else if k == "crossing" && !v.trim().is_empty() {
            crossing_sub = Some(v.trim().to_string());
        } else if k == "shop" && !v.trim().is_empty() && v != "no" && shop_cat.is_none() {
            shop_cat = Some(match v {
                "supermarket" | "convenience" | "department_store" | "mall" => "market",
                "bakery" | "coffee" | "tea" | "confectionery" => "cafe",
                _ => "shop",
            });
        } else if k == "amenity" && shop_cat.is_none() {
            shop_cat = match v {
                "restaurant" | "cafe" | "fast_food" | "pub" | "bar" | "food_court" => Some("food"),
                "bank" | "pharmacy" | "cinema" | "theatre" | "library" | "post_office" => {
                    Some("civic")
                }
                "hospital" | "clinic" => Some("hospital"),
                "school" | "university" | "college" => Some("school"),
                _ => None,
            };
        } else if k == "tourism" && shop_cat.is_none() {
            shop_cat = match v {
                "hotel" | "motel" | "hostel" | "guest_house" => Some("hotel"),
                "museum" | "gallery" | "attraction" => Some("museum"),
                _ => None,
            };
        }
    }
    if poi_kind.is_none() && is_crossing {
        poi_kind = Some((
            "crosswalk",
            crossing_sub.unwrap_or_else(|| "zebra".to_string()),
        ));
    }
    if let (Some(cat), Some(name)) = (shop_cat, place_name.as_deref()) {
        let clean: String = name.replace('|', " ").trim().chars().take(22).collect();
        if clean.len() >= 2 {
            props.push(PropFeature {
                id: PROP_ID_SHOP | (id & 0x0FFF_FFFF_FFFF_FFFF),
                kind: "shop_sign".to_string(),
                x,
                y: 0.0,
                z: y,
                heading_rad: 0.0,
                subkind: format!("{clean}|{cat}"),
                points_xy: Vec::new(),
                z_layer: 0,
            });
        }
    }
    if let (Some(kind), Some(name)) = (place_kind, place_name) {
        let side = driving_side_for_country(&country_code).to_string();
        economy_admin.push(EconomyAdminFeature {
            id,
            kind,
            name,
            country_code,
            driving_side: side,
            x,
            y,
        });
    }
    if let Some((kind, sub)) = poi_kind {
        props.push(make_point_prop(id, kind, &sub, x, y));
    }
}

pub fn read_osm_pbf(path: &Path, proj: &LocalProjector) -> Result<TileVectors> {
    read_osm_pbf_bbox(path, proj, -90.0, -180.0, 90.0, 180.0)
}

pub fn classify_pbf_way_tags<'a, I>(tags: I) -> (bool, bool)
where
    I: IntoIterator<Item = (&'a str, &'a str)>,
{
    let mut has_drivable_highway = false;
    let mut is_railway = false;
    let mut has_road_or_rail = false;
    let mut has_poly_tag = false;
    let mut has_any_tag = false;
    let mut is_interesting = false;
    for (k, v) in tags {
        has_any_tag = true;
        if k == "highway" {
            has_road_or_rail = true;
            if is_drivable_highway(v) || is_walkway_highway(v) {
                has_drivable_highway = true;
                is_interesting = true;
            }
        } else if k == "railway" {
            has_road_or_rail = true;
            is_railway = true;
            is_interesting = true;
        } else if k == "building"
            || (k == "building:part" && !matches!(v, "" | "no" | "false"))
            || k == "waterway"
            || (k == "natural" && v == "water")
            || (k == "leisure"
                && matches!(
                    v,
                    "park"
                        | "garden"
                        | "playground"
                        | "pitch"
                        | "recreation_ground"
                        | "nature_reserve"
                        | "stadium"
                ))
            || (k == "amenity" && matches!(v, "parking" | "university" | "college" | "school"))
            || (k == "landuse"
                && matches!(
                    v,
                    "industrial"
                        | "commercial"
                        | "retail"
                        | "railway"
                        | "meadow"
                        | "grass"
                        | "village_green"
                        | "forest"
                        | "cemetery"
                ))
            || (k == "natural" && matches!(v, "beach" | "sand" | "wood"))
            || (k == "place" && v == "square")
            || (k == "barrier" && matches!(v, "hedge" | "fence" | "wall"))
            || landcover_code_from_tag(k, v).is_some()
        {
            has_poly_tag = true;
            is_interesting = true;
        }
    }
    let keep_for_rel = has_poly_tag || !has_any_tag || !has_road_or_rail;
    let admit_way =
        is_interesting && (has_drivable_highway || is_railway || has_poly_tag || !has_road_or_rail);
    (keep_for_rel, admit_way)
}

pub fn read_osm_pbf_bbox(
    path: &Path,
    proj: &LocalProjector,
    south: f64,
    west: f64,
    north: f64,
    east: f64,
) -> Result<TileVectors> {
    Ok(read_osm_pbf_bbox_full(path, proj, south, west, north, east)?.vectors)
}

pub fn read_osm_pbf_bbox_full(
    path: &Path,
    proj: &LocalProjector,
    south: f64,
    west: f64,
    north: f64,
    east: f64,
) -> Result<OsmExtract> {
    read_osm_pbf_bboxes_bounded(
        path,
        proj,
        &[[south, west, north, east]],
        1.0,
        None,
        2_500_000,
        300_000,
    )
}

/// Multi-bbox, scale-aware, memory-bounded, cancellable PBF reader (P0-02 & P1-02):
/// - Accepts multiple `[south, west, north, east]` boxes (e.g. dual antimeridian intervals!)
/// - Filters minor roads & non-landmark buildings DURING streaming on macro scales (`>= 50x`)
/// - Enforces explicit `max_nodes` / `max_ways` ceilings and periodic `cancel` checkpoints so
///   planet/continental `.osm.pbf` files can never OOM or hang the server!
pub fn read_osm_pbf_bboxes_bounded(
    path: &Path,
    proj: &LocalProjector,
    bboxes: &[[f64; 4]],
    scale_divisor: f64,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    max_nodes: usize,
    max_ways: usize,
) -> Result<OsmExtract> {
    use std::sync::atomic::Ordering;
    let padded_boxes: Vec<[f64; 4]> = bboxes
        .iter()
        .map(|&[s, w, n, e]| [s - 0.02, w - 0.02, n + 0.02, e + 0.02])
        .collect();
    let in_any_bbox = |lat: f64, lon: f64| -> bool {
        padded_boxes
            .iter()
            .any(|&[s, w, n, e]| lat >= s && lat <= n && lon >= w && lon <= e)
    };
    let macro_scale = scale_divisor >= 19.0;
    let continental_scale = scale_divisor >= 50.0;
    let max_relations = (max_ways / 4).max(4096);
    let max_coords = max_ways.saturating_mul(24);

    // Use BlobReader instead of ElementReader::for_each so cancellation or ceiling hits stop
    // disk/decompression traversal IMMEDIATELY on the current blob (P0-C, P1-E)!
    let reader = BlobReader::from_path(path)?;
    let mut nodes: HashMap<i64, (f64, f64)> = HashMap::new();
    let mut economy_admin = Vec::new();
    let mut props = Vec::new();
    let mut ways_by_id: HashMap<u64, Vec<[f64; 2]>> = HashMap::new();
    type RawWay = (u64, Vec<[f64; 2]>, HashMap<String, String>);
    let mut raw_ways: Vec<RawWay> = Vec::new();
    let mut raw_relations: Vec<(u64, Vec<u64>, HashMap<String, String>)> = Vec::new();
    let mut rel_way_refs: HashSet<u64> = HashSet::new();
    let mut total_way_coords = 0usize;
    let mut seen_elements = 0usize;
    let mut aborted_reason: Option<&'static str> = None;

    'blobs: for blob_res in reader {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            aborted_reason = Some("cancelled");
            break 'blobs;
        }
        let blob = blob_res?;
        let block = match blob.decode()? {
            BlobDecode::OsmData(block) => block,
            BlobDecode::OsmHeader(_) | BlobDecode::Unknown(_) => continue,
        };
        for el in block.elements() {
            seen_elements += 1;
            if seen_elements.is_multiple_of(8192)
                && cancel.is_some_and(|c| c.load(Ordering::Relaxed))
            {
                aborted_reason = Some("cancelled");
                break 'blobs;
            }
            match el {
                Element::Node(n) => {
                    if !in_any_bbox(n.lat(), n.lon()) {
                        continue;
                    }
                    if nodes.len() >= max_nodes {
                        aborted_reason = Some("node_limit");
                        break 'blobs;
                    }
                    let (x, y) = proj.project(n.lat(), n.lon());
                    nodes.insert(n.id(), (x, y));
                    if props.len() < max_ways {
                        record_pbf_node_features(
                            n.id() as u64,
                            x,
                            y,
                            n.tags(),
                            &mut economy_admin,
                            &mut props,
                        );
                    }
                }
                Element::DenseNode(n) => {
                    if !in_any_bbox(n.lat(), n.lon()) {
                        continue;
                    }
                    if nodes.len() >= max_nodes {
                        aborted_reason = Some("node_limit");
                        break 'blobs;
                    }
                    let (x, y) = proj.project(n.lat(), n.lon());
                    nodes.insert(n.id(), (x, y));
                    if props.len() < max_ways {
                        record_pbf_node_features(
                            n.id() as u64,
                            x,
                            y,
                            n.tags(),
                            &mut economy_admin,
                            &mut props,
                        );
                    }
                }
                Element::Way(w) => {
                    // Filter by bbox node membership BEFORE allocating any tag HashMap
                    if !w.refs().any(|nid| nodes.contains_key(&nid)) {
                        continue;
                    }
                    // On macro/continental scales, prune minor roads & non-landmark buildings DURING PBF pass!
                    if macro_scale {
                        let mut keep_macro = false;
                        for (k, v) in w.tags() {
                            if k == "highway"
                                && matches!(
                                    v,
                                    "motorway"
                                        | "motorway_link"
                                        | "trunk"
                                        | "trunk_link"
                                        | "primary"
                                        | "primary_link"
                                )
                            {
                                keep_macro = true;
                                break;
                            }
                            if (k == "natural" && v == "water")
                                || k == "railway"
                                || k == "landuse"
                                || (!continental_scale && k == "building")
                                || (continental_scale
                                    && matches!(k, "tourism" | "historic" | "aeroway" | "man_made"))
                            {
                                keep_macro = true;
                                break;
                            }
                        }
                        if !keep_macro {
                            continue;
                        }
                    }
                    let pts_xy: Vec<[f64; 2]> = w
                        .refs()
                        .filter_map(|nid| nodes.get(&nid).map(|&(x, y)| [x, y]))
                        .collect();
                    if pts_xy.len() < 2 {
                        continue;
                    }
                    let wid = w.id() as u64;
                    let (keep_for_rel, admit_way) = classify_pbf_way_tags(w.tags());
                    if keep_for_rel {
                        if ways_by_id.len() >= max_ways {
                            aborted_reason = Some("way_limit");
                            break 'blobs;
                        }
                        total_way_coords = total_way_coords.saturating_add(pts_xy.len());
                        if total_way_coords > max_coords {
                            aborted_reason = Some("coord_limit");
                            break 'blobs;
                        }
                        ways_by_id.insert(wid, pts_xy.clone());
                    }
                    if admit_way {
                        if raw_ways.len() >= max_ways {
                            aborted_reason = Some("way_limit");
                            break 'blobs;
                        }
                        total_way_coords = total_way_coords.saturating_add(pts_xy.len());
                        if total_way_coords > max_coords {
                            aborted_reason = Some("coord_limit");
                            break 'blobs;
                        }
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
                    let mut is_landcover = false;
                    let mut is_area_prop = false;
                    for (k, v) in rel.tags() {
                        if (k == "natural" && v == "water") || k == "waterway" {
                            is_water = true;
                        } else if !continental_scale
                            && (k == "building"
                                || (k == "building:part" && !matches!(v, "" | "no" | "false")))
                        {
                            is_building = true;
                        } else if !continental_scale
                            && ((k == "leisure"
                                && matches!(
                                    v,
                                    "park"
                                        | "garden"
                                        | "playground"
                                        | "pitch"
                                        | "recreation_ground"
                                        | "nature_reserve"
                                ))
                                || (k == "amenity"
                                    && matches!(
                                        v,
                                        "parking" | "university" | "college" | "school"
                                    ))
                                || (k == "landuse"
                                    && matches!(
                                        v,
                                        "industrial"
                                            | "commercial"
                                            | "retail"
                                            | "railway"
                                            | "meadow"
                                            | "grass"
                                            | "village_green"
                                            | "forest"
                                            | "cemetery"
                                    ))
                                || (k == "natural" && matches!(v, "beach" | "sand" | "wood"))
                                || (k == "place" && v == "square"))
                        {
                            is_area_prop = true;
                        }
                        if landcover_code_from_tag(k, v).is_some() {
                            is_landcover = true;
                        }
                    }
                    if !is_water && !is_building && !is_landcover && !is_area_prop {
                        continue;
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
                        continue;
                    }
                    if raw_relations.len() >= max_relations {
                        aborted_reason = Some("relation_limit");
                        break 'blobs;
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
            }
        }
    }

    match aborted_reason {
        Some("cancelled") => anyhow::bail!("Build cancelled by user during PBF read"),
        Some("node_limit") => anyhow::bail!(
            "Local .osm.pbf region exceeds safe in-memory node ceiling ({max_nodes} nodes). Use a smaller region/country extract, a coarser scale, or a pre-filtered arterial .osm.pbf."
        ),
        Some("way_limit") => anyhow::bail!(
            "Local .osm.pbf region exceeds safe in-memory way ceiling ({max_ways} ways). Use a smaller region/country extract, a coarser scale, or a pre-filtered arterial .osm.pbf."
        ),
        Some("coord_limit") => anyhow::bail!(
            "Local .osm.pbf region exceeds safe in-memory geometry vertex ceiling ({max_coords} vertices). Use a smaller region/country extract, a coarser scale, or a pre-filtered arterial .osm.pbf."
        ),
        Some("relation_limit") => anyhow::bail!(
            "Local .osm.pbf region exceeds safe in-memory multipolygon relation ceiling ({max_relations} relations). Use a smaller region/country extract or a coarser scale."
        ),
        _ => {}
    }

    // Release unneeded ways before assembling vectors
    ways_by_id.retain(|wid, _| rel_way_refs.contains(wid));

    let mut vectors = TileVectors {
        economy_admin,
        props,
        ..Default::default()
    };
    let mut landcover_polygons = Vec::new();
    for (id, pts_xy, tags) in raw_ways {
        if let Some(highway) = tags.get("highway") {
            if is_decorative_service_way(highway, &tags) || is_walkway_highway(highway) {
                push_walkway_or_area_prop(
                    &mut vectors.props,
                    PROP_ID_WAY | (id & 0x0FFF_FFFF_FFFF_FFFF),
                    &tags,
                    pts_xy,
                );
            } else {
                push_road_from_tags(
                    &mut vectors.roads,
                    &mut vectors.props,
                    id,
                    highway,
                    &tags,
                    pts_xy,
                );
            }
        } else if tags.contains_key("building") || is_active_building_part(&tags) {
            let is_part = !tags.contains_key("building") && is_active_building_part(&tags);
            let bid = if is_part {
                BUILDING_PART_ID_BIT | (id & 0x1FFF_FFFF_FFFF_FFFF)
            } else {
                id
            };
            let (cx, cy, _) = centroid_and_heading(&pts_xy);
            push_shop_sign_prop(&mut vectors.props, id, cx, cy, &tags);
            vectors
                .buildings
                .push(make_building_from_tags(bid, &tags, pts_xy));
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
        } else {
            if pts_xy.len() >= 3
                && let Some(code) = landcover_code_from_tags(&tags)
            {
                landcover_polygons.push(LandcoverPolygon {
                    code,
                    points_xy: pts_xy.clone(),
                });
            }
            push_walkway_or_area_prop(
                &mut vectors.props,
                PROP_ID_WAY | (id & 0x0FFF_FFFF_FFFF_FFFF),
                &tags,
                pts_xy,
            );
        }
    }

    for (id, outer_ids, tags) in raw_relations {
        let is_water = tags.get("natural").map(|v| v == "water").unwrap_or(false)
            || tags.contains_key("waterway");
        let is_bpart = !tags.contains_key("building") && is_active_building_part(&tags);
        let is_building = tags.contains_key("building") || is_bpart;
        let is_area_prop = matches!(
            tags.get("leisure").map(String::as_str),
            Some(
                "park"
                    | "garden"
                    | "playground"
                    | "pitch"
                    | "recreation_ground"
                    | "nature_reserve"
                    | "stadium"
            )
        ) || matches!(
            tags.get("amenity").map(String::as_str),
            Some("parking" | "university" | "college" | "school")
        ) || matches!(
            tags.get("landuse").map(String::as_str),
            Some(
                "industrial"
                    | "commercial"
                    | "retail"
                    | "railway"
                    | "meadow"
                    | "grass"
                    | "village_green"
                    | "forest"
                    | "cemetery"
            )
        ) || matches!(
            tags.get("natural").map(String::as_str),
            Some("beach" | "sand" | "wood")
        ) || tags.get("place").map(String::as_str) == Some("square");
        let lc_code = if !is_water && !is_building {
            landcover_code_from_tags(&tags)
        } else {
            None
        };
        let outer_segs: Vec<Vec<[f64; 2]>> = outer_ids
            .into_iter()
            .filter_map(|wid| ways_by_id.get(&wid).cloned())
            .collect();
        let rings = assemble_multipolygon_rings(&outer_segs);
        for (ring_idx, ring) in rings.into_iter().enumerate() {
            let feat_id = id.wrapping_mul(1000).wrapping_add(ring_idx as u64);
            let out_id = if ring_idx == 0 { id } else { feat_id };
            if is_water {
                vectors.water.push(WaterFeature {
                    id: out_id,
                    is_polygon: true,
                    width_m: 10.0,
                    points_xy: ring,
                });
            } else if is_building {
                let bid = if is_bpart {
                    BUILDING_PART_ID_BIT | (out_id & 0x1FFF_FFFF_FFFF_FFFF)
                } else {
                    out_id
                };
                let mut bf = make_building_from_tags(bid, &tags, ring);
                if !tags.contains_key("building:levels") && !tags.contains_key("height") {
                    bf.floors = 3;
                    bf.height_m = 10.0;
                }
                vectors.buildings.push(bf);
            } else {
                if let Some(code) = lc_code {
                    landcover_polygons.push(LandcoverPolygon {
                        code,
                        points_xy: ring.clone(),
                    });
                }
                if is_area_prop {
                    push_walkway_or_area_prop(
                        &mut vectors.props,
                        PROP_ID_REL | (out_id & 0x0FFF_FFFF_FFFF_FFFF),
                        &tags,
                        ring,
                    );
                }
            }
        }
    }
    dedup_building_parts(&mut vectors.buildings);
    Ok(OsmExtract {
        vectors,
        landcover_polygons,
    })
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
    rasterize_landcover_with_polygons(vectors, &[], elev, w, h, tile_size_m)
}

/// Rasterize biome codes into a `w × h` grid, layering real OSM `landuse` / `natural`
/// polygons over slope/elevation heuristics before stamping buildings and water:
/// `1` = grass, `2` = forest, `3` = farmland, `4` = urban, `5` = water, `6` = rock.
pub fn rasterize_landcover_with_polygons(
    vectors: &TileVectors,
    landcover_polygons: &[LandcoverPolygon],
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

    // Apply real OSM landuse/natural polygons (larger polygons first so nested clearings win)
    let mut sorted: Vec<&LandcoverPolygon> = landcover_polygons
        .iter()
        .filter(|p| p.points_xy.len() >= 3)
        .collect();
    sorted.sort_by(|a, b| {
        let bbox_area = |poly: &[[f64; 2]]| -> f64 {
            let min_x = poly.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min);
            let max_x = poly.iter().map(|p| p[0]).fold(f64::NEG_INFINITY, f64::max);
            let min_y = poly.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min);
            let max_y = poly.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max);
            (max_x - min_x).max(0.0) * (max_y - min_y).max(0.0)
        };
        bbox_area(&b.points_xy)
            .partial_cmp(&bbox_area(&a.points_xy))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for poly in sorted {
        fill_polygon_in_grid(&mut lc, &poly.points_xy, wu, hu, tile_size_m, poly.code);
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
    Ok(fetch_osm_bbox_full(south, west, north, east, cache, proj)
        .await?
        .vectors)
}

pub async fn fetch_osm_bbox_full(
    south: f64,
    west: f64,
    north: f64,
    east: f64,
    cache: &DiskCache,
    proj: &LocalProjector,
) -> Result<OsmExtract> {
    let key = format!("v9:{south:.5},{west:.5},{north:.5},{east:.5}");
    if let Some(cached) = cache.get_bytes("overpass", &key)? {
        let raw = String::from_utf8(cached)?;
        return parse_overpass_json_full(&raw, proj);
    }
    let span = (north - south).abs().max((east - west).abs());
    let query = if span > 0.40 {
        format!(
            "[out:json][timeout:35];(way[\"highway\"~\"motorway|motorway_link|trunk|trunk_link|primary|primary_link|secondary|secondary_link\"]({south},{west},{north},{east});way[\"waterway\"~\"river\"]({south},{west},{north},{east});node[\"place\"~\"city|town\"]({south},{west},{north},{east});node[\"amenity\"=\"ferry_terminal\"]({south},{west},{north},{east}););(._;>;);out body;"
        )
    } else {
        format!(
            "[out:json][timeout:35];(way[\"highway\"~\"motorway|motorway_link|trunk|trunk_link|primary|primary_link|secondary|secondary_link|tertiary|tertiary_link|residential|unclassified|living_street|service|pedestrian|footway|cycleway|steps\"]({south},{west},{north},{east});way[\"building\"]({south},{west},{north},{east});way[\"building:part\"]({south},{west},{north},{east});relation[\"building\"]({south},{west},{north},{east});relation[\"building:part\"]({south},{west},{north},{east});way[\"railway\"]({south},{west},{north},{east});way[\"waterway\"]({south},{west},{north},{east});way[\"natural\"~\"water|wood|scrub|heath|bare_rock|sand|beach|glacier|wetland|grassland\"]({south},{west},{north},{east});relation[\"natural\"~\"water|wood|beach|sand\"]({south},{west},{north},{east});way[\"landuse\"~\"forest|farmland|residential|industrial|commercial|retail|railway|meadow|grass|village_green|recreation_ground|cemetery|quarry|vineyard|orchard\"]({south},{west},{north},{east});relation[\"landuse\"~\"forest|industrial|commercial|retail|railway|meadow|grass|village_green|cemetery\"]({south},{west},{north},{east});way[\"leisure\"~\"park|garden|playground|pitch|recreation_ground|nature_reserve|stadium\"]({south},{west},{north},{east});relation[\"leisure\"~\"park|garden|playground|pitch|recreation_ground|nature_reserve|stadium\"]({south},{west},{north},{east});way[\"barrier\"~\"hedge|fence|wall\"]({south},{west},{north},{east});way[\"amenity\"~\"parking|university|college|school\"]({south},{west},{north},{east});relation[\"amenity\"~\"parking|university|college|school\"]({south},{west},{north},{east});way[\"place\"=\"square\"]({south},{west},{north},{east});relation[\"place\"=\"square\"]({south},{west},{north},{east});node[\"place\"~\"city|town|village|suburb|quarter|neighbourhood|hamlet\"]({south},{west},{north},{east});node[\"amenity\"~\"fuel|ferry_terminal|fountain|cafe|bicycle_parking|restaurant|bank|pharmacy|cinema|hospital|school|university|theatre|pub\"]({south},{west},{north},{east});node[\"highway\"~\"services|rest_area|bus_stop|crossing\"]({south},{west},{north},{east});node[\"historic\"~\"monument|memorial\"]({south},{west},{north},{east});node[\"tourism\"~\"monument|artwork|hotel|museum\"]({south},{west},{north},{east});node[\"leisure\"=\"playground\"]({south},{west},{north},{east});node[\"shop\"][\"name\"]({south},{west},{north},{east});node[\"shop\"=\"kiosk\"]({south},{west},{north},{east}););(._;>;);out body;"
        )
    };
    let client = reqwest::Client::builder()
        .user_agent("WorldForge/0.12.0 (+https://github.com/legendary-cookie/worldforge)")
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
    parse_overpass_json_full(&resp, proj)
}

#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct PbfExtractSpec {
    pub key: &'static str,
    pub label: &'static str,
    pub url: &'static str,
    pub browse_url: &'static str,
    pub approx_mb: u32,
    pub scope: &'static str,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default)]
pub struct PbfCacheMetadata {
    pub url: String,
    pub last_modified: Option<String>,
    pub etag: Option<String>,
    pub bytes: u64,
}

#[derive(Debug, Clone)]
pub struct PbfDownloadResult {
    pub path: std::path::PathBuf,
    pub bytes: u64,
    pub cached: bool,
    pub verified_online: bool,
    pub last_modified: Option<String>,
    pub key: &'static str,
    pub label: &'static str,
}

/// Hard safety ceiling on single `.osm.pbf` download size (128 GiB covers Planet ~78 GiB + growth
/// while preventing runaway/infinite chunked responses from filling the disk).
pub const MAX_PBF_DOWNLOAD_BYTES: u64 = 128 * 1024 * 1024 * 1024;

pub const PBF_EXTRACT_CATALOG: &[PbfExtractSpec] = &[
    // Planet & Continents (daily updated -latest.osm.pbf snapshots)
    PbfExtractSpec {
        key: "EARTH",
        label: "Planet Earth",
        url: "https://planet.openstreetmap.org/pbf/planet-latest.osm.pbf",
        browse_url: "https://planet.openstreetmap.org/",
        approx_mb: 78_000,
        scope: "planet",
    },
    PbfExtractSpec {
        key: "EUROPE",
        label: "Europe",
        url: "https://download.geofabrik.de/europe-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe.html",
        approx_mb: 31_000,
        scope: "continent",
    },
    PbfExtractSpec {
        key: "NORTH_AMERICA",
        label: "North America",
        url: "https://download.geofabrik.de/north-america-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/north-america.html",
        approx_mb: 15_500,
        scope: "continent",
    },
    PbfExtractSpec {
        key: "ASIA",
        label: "Asia",
        url: "https://download.geofabrik.de/asia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia.html",
        approx_mb: 14_500,
        scope: "continent",
    },
    PbfExtractSpec {
        key: "AFRICA",
        label: "Africa",
        url: "https://download.geofabrik.de/africa-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/africa.html",
        approx_mb: 6_800,
        scope: "continent",
    },
    PbfExtractSpec {
        key: "SOUTH_AMERICA",
        label: "South America",
        url: "https://download.geofabrik.de/south-america-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/south-america.html",
        approx_mb: 3_900,
        scope: "continent",
    },
    PbfExtractSpec {
        key: "OCEANIA",
        label: "Australia & Oceania",
        url: "https://download.geofabrik.de/australia-oceania-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/australia-oceania.html",
        approx_mb: 1_400,
        scope: "continent",
    },
    PbfExtractSpec {
        key: "ANTARCTICA",
        label: "Antarctica",
        url: "https://download.geofabrik.de/antarctica-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/antarctica.html",
        approx_mb: 35,
        scope: "continent",
    },
    // Europe Countries
    PbfExtractSpec {
        key: "LI",
        label: "Liechtenstein",
        url: "https://download.geofabrik.de/europe/liechtenstein-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/liechtenstein.html",
        approx_mb: 3,
        scope: "country",
    },
    PbfExtractSpec {
        key: "MC",
        label: "Monaco",
        url: "https://download.geofabrik.de/europe/monaco-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/monaco.html",
        approx_mb: 1,
        scope: "country",
    },
    PbfExtractSpec {
        key: "AD",
        label: "Andorra",
        url: "https://download.geofabrik.de/europe/andorra-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/andorra.html",
        approx_mb: 3,
        scope: "country",
    },
    PbfExtractSpec {
        key: "MT",
        label: "Malta",
        url: "https://download.geofabrik.de/europe/malta-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/malta.html",
        approx_mb: 10,
        scope: "country",
    },
    PbfExtractSpec {
        key: "LU",
        label: "Luxembourg",
        url: "https://download.geofabrik.de/europe/luxembourg-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/luxembourg.html",
        approx_mb: 55,
        scope: "country",
    },
    PbfExtractSpec {
        key: "IS",
        label: "Iceland",
        url: "https://download.geofabrik.de/europe/iceland-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/iceland.html",
        approx_mb: 65,
        scope: "country",
    },
    PbfExtractSpec {
        key: "CY",
        label: "Cyprus",
        url: "https://download.geofabrik.de/europe/cyprus-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/cyprus.html",
        approx_mb: 50,
        scope: "country",
    },
    PbfExtractSpec {
        key: "CH",
        label: "Switzerland",
        url: "https://download.geofabrik.de/europe/switzerland-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/switzerland.html",
        approx_mb: 480,
        scope: "country",
    },
    PbfExtractSpec {
        key: "AT",
        label: "Austria",
        url: "https://download.geofabrik.de/europe/austria-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/austria.html",
        approx_mb: 780,
        scope: "country",
    },
    PbfExtractSpec {
        key: "NL",
        label: "Netherlands",
        url: "https://download.geofabrik.de/europe/netherlands-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/netherlands.html",
        approx_mb: 1_550,
        scope: "country",
    },
    PbfExtractSpec {
        key: "BE",
        label: "Belgium",
        url: "https://download.geofabrik.de/europe/belgium-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/belgium.html",
        approx_mb: 550,
        scope: "country",
    },
    PbfExtractSpec {
        key: "DE",
        label: "Germany",
        url: "https://download.geofabrik.de/europe/germany-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/germany.html",
        approx_mb: 4_200,
        scope: "country",
    },
    PbfExtractSpec {
        key: "FR",
        label: "France",
        url: "https://download.geofabrik.de/europe/france-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/france.html",
        approx_mb: 4_400,
        scope: "country",
    },
    PbfExtractSpec {
        key: "GB",
        label: "Great Britain",
        url: "https://download.geofabrik.de/europe/great-britain-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/great-britain.html",
        approx_mb: 1_850,
        scope: "country",
    },
    PbfExtractSpec {
        key: "IE",
        label: "Ireland & N. Ireland",
        url: "https://download.geofabrik.de/europe/ireland-and-northern-ireland-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/ireland-and-northern-ireland.html",
        approx_mb: 240,
        scope: "country",
    },
    PbfExtractSpec {
        key: "IT",
        label: "Italy",
        url: "https://download.geofabrik.de/europe/italy-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/italy.html",
        approx_mb: 2_100,
        scope: "country",
    },
    PbfExtractSpec {
        key: "ES",
        label: "Spain",
        url: "https://download.geofabrik.de/europe/spain-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/spain.html",
        approx_mb: 1_300,
        scope: "country",
    },
    PbfExtractSpec {
        key: "PT",
        label: "Portugal",
        url: "https://download.geofabrik.de/europe/portugal-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/portugal.html",
        approx_mb: 260,
        scope: "country",
    },
    PbfExtractSpec {
        key: "NO",
        label: "Norway",
        url: "https://download.geofabrik.de/europe/norway-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/norway.html",
        approx_mb: 1_150,
        scope: "country",
    },
    PbfExtractSpec {
        key: "SE",
        label: "Sweden",
        url: "https://download.geofabrik.de/europe/sweden-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/sweden.html",
        approx_mb: 720,
        scope: "country",
    },
    PbfExtractSpec {
        key: "FI",
        label: "Finland",
        url: "https://download.geofabrik.de/europe/finland-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/finland.html",
        approx_mb: 680,
        scope: "country",
    },
    PbfExtractSpec {
        key: "DK",
        label: "Denmark",
        url: "https://download.geofabrik.de/europe/denmark-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/denmark.html",
        approx_mb: 440,
        scope: "country",
    },
    PbfExtractSpec {
        key: "PL",
        label: "Poland",
        url: "https://download.geofabrik.de/europe/poland-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/poland.html",
        approx_mb: 1_900,
        scope: "country",
    },
    PbfExtractSpec {
        key: "CZ",
        label: "Czech Republic",
        url: "https://download.geofabrik.de/europe/czech-republic-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/czech-republic.html",
        approx_mb: 750,
        scope: "country",
    },
    PbfExtractSpec {
        key: "SK",
        label: "Slovakia",
        url: "https://download.geofabrik.de/europe/slovakia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/slovakia.html",
        approx_mb: 250,
        scope: "country",
    },
    PbfExtractSpec {
        key: "HU",
        label: "Hungary",
        url: "https://download.geofabrik.de/europe/hungary-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/hungary.html",
        approx_mb: 210,
        scope: "country",
    },
    PbfExtractSpec {
        key: "RO",
        label: "Romania",
        url: "https://download.geofabrik.de/europe/romania-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/romania.html",
        approx_mb: 340,
        scope: "country",
    },
    PbfExtractSpec {
        key: "BG",
        label: "Bulgaria",
        url: "https://download.geofabrik.de/europe/bulgaria-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/bulgaria.html",
        approx_mb: 130,
        scope: "country",
    },
    PbfExtractSpec {
        key: "GR",
        label: "Greece",
        url: "https://download.geofabrik.de/europe/greece-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/greece.html",
        approx_mb: 220,
        scope: "country",
    },
    PbfExtractSpec {
        key: "HR",
        label: "Croatia",
        url: "https://download.geofabrik.de/europe/croatia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/croatia.html",
        approx_mb: 160,
        scope: "country",
    },
    PbfExtractSpec {
        key: "SI",
        label: "Slovenia",
        url: "https://download.geofabrik.de/europe/slovenia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/slovenia.html",
        approx_mb: 140,
        scope: "country",
    },
    PbfExtractSpec {
        key: "RS",
        label: "Serbia",
        url: "https://download.geofabrik.de/europe/serbia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/serbia.html",
        approx_mb: 110,
        scope: "country",
    },
    PbfExtractSpec {
        key: "UA",
        label: "Ukraine",
        url: "https://download.geofabrik.de/europe/ukraine-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/ukraine.html",
        approx_mb: 650,
        scope: "country",
    },
    PbfExtractSpec {
        key: "TR",
        label: "Turkey",
        url: "https://download.geofabrik.de/europe/turkey-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/turkey.html",
        approx_mb: 480,
        scope: "country",
    },
    PbfExtractSpec {
        key: "RU",
        label: "Russia",
        url: "https://download.geofabrik.de/russia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/russia.html",
        approx_mb: 3_700,
        scope: "country",
    },
    PbfExtractSpec {
        key: "LT",
        label: "Lithuania",
        url: "https://download.geofabrik.de/europe/lithuania-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/lithuania.html",
        approx_mb: 210,
        scope: "country",
    },
    PbfExtractSpec {
        key: "LV",
        label: "Latvia",
        url: "https://download.geofabrik.de/europe/latvia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/latvia.html",
        approx_mb: 150,
        scope: "country",
    },
    PbfExtractSpec {
        key: "EE",
        label: "Estonia",
        url: "https://download.geofabrik.de/europe/estonia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/europe/estonia.html",
        approx_mb: 120,
        scope: "country",
    },
    // Asia Countries
    PbfExtractSpec {
        key: "JP",
        label: "Japan",
        url: "https://download.geofabrik.de/asia/japan-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/japan.html",
        approx_mb: 2_300,
        scope: "country",
    },
    PbfExtractSpec {
        key: "KR",
        label: "South Korea",
        url: "https://download.geofabrik.de/asia/south-korea-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/south-korea.html",
        approx_mb: 350,
        scope: "country",
    },
    PbfExtractSpec {
        key: "KP",
        label: "North Korea",
        url: "https://download.geofabrik.de/asia/north-korea-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/north-korea.html",
        approx_mb: 35,
        scope: "country",
    },
    PbfExtractSpec {
        key: "CN",
        label: "China",
        url: "https://download.geofabrik.de/asia/china-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/china.html",
        approx_mb: 1_500,
        scope: "country",
    },
    PbfExtractSpec {
        key: "TW",
        label: "Taiwan",
        url: "https://download.geofabrik.de/asia/taiwan-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/taiwan.html",
        approx_mb: 200,
        scope: "country",
    },
    PbfExtractSpec {
        key: "IN",
        label: "India",
        url: "https://download.geofabrik.de/asia/india-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/india.html",
        approx_mb: 1_650,
        scope: "country",
    },
    PbfExtractSpec {
        key: "SG",
        label: "Singapore & Malaysia",
        url: "https://download.geofabrik.de/asia/malaysia-singapore-brunei-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/malaysia-singapore-brunei.html",
        approx_mb: 310,
        scope: "country",
    },
    PbfExtractSpec {
        key: "MY",
        label: "Malaysia & Singapore",
        url: "https://download.geofabrik.de/asia/malaysia-singapore-brunei-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/malaysia-singapore-brunei.html",
        approx_mb: 310,
        scope: "country",
    },
    PbfExtractSpec {
        key: "ID",
        label: "Indonesia",
        url: "https://download.geofabrik.de/asia/indonesia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/indonesia.html",
        approx_mb: 1_550,
        scope: "country",
    },
    PbfExtractSpec {
        key: "TH",
        label: "Thailand",
        url: "https://download.geofabrik.de/asia/thailand-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/thailand.html",
        approx_mb: 290,
        scope: "country",
    },
    PbfExtractSpec {
        key: "VN",
        label: "Vietnam",
        url: "https://download.geofabrik.de/asia/vietnam-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/vietnam.html",
        approx_mb: 220,
        scope: "country",
    },
    PbfExtractSpec {
        key: "PH",
        label: "Philippines",
        url: "https://download.geofabrik.de/asia/philippines-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/philippines.html",
        approx_mb: 350,
        scope: "country",
    },
    PbfExtractSpec {
        key: "IL",
        label: "Israel & Palestine",
        url: "https://download.geofabrik.de/asia/israel-and-palestine-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/israel-and-palestine.html",
        approx_mb: 130,
        scope: "country",
    },
    PbfExtractSpec {
        key: "KZ",
        label: "Kazakhstan",
        url: "https://download.geofabrik.de/asia/kazakhstan-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/asia/kazakhstan.html",
        approx_mb: 160,
        scope: "country",
    },
    // North & South America
    PbfExtractSpec {
        key: "US",
        label: "United States",
        url: "https://download.geofabrik.de/north-america/us-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/north-america/us.html",
        approx_mb: 10_500,
        scope: "country",
    },
    PbfExtractSpec {
        key: "CA",
        label: "Canada",
        url: "https://download.geofabrik.de/north-america/canada-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/north-america/canada.html",
        approx_mb: 3_600,
        scope: "country",
    },
    PbfExtractSpec {
        key: "MX",
        label: "Mexico",
        url: "https://download.geofabrik.de/north-america/mexico-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/north-america/mexico.html",
        approx_mb: 620,
        scope: "country",
    },
    PbfExtractSpec {
        key: "GL",
        label: "Greenland",
        url: "https://download.geofabrik.de/north-america/greenland-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/north-america/greenland.html",
        approx_mb: 18,
        scope: "country",
    },
    PbfExtractSpec {
        key: "BR",
        label: "Brazil",
        url: "https://download.geofabrik.de/south-america/brazil-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/south-america/brazil.html",
        approx_mb: 1_900,
        scope: "country",
    },
    PbfExtractSpec {
        key: "AR",
        label: "Argentina",
        url: "https://download.geofabrik.de/south-america/argentina-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/south-america/argentina.html",
        approx_mb: 350,
        scope: "country",
    },
    PbfExtractSpec {
        key: "CL",
        label: "Chile",
        url: "https://download.geofabrik.de/south-america/chile-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/south-america/chile.html",
        approx_mb: 240,
        scope: "country",
    },
    PbfExtractSpec {
        key: "CO",
        label: "Colombia",
        url: "https://download.geofabrik.de/south-america/colombia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/south-america/colombia.html",
        approx_mb: 320,
        scope: "country",
    },
    PbfExtractSpec {
        key: "PE",
        label: "Peru",
        url: "https://download.geofabrik.de/south-america/peru-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/south-america/peru.html",
        approx_mb: 250,
        scope: "country",
    },
    // Oceania & Africa
    PbfExtractSpec {
        key: "AU",
        label: "Australia",
        url: "https://download.geofabrik.de/australia-oceania/australia-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/australia-oceania/australia.html",
        approx_mb: 1_050,
        scope: "country",
    },
    PbfExtractSpec {
        key: "NZ",
        label: "New Zealand",
        url: "https://download.geofabrik.de/australia-oceania/new-zealand-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/australia-oceania/new-zealand.html",
        approx_mb: 260,
        scope: "country",
    },
    PbfExtractSpec {
        key: "ZA",
        label: "South Africa",
        url: "https://download.geofabrik.de/africa/south-africa-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/africa/south-africa.html",
        approx_mb: 350,
        scope: "country",
    },
    PbfExtractSpec {
        key: "EG",
        label: "Egypt",
        url: "https://download.geofabrik.de/africa/egypt-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/africa/egypt.html",
        approx_mb: 160,
        scope: "country",
    },
    PbfExtractSpec {
        key: "MA",
        label: "Morocco",
        url: "https://download.geofabrik.de/africa/morocco-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/africa/morocco.html",
        approx_mb: 190,
        scope: "country",
    },
    PbfExtractSpec {
        key: "NG",
        label: "Nigeria",
        url: "https://download.geofabrik.de/africa/nigeria-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/africa/nigeria.html",
        approx_mb: 440,
        scope: "country",
    },
    PbfExtractSpec {
        key: "KE",
        label: "Kenya",
        url: "https://download.geofabrik.de/africa/kenya-latest.osm.pbf",
        browse_url: "https://download.geofabrik.de/africa/kenya.html",
        approx_mb: 240,
        scope: "country",
    },
];

pub fn pbf_extract_catalog() -> &'static [PbfExtractSpec] {
    PBF_EXTRACT_CATALOG
}

pub fn geofabrik_spec_for_key(code: &str) -> Option<&'static PbfExtractSpec> {
    let norm = code.trim().to_ascii_uppercase();
    let canonical = match norm.as_str() {
        "UK" => "GB",
        "PLANET" | "WORLD" => "EARTH",
        "AUSTRALIA_OCEANIA" => "OCEANIA",
        other => other,
    };
    PBF_EXTRACT_CATALOG.iter().find(|s| s.key == canonical)
}

pub fn supported_geofabrik_countries() -> &'static [&'static str] {
    &[
        "EARTH",
        "EUROPE",
        "NORTH_AMERICA",
        "ASIA",
        "AFRICA",
        "SOUTH_AMERICA",
        "OCEANIA",
        "ANTARCTICA",
        "LI",
        "MC",
        "AD",
        "MT",
        "LU",
        "IS",
        "CY",
        "CH",
        "AT",
        "NL",
        "BE",
        "DE",
        "FR",
        "GB",
        "UK",
        "IE",
        "IT",
        "ES",
        "PT",
        "NO",
        "SE",
        "FI",
        "DK",
        "PL",
        "CZ",
        "SK",
        "HU",
        "RO",
        "BG",
        "GR",
        "HR",
        "SI",
        "RS",
        "UA",
        "TR",
        "RU",
        "LT",
        "LV",
        "EE",
        "JP",
        "KR",
        "KP",
        "CN",
        "TW",
        "IN",
        "SG",
        "MY",
        "ID",
        "TH",
        "VN",
        "PH",
        "IL",
        "KZ",
        "US",
        "CA",
        "MX",
        "GL",
        "BR",
        "AR",
        "CL",
        "CO",
        "PE",
        "AU",
        "NZ",
        "ZA",
        "EG",
        "MA",
        "NG",
        "KE",
    ]
}

pub fn geofabrik_url_for_country(code: &str) -> Option<&'static str> {
    geofabrik_spec_for_key(code).map(|s| s.url)
}

/// Canonical cache & lock stem derived from the extract's upstream filename so keys sharing the
/// exact same archive (e.g. `SG` and `MY` -> `malaysia-singapore-brunei`) share one cached file
/// and one active-download lock.
pub fn pbf_canonical_stem(spec: &PbfExtractSpec) -> String {
    let from_url = spec
        .url
        .rsplit('/')
        .next()
        .and_then(|file| file.strip_suffix("-latest.osm.pbf"))
        .map(|s| {
            s.chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect::<String>()
                .to_ascii_lowercase()
        })
        .filter(|s| !s.is_empty());
    from_url.unwrap_or_else(|| spec.key.to_ascii_lowercase())
}

pub fn pbf_cache_paths(
    spec: &PbfExtractSpec,
    dest_dir: &Path,
) -> (std::path::PathBuf, std::path::PathBuf) {
    let stem = pbf_canonical_stem(spec);
    let pbf = dest_dir.join(format!("{stem}-latest.osm.pbf"));
    let meta = dest_dir.join(format!("{stem}-latest.osm.pbf.meta.json"));
    (pbf, meta)
}

fn cleanup_stale_pbf_temps(dest_dir: &Path, stem: &str) {
    let part_prefix = format!("{stem}-latest.osm.pbf.part.");
    let old_prefix = format!("{stem}-latest.osm.pbf.old.");
    if let Ok(entries) = std::fs::read_dir(dest_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with(&part_prefix) || name_str.starts_with(&old_prefix) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

pub fn read_pbf_cache_metadata(meta_path: &Path) -> Option<PbfCacheMetadata> {
    let raw = std::fs::read_to_string(meta_path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub async fn download_geofabrik_pbf(
    country_code: &str,
    dest_dir: &Path,
) -> Result<(std::path::PathBuf, u64, bool)> {
    let res = download_geofabrik_pbf_with_progress(country_code, dest_dir, false, None, |_, _| {})
        .await?;
    Ok((res.path, res.bytes, res.cached))
}

/// Downloads the current latest daily `-latest.osm.pbf` snapshot from Geofabrik / OSM Planet.
/// Checks remote `Last-Modified` / `ETag` / `Content-Length` via HTTP `HEAD` before reusing any
/// cached file so clicking always delivers the latest extract available on the server.
pub async fn download_geofabrik_pbf_with_progress<F>(
    country_code: &str,
    dest_dir: &Path,
    force_refresh: bool,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    on_progress: F,
) -> Result<PbfDownloadResult>
where
    F: Fn(u64, Option<u64>) + Send + 'static,
{
    use std::sync::atomic::Ordering;
    use tokio::io::AsyncWriteExt;

    struct PartCleanupGuard {
        path: std::path::PathBuf,
        armed: bool,
    }
    impl Drop for PartCleanupGuard {
        fn drop(&mut self) {
            if self.armed {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }

    let spec = geofabrik_spec_for_key(country_code).ok_or_else(|| {
        anyhow::anyhow!("No Geofabrik/OSM PBF extract mapped for '{country_code}'")
    })?;
    tokio::fs::create_dir_all(dest_dir).await?;
    let (out_path, meta_path) = pbf_cache_paths(spec, dest_dir);

    if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
        anyhow::bail!("Download cancelled by user");
    }

    let head_client = reqwest::Client::builder()
        .user_agent("WorldForge/0.13.0 (+https://github.com/legendary-cookie/worldforge)")
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(12))
        .build()?;

    // Check live server headers so cached extracts automatically refresh when Geofabrik publishes a new daily build
    let mut remote_last_modified: Option<String> = None;
    let mut remote_etag: Option<String> = None;
    let mut remote_len: Option<u64> = None;
    let mut head_ok = false;
    if let Ok(head_resp) = head_client.head(spec.url).send().await
        && head_resp.status().is_success()
        && head_resp.url().scheme() == "https"
    {
        head_ok = true;
        remote_last_modified = head_resp
            .headers()
            .get(reqwest::header::LAST_MODIFIED)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        remote_etag = head_resp
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        remote_len = head_resp.content_length();
    }

    if !force_refresh
        && let Ok(local_fs_meta) = tokio::fs::metadata(&out_path).await
        && local_fs_meta.len() > 1024
    {
        let meta_path_clone = meta_path.clone();
        let saved_meta =
            tokio::task::spawn_blocking(move || read_pbf_cache_metadata(&meta_path_clone))
                .await
                .ok()
                .flatten();
        let matches_remote = if head_ok {
            if let Some(ref sm) = saved_meta {
                let len_ok = remote_len.is_none_or(|rl| rl == local_fs_meta.len());
                // Prefer ETag when both sides expose one so a matching Last-Modified cannot mask a changed ETag
                let validator_ok = match (&remote_etag, &sm.etag) {
                    (Some(a), Some(b)) => a == b,
                    _ => match (&remote_last_modified, &sm.last_modified) {
                        (Some(a), Some(b)) => a == b,
                        _ => false,
                    },
                };
                len_ok && validator_ok
            } else {
                false
            }
        } else {
            // Offline fallback: keep existing cached extract cleanly (marked verified_online = false)
            true
        };
        if matches_remote {
            return Ok(PbfDownloadResult {
                path: out_path,
                bytes: local_fs_meta.len(),
                cached: true,
                verified_online: head_ok,
                last_modified: remote_last_modified
                    .or_else(|| saved_meta.and_then(|m| m.last_modified)),
                key: spec.key,
                label: spec.label,
            });
        }
    }

    let canonical_stem = pbf_canonical_stem(spec);
    let dest_owned = dest_dir.to_path_buf();
    let dest_clean = dest_owned.clone();
    let stem_clean = canonical_stem.clone();
    let _ = tokio::task::spawn_blocking(move || cleanup_stale_pbf_temps(&dest_clean, &stem_clean))
        .await;

    let mut rand_bytes = [0u8; 8];
    let _ = getrandom::fill(&mut rand_bytes);
    let suffix = hex::encode(rand_bytes);
    let part_path = dest_owned.join(format!("{canonical_stem}-latest.osm.pbf.part.{suffix}"));
    let mut part_guard = PartCleanupGuard {
        path: part_path.clone(),
        armed: true,
    };

    // Large extracts (Europe / Planet) can take hours on residential connections; use connect + per-read stall timeouts
    let dl_client = reqwest::Client::builder()
        .user_agent("WorldForge/0.13.0 (+https://github.com/legendary-cookie/worldforge)")
        .connect_timeout(std::time::Duration::from_secs(20))
        .read_timeout(std::time::Duration::from_secs(30))
        .build()?;

    let mut resp = tokio::select! {
        _ = async {
            while !cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            }
        }, if cancel.is_some() => {
            anyhow::bail!("Download cancelled by user");
        }
        res = tokio::time::timeout(std::time::Duration::from_secs(30), dl_client.get(spec.url).send()) => {
            res.map_err(|_| anyhow::anyhow!("Timed out waiting for .osm.pbf response headers"))??.error_for_status()?
        }
    };
    if resp.url().scheme() != "https" {
        anyhow::bail!(
            "Refusing non-HTTPS redirect target while downloading .osm.pbf: {}",
            resp.url()
        );
    }
    let expected_len = resp.content_length().or(remote_len);
    if let Some(exp) = expected_len
        && exp > MAX_PBF_DOWNLOAD_BYTES
    {
        anyhow::bail!(
            "Remote .osm.pbf size ({exp} bytes) exceeds safety limit ({MAX_PBF_DOWNLOAD_BYTES} bytes)"
        );
    }
    let final_last_modified = resp
        .headers()
        .get(reqwest::header::LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or(remote_last_modified);
    let final_etag = resp
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or(remote_etag);

    on_progress(0, expected_len);
    let file = tokio::fs::File::create(&part_path).await?;
    let mut writer = tokio::io::BufWriter::with_capacity(256 * 1024, file);
    let mut copied: u64 = 0;
    let mut last_report_bytes: u64 = 0;
    let mut last_report_at = std::time::Instant::now();

    loop {
        if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
            anyhow::bail!("Download cancelled by user");
        }
        let next_chunk = tokio::select! {
            _ = async {
                while !cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                }
            }, if cancel.is_some() => {
                anyhow::bail!("Download cancelled by user");
            }
            res = tokio::time::timeout(std::time::Duration::from_secs(30), resp.chunk()) => {
                res.map_err(|_| anyhow::anyhow!("Timed out waiting for .osm.pbf data (30s stall)"))??
            }
        };
        let Some(chunk) = next_chunk else {
            break;
        };
        copied = copied.saturating_add(chunk.len() as u64);
        if copied > MAX_PBF_DOWNLOAD_BYTES {
            anyhow::bail!(
                "Streamed .osm.pbf exceeded safety limit ({MAX_PBF_DOWNLOAD_BYTES} bytes)"
            );
        }
        writer.write_all(&chunk).await?;
        if copied.saturating_sub(last_report_bytes) >= 2 * 1024 * 1024
            || last_report_at.elapsed() >= std::time::Duration::from_millis(450)
        {
            on_progress(copied, expected_len);
            last_report_bytes = copied;
            last_report_at = std::time::Instant::now();
        }
    }
    writer.flush().await?;
    drop(writer);

    if copied < 1024 {
        anyhow::bail!("Downloaded .osm.pbf was unexpectedly empty ({copied} bytes)");
    }
    if let Some(exp) = expected_len
        && copied != exp
    {
        anyhow::bail!("Incomplete .osm.pbf download ({copied} of {exp} bytes); please retry");
    }

    // Atomic replace that works cleanly on Windows even when overwriting an older cached extract
    let backup_path = dest_owned.join(format!("{canonical_stem}-latest.osm.pbf.old.{suffix}"));
    let had_existing = tokio::fs::try_exists(&out_path).await.unwrap_or(false);
    if had_existing {
        tokio::fs::rename(&out_path, &backup_path).await?;
    }
    if let Err(e) = tokio::fs::rename(&part_path, &out_path).await {
        if had_existing {
            let _ = tokio::fs::rename(&backup_path, &out_path).await;
        }
        return Err(e.into());
    }
    part_guard.armed = false;
    if had_existing {
        let _ = tokio::fs::remove_file(&backup_path).await;
    }

    let meta_obj = PbfCacheMetadata {
        url: spec.url.to_string(),
        last_modified: final_last_modified.clone(),
        etag: final_etag,
        bytes: copied,
    };
    if let Ok(meta_json) = serde_json::to_vec_pretty(&meta_obj) {
        let _ = tokio::fs::write(&meta_path, meta_json).await;
    }
    on_progress(copied, Some(copied));

    Ok(PbfDownloadResult {
        path: out_path,
        bytes: copied,
        cached: false,
        verified_online: true,
        last_modified: final_last_modified,
        key: spec.key,
        label: spec.label,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_roads_stay_drivable_unless_explicit_driveway_or_parking_aisle() {
        let bare_service = HashMap::from([("highway".to_string(), "service".to_string())]);
        assert!(!is_decorative_service_way("service", &bare_service));

        let alley_service = HashMap::from([
            ("highway".to_string(), "service".to_string()),
            ("service".to_string(), "alley".to_string()),
        ]);
        assert!(!is_decorative_service_way("service", &alley_service));

        let driveway = HashMap::from([
            ("highway".to_string(), "service".to_string()),
            ("service".to_string(), "driveway".to_string()),
        ]);
        assert!(is_decorative_service_way("service", &driveway));

        let parking_aisle = HashMap::from([
            ("highway".to_string(), "service".to_string()),
            ("service".to_string(), "parking_aisle".to_string()),
        ]);
        assert!(is_decorative_service_way("service", &parking_aisle));

        let mut props = Vec::new();
        assert!(push_walkway_or_area_prop(
            &mut props,
            42,
            &driveway,
            vec![[0.0, 0.0], [15.0, 0.0]]
        ));
        assert_eq!(props.len(), 1);
        assert_eq!(props[0].kind, "driveway");
        assert_eq!(props[0].subkind, "driveway");
    }

    #[test]
    fn road_name_signs_and_namespaced_ids_and_pbf_crossing_parity() {
        let mut roads = Vec::new();
        let mut props = Vec::new();
        let street_tags = HashMap::from([
            ("highway".to_string(), "residential".to_string()),
            ("name".to_string(), "Friedrichstrasse".to_string()),
        ]);
        push_road_from_tags(
            &mut roads,
            &mut props,
            100,
            "residential",
            &street_tags,
            vec![[0.0, 0.0], [80.0, 0.0]],
        );
        let hw_tags = HashMap::from([
            ("highway".to_string(), "motorway".to_string()),
            ("ref".to_string(), "A2".to_string()),
            ("destination".to_string(), "Gotthard".to_string()),
        ]);
        push_road_from_tags(
            &mut roads,
            &mut props,
            100,
            "motorway",
            &hw_tags,
            vec![[0.0, 100.0], [120.0, 100.0]],
        );
        assert_eq!(props.len(), 2);
        assert_eq!(props[0].kind, "street_sign");
        assert_eq!(props[0].subkind, "Friedrichstrasse");
        assert_eq!(props[1].kind, "highway_sign");
        assert_eq!(props[1].subkind, "Gotthard|A2");

        // Namespaced prop IDs prevent node/way/sign collisions for identical numeric ID 100
        let mut ea = Vec::new();
        let mut pbf_props = Vec::new();
        record_pbf_node_features(
            100,
            10.0,
            20.0,
            [("crossing", "traffic_signals"), ("highway", "crossing")].into_iter(),
            &mut ea,
            &mut pbf_props,
        );
        assert_eq!(pbf_props.len(), 1);
        assert_eq!(pbf_props[0].kind, "crosswalk");
        assert_eq!(pbf_props[0].subkind, "traffic_signals");
        assert_ne!(pbf_props[0].id, props[0].id);
    }

    #[test]
    fn building_parts_parse_min_height_dedup_outer_shell_and_emit_shop_signs() {
        let proj = LocalProjector::new(40.748, -73.986);
        let raw = r#"{
            "elements": [
                {"type":"node","id":1,"lat":40.7480,"lon":-73.9860},
                {"type":"node","id":2,"lat":40.7480,"lon":-73.9850},
                {"type":"node","id":3,"lat":40.7488,"lon":-73.9850},
                {"type":"node","id":4,"lat":40.7488,"lon":-73.9860},
                {"type":"node","id":5,"lat":40.7482,"lon":-73.9858},
                {"type":"node","id":6,"lat":40.7482,"lon":-73.9852},
                {"type":"node","id":7,"lat":40.7486,"lon":-73.9852},
                {"type":"node","id":8,"lat":40.7486,"lon":-73.9858},
                {"type":"node","id":9,"lat":40.7481,"lon":-73.9859,"tags":{"shop":"coffee","name":"Blue Bottle|Cafe"}},
                {"type":"way","id":10,"nodes":[1,2,3,4,1],"tags":{"building":"commercial","height":"381m","name":"Empire State"}},
                {"type":"way","id":11,"nodes":[1,2,3,4,1],"tags":{"building:part":"yes","height":"30m","min_height":"0m"}},
                {"type":"way","id":12,"nodes":[5,6,7,8,5],"tags":{"building:part":"yes","height":"381m","min_height":"30m"}}
            ]
        }"#;
        let ext = parse_overpass_json_full(raw, &proj).unwrap();
        // Outer shell way 10 contains >= 2 building:part centroids -> deduped in favor of the 2 stepped parts!
        assert_eq!(ext.vectors.buildings.len(), 2);
        let upper = ext
            .vectors
            .buildings
            .iter()
            .find(|b| b.height_m > 300.0)
            .expect("upper skyscraper tier");
        assert!((upper.min_height_m - 30.0).abs() < 0.01);

        let shop = ext
            .vectors
            .props
            .iter()
            .find(|p| p.kind == "shop_sign")
            .expect("shop_sign extracted");
        assert_eq!(shop.subkind, "Blue Bottle Cafe|cafe");
    }

    fn push_varint(out: &mut Vec<u8>, mut v: u64) {
        while v >= 0x80 {
            out.push(((v as u8) & 0x7f) | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }

    fn zigzag(v: i64) -> u64 {
        ((v << 1) ^ (v >> 63)) as u64
    }

    fn push_len_field(out: &mut Vec<u8>, field_num: u32, bytes: &[u8]) {
        push_varint(out, ((field_num as u64) << 3) | 2);
        push_varint(out, bytes.len() as u64);
        out.extend_from_slice(bytes);
    }

    fn push_varint_field(out: &mut Vec<u8>, field_num: u32, v: u64) {
        push_varint(out, (field_num as u64) << 3);
        push_varint(out, v);
    }

    /// Writes a single valid uncompressed `OSMData` PBF blob frame with nodes and highway ways.
    fn build_synthetic_pbf_blob(nodes: &[(i64, f64, f64)], ways: &[(u64, &[i64])]) -> Vec<u8> {
        let mut st = Vec::new();
        for s in ["", "highway", "primary"] {
            push_len_field(&mut st, 1, s.as_bytes());
        }
        let mut pg_nodes = Vec::new();
        for &(id, lat, lon) in nodes {
            let mut n = Vec::new();
            push_varint_field(&mut n, 1, zigzag(id));
            push_varint_field(&mut n, 8, zigzag((lat * 1e7).round() as i64));
            push_varint_field(&mut n, 9, zigzag((lon * 1e7).round() as i64));
            push_len_field(&mut pg_nodes, 1, &n);
        }
        let mut pg_ways = Vec::new();
        for &(wid, refs) in ways {
            let mut w = Vec::new();
            push_varint_field(&mut w, 1, wid);
            let mut keys = Vec::new();
            push_varint(&mut keys, 1); // "highway"
            push_len_field(&mut w, 2, &keys);
            let mut vals = Vec::new();
            push_varint(&mut vals, 2); // "primary"
            push_len_field(&mut w, 3, &vals);
            let mut packed_refs = Vec::new();
            let mut prev = 0i64;
            for &nid in refs {
                push_varint(&mut packed_refs, zigzag(nid - prev));
                prev = nid;
            }
            push_len_field(&mut w, 8, &packed_refs);
            push_len_field(&mut pg_ways, 3, &w);
        }
        let mut pblock = Vec::new();
        push_len_field(&mut pblock, 1, &st);
        if !pg_nodes.is_empty() {
            push_len_field(&mut pblock, 2, &pg_nodes);
        }
        if !pg_ways.is_empty() {
            push_len_field(&mut pblock, 2, &pg_ways);
        }
        let mut blob = Vec::new();
        push_len_field(&mut blob, 1, &pblock);
        push_varint_field(&mut blob, 2, pblock.len() as u64);

        let mut header = Vec::new();
        push_len_field(&mut header, 1, b"OSMData");
        push_varint_field(&mut header, 3, blob.len() as u64);

        let mut frame = Vec::new();
        frame.extend_from_slice(&(header.len() as u32).to_be_bytes());
        frame.extend_from_slice(&header);
        frame.extend_from_slice(&blob);
        frame
    }

    #[test]
    fn pbf_bounded_reader_interrupts_immediately_on_cancel_and_errors_on_way_and_coord_ceilings() {
        use std::sync::atomic::AtomicBool;

        let dir = tempfile::tempdir().unwrap();
        let proj = LocalProjector::new(52.52, 13.40);
        let bbox = [[52.50, 13.38, 52.54, 13.42]];

        // 1. P0-C: Cancellation MUST stop BEFORE reading a corrupt trailing second blob!
        let pbf_cancel_path = dir.path().join("cancel_stop.osm.pbf");
        let mut bytes =
            build_synthetic_pbf_blob(&[(1, 52.52, 13.40), (2, 52.521, 13.401)], &[(10, &[1, 2])]);
        // Append deliberate corrupt header size (100 MB) that BlobReader would reject if traversed!
        bytes.extend_from_slice(&0x0600_0000u32.to_be_bytes());
        bytes.extend_from_slice(&[0xff; 16]);
        std::fs::write(&pbf_cancel_path, &bytes).unwrap();

        let cancelled = AtomicBool::new(true);
        let res = read_osm_pbf_bboxes_bounded(
            &pbf_cancel_path,
            &proj,
            &bbox,
            1.0,
            Some(&cancelled),
            1000,
            1000,
        );
        let err_msg = res
            .expect_err("cancelled PBF read must return Err")
            .to_string();
        assert!(
            err_msg.to_lowercase().contains("cancelled"),
            "Cancellation must abort before hitting corrupt blob 2, got: {err_msg}"
        );

        // 2. P1-E: Exceeding way_limit returns explicit error (never silently truncates!)
        let pbf_ways_path = dir.path().join("way_limit.osm.pbf");
        let ways_bytes = build_synthetic_pbf_blob(
            &[(1, 52.52, 13.40), (2, 52.521, 13.401), (3, 52.522, 13.402)],
            &[(10, &[1, 2]), (11, &[2, 3]), (12, &[1, 3])],
        );
        std::fs::write(&pbf_ways_path, &ways_bytes).unwrap();

        // Sanity: plenty of room parses all 3 ways cleanly
        let ok_ext =
            read_osm_pbf_bboxes_bounded(&pbf_ways_path, &proj, &bbox, 1.0, None, 100, 10).unwrap();
        assert_eq!(ok_ext.vectors.roads.len(), 3);

        // Ceiling of 2 ways must return explicit way-limit error instead of silently dropping way #3!
        let limit_err =
            read_osm_pbf_bboxes_bounded(&pbf_ways_path, &proj, &bbox, 1.0, None, 100, 2)
                .expect_err("exceeding max_ways must return explicit Err")
                .to_string();
        assert!(
            limit_err.to_lowercase().contains("way ceiling"),
            "Expected explicit way ceiling error, got: {limit_err}"
        );

        // Mid-stream ceiling hit inside Blob 1 MUST break out before touching corrupt Blob 2 (P0-C)!
        let pbf_mid_stop = dir.path().join("mid_stream_stop.osm.pbf");
        let mut mid_bytes = ways_bytes;
        mid_bytes.extend_from_slice(&0x0600_0000u32.to_be_bytes());
        mid_bytes.extend_from_slice(&[0xff; 16]);
        std::fs::write(&pbf_mid_stop, &mid_bytes).unwrap();
        let mid_err = read_osm_pbf_bboxes_bounded(&pbf_mid_stop, &proj, &bbox, 1.0, None, 100, 2)
            .expect_err("mid-stream way ceiling must return explicit Err")
            .to_string();
        assert!(
            mid_err.to_lowercase().contains("way ceiling"),
            "Mid-stream ceiling must abort on Blob 1 before corrupt Blob 2, got: {mid_err}"
        );

        // 3. P1-E: Exceeding aggregate coordinate ceiling (max_ways * 24) returns explicit error!
        let pbf_coord_path = dir.path().join("coord_limit.osm.pbf");
        let many_nodes: Vec<(i64, f64, f64)> = (1..=60)
            .map(|i| (i, 52.52 + (i as f64) * 1e-5, 13.40 + (i as f64) * 1e-5))
            .collect();
        let node_ids: Vec<i64> = (1..=60).collect();
        let coord_bytes = build_synthetic_pbf_blob(&many_nodes, &[(99, &node_ids)]);
        std::fs::write(&pbf_coord_path, &coord_bytes).unwrap();
        let coord_err =
            read_osm_pbf_bboxes_bounded(&pbf_coord_path, &proj, &bbox, 1.0, None, 1000, 2)
                .expect_err("exceeding max_coords (48) must return explicit Err")
                .to_string();
        assert!(
            coord_err.to_lowercase().contains("vertex ceiling"),
            "Expected explicit vertex ceiling error, got: {coord_err}"
        );

        // 4. NEW-P2-2: Exceeding relation ceiling (4,096 multipolygon relations) returns explicit Err
        //    and aborts mid-stream before touching a corrupt trailing Blob 2!
        let pbf_rel_path = dir.path().join("rel_limit.osm.pbf");
        let mut st = Vec::new();
        for s in ["", "natural", "water", "type", "multipolygon", "outer"] {
            push_len_field(&mut st, 1, s.as_bytes());
        }
        let mut pg_rels = Vec::new();
        for rid in 1..=4105u64 {
            let mut r = Vec::new();
            push_varint_field(&mut r, 1, rid); // id
            let mut keys = Vec::new();
            push_varint(&mut keys, 1); // "natural"
            push_varint(&mut keys, 3); // "type"
            push_len_field(&mut r, 2, &keys);
            let mut vals = Vec::new();
            push_varint(&mut vals, 2); // "water"
            push_varint(&mut vals, 4); // "multipolygon"
            push_len_field(&mut r, 3, &vals);
            let mut roles = Vec::new();
            push_varint(&mut roles, 5); // "outer"
            push_len_field(&mut r, 8, &roles);
            let mut memids = Vec::new();
            push_varint(&mut memids, zigzag(10)); // way 10
            push_len_field(&mut r, 9, &memids);
            let mut types = Vec::new();
            push_varint(&mut types, 1); // WAY
            push_len_field(&mut r, 10, &types);
            push_len_field(&mut pg_rels, 4, &r);
        }
        let mut pblock = Vec::new();
        push_len_field(&mut pblock, 1, &st);
        push_len_field(&mut pblock, 2, &pg_rels);
        let mut blob = Vec::new();
        push_len_field(&mut blob, 1, &pblock);
        push_varint_field(&mut blob, 2, pblock.len() as u64);
        let mut header = Vec::new();
        push_len_field(&mut header, 1, b"OSMData");
        push_varint_field(&mut header, 3, blob.len() as u64);
        let mut rel_bytes = {
            let mut st1 = Vec::new();
            push_len_field(&mut st1, 1, b"");
            let mut pg_n = Vec::new();
            for &(id, lat, lon) in &[(1i64, 52.52f64, 13.40f64), (2i64, 52.521f64, 13.401f64)] {
                let mut n = Vec::new();
                push_varint_field(&mut n, 1, zigzag(id));
                push_varint_field(&mut n, 8, zigzag((lat * 1e7).round() as i64));
                push_varint_field(&mut n, 9, zigzag((lon * 1e7).round() as i64));
                push_len_field(&mut pg_n, 1, &n);
            }
            let mut pg_w = Vec::new();
            let mut w = Vec::new();
            push_varint_field(&mut w, 1, 10);
            let mut packed_refs = Vec::new();
            push_varint(&mut packed_refs, zigzag(1));
            push_varint(&mut packed_refs, zigzag(1)); // delta 2 - 1 = 1
            push_len_field(&mut w, 8, &packed_refs);
            push_len_field(&mut pg_w, 3, &w);
            let mut pb = Vec::new();
            push_len_field(&mut pb, 1, &st1);
            push_len_field(&mut pb, 2, &pg_n);
            push_len_field(&mut pb, 2, &pg_w);
            let mut bl = Vec::new();
            push_len_field(&mut bl, 1, &pb);
            push_varint_field(&mut bl, 2, pb.len() as u64);
            let mut hd = Vec::new();
            push_len_field(&mut hd, 1, b"OSMData");
            push_varint_field(&mut hd, 3, bl.len() as u64);
            let mut f = Vec::new();
            f.extend_from_slice(&(hd.len() as u32).to_be_bytes());
            f.extend_from_slice(&hd);
            f.extend_from_slice(&bl);
            f
        };
        rel_bytes.extend_from_slice(&(header.len() as u32).to_be_bytes());
        rel_bytes.extend_from_slice(&header);
        rel_bytes.extend_from_slice(&blob);
        // Append corrupt Blob 3 to verify mid-stream relation ceiling stops immediately!
        rel_bytes.extend_from_slice(&0x0600_0000u32.to_be_bytes());
        rel_bytes.extend_from_slice(&[0xff; 16]);
        std::fs::write(&pbf_rel_path, &rel_bytes).unwrap();
        let rel_err =
            read_osm_pbf_bboxes_bounded(&pbf_rel_path, &proj, &bbox, 1.0, None, 1000, 100)
                .expect_err("exceeding relation ceiling must return explicit Err")
                .to_string();
        assert!(
            rel_err.to_lowercase().contains("relation ceiling"),
            "Expected explicit relation ceiling error before corrupt Blob 3, got: {rel_err}"
        );
    }

    #[test]
    fn pbf_extract_catalog_covers_planet_continents_and_countries_with_valid_latest_urls() {
        let cat = pbf_extract_catalog();
        assert!(
            cat.len() >= 70,
            "Expected >=70 PBF extracts, got {}",
            cat.len()
        );
        let mut keys = HashSet::new();
        for spec in cat {
            assert!(keys.insert(spec.key), "Duplicate catalog key {}", spec.key);
            assert!(
                spec.url.starts_with("https://") && spec.url.ends_with("-latest.osm.pbf"),
                "Invalid -latest.osm.pbf URL for {}: {}",
                spec.key,
                spec.url
            );
            assert!(spec.browse_url.starts_with("https://"));
            assert!(spec.approx_mb >= 1);
            assert_eq!(geofabrik_spec_for_key(spec.key).unwrap().key, spec.key);
        }
        assert_eq!(geofabrik_spec_for_key("UK").unwrap().key, "GB");
        assert_eq!(geofabrik_spec_for_key("planet").unwrap().key, "EARTH");
        assert_eq!(geofabrik_spec_for_key("EUROPE").unwrap().scope, "continent");
        let sg = geofabrik_spec_for_key("SG").unwrap();
        let my = geofabrik_spec_for_key("MY").unwrap();
        assert_eq!(sg.key, "SG");
        assert_eq!(
            pbf_canonical_stem(sg),
            pbf_canonical_stem(my),
            "SG and MY share the same regional archive and must deduplicate cache/lock stems"
        );
        assert_eq!(pbf_canonical_stem(sg), "malaysia-singapore-brunei");
        for code in supported_geofabrik_countries() {
            assert!(
                geofabrik_url_for_country(code).is_some(),
                "Supported code {code} missing URL"
            );
        }
    }
}
