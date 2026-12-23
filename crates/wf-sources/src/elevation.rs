use std::f64::consts::PI;

pub fn decode_terrarium_rgb(r: u8, g: u8, b: u8) -> f32 {
    (f32::from(r) * 256.0 + f32::from(g) + f32::from(b) / 256.0) - 32768.0
}

pub trait ElevationProvider: Send + Sync {
    fn name(&self) -> &'static str;
    fn sample(&self, lat: f64, lon: f64) -> Option<f32>;
}

pub struct FlatZeroProvider;

impl ElevationProvider for FlatZeroProvider {
    fn name(&self) -> &'static str {
        "FlatZeroFallback"
    }
    fn sample(&self, _lat: f64, _lon: f64) -> Option<f32> {
        Some(0.0)
    }
}

pub struct ElevationCascade {
    providers: Vec<Box<dyn ElevationProvider>>,
}

impl ElevationCascade {
    pub fn new(providers: Vec<Box<dyn ElevationProvider>>) -> Self {
        Self { providers }
    }

    pub fn sample(&self, lat: f64, lon: f64) -> f32 {
        for provider in &self.providers {
            if let Some(val) = provider.sample(lat, lon) {
                return val;
            }
        }
        0.0
    }
}

pub fn sample_elevation_grid(
    cascade: &ElevationCascade,
    origin_lat: f64,
    origin_lon: f64,
    width: u32,
    height: u32,
    tile_size_m: f64,
) -> Vec<f32> {
    let mut out = Vec::with_capacity((width * height) as usize);
    let meters_per_deg_lat = 111_320.0;
    let meters_per_deg_lon = 111_320.0 * (origin_lat * PI / 180.0).cos().max(0.1);
    for py in 0..height {
        let dy = (f64::from(py) / f64::from(height.max(1))) * tile_size_m;
        let lat = origin_lat + dy / meters_per_deg_lat;
        for px in 0..width {
            let dx = (f64::from(px) / f64::from(width.max(1))) * tile_size_m;
            let lon = origin_lon + dx / meters_per_deg_lon;
            out.push(cascade.sample(lat, lon));
        }
    }
    out
}
