use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScaleMode {
    OneToOne,
    OneToFive,
    OneToTen,
    OneToNineteen,
    OneToFifty,
    OneToOneHundred,
    OneToTwoHundredFifty,
}

impl ScaleMode {
    pub fn divisor(self) -> f64 {
        match self {
            Self::OneToOne => 1.0,
            Self::OneToFive => 5.0,
            Self::OneToTen => 10.0,
            Self::OneToNineteen => 19.0,
            Self::OneToFifty => 50.0,
            Self::OneToOneHundred => 100.0,
            Self::OneToTwoHundredFifty => 250.0,
        }
    }

    /// Vertical compression divisor paired with horizontal scale so compressed
    /// mountain and global regions retain realistic relief without >100% cliff walls.
    pub fn vertical_divisor(self) -> f64 {
        match self {
            Self::OneToOne => 1.0,
            Self::OneToFive => 4.0,
            Self::OneToTen => 8.0,
            Self::OneToNineteen => 15.0,
            Self::OneToFifty => 35.0,
            Self::OneToOneHundred => 65.0,
            Self::OneToTwoHundredFifty => 120.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DataPreset {
    Fast,
    Balanced,
    Ultra,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttributionEntry {
    pub dataset: String,
    pub license: String,
    pub non_commercial: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldManifest {
    pub schema_version: String,
    pub origin_lat: f64,
    pub origin_lon: f64,
    #[serde(default)]
    pub origin_sw_lat: Option<f64>,
    #[serde(default)]
    pub origin_sw_lon: Option<f64>,
    #[serde(default)]
    pub projection_span_lon_deg: Option<f64>,
    pub scale: ScaleMode,
    pub preset: DataPreset,
    pub tile_size_m: f64,
    pub tiles: Vec<String>,
    pub attribution: Vec<AttributionEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_generation_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RoadFeature {
    pub id: u64,
    pub class: String,
    pub lanes: u8,
    pub width_m: f32,
    pub surface: String,
    pub speed_kph: u16,
    pub z_layer: i8,
    pub oneway: bool,
    pub points_xyz: Vec<[f64; 3]>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub route_ref: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bridge_structure: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub destination: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub turn_lanes: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JunctionKind {
    ThreeWay,
    FourWay,
    Roundabout,
    Ramp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JunctionFeature {
    pub id: u64,
    pub kind: JunctionKind,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub edge_angles_rad: Vec<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RailFeature {
    pub id: u64,
    pub electrified: bool,
    pub z_layer: i8,
    pub points_xyz: Vec<[f64; 3]>,
    #[serde(default)]
    pub is_tram: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaterFeature {
    pub id: u64,
    pub is_polygon: bool,
    pub width_m: f32,
    pub points_xy: Vec<[f64; 2]>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BuildingFeature {
    pub id: u64,
    pub height_m: f32,
    #[serde(default)]
    pub min_height_m: f32,
    #[serde(default)]
    pub ground_y: f32,
    pub floors: u16,
    pub roof_shape: String,
    pub roof_color: String,
    pub material: String,
    pub use_kind: String,
    pub landmark: bool,
    pub footprint_xy: Vec<[f64; 2]>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub address: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PropFeature {
    pub id: u64,
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub heading_rad: f32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subkind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points_xy: Vec<[f64; 2]>,
    #[serde(default)]
    pub z_layer: i8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EconomyAdminFeature {
    pub id: u64,
    pub kind: String,
    pub name: String,
    pub country_code: String,
    pub driving_side: String,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone)]
pub struct TileRasters {
    pub width: u32,
    pub height: u32,
    pub elevation_m: Vec<f32>,
    pub landcover: Vec<u8>,
    pub canopy_m: Vec<u8>,
    pub environment_rgba: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct TileVectors {
    pub roads: Vec<RoadFeature>,
    pub junctions: Vec<JunctionFeature>,
    pub rails: Vec<RailFeature>,
    pub water: Vec<WaterFeature>,
    pub buildings: Vec<BuildingFeature>,
    pub props: Vec<PropFeature>,
    pub economy_admin: Vec<EconomyAdminFeature>,
}
