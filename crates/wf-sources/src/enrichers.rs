use wf_ir::schema::{AttributionEntry, DataPreset};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnricherOutcome {
    Applied,
    Fallback(&'static str),
}

#[derive(Debug, Default, Clone)]
pub struct AttributionCollector {
    entries: Vec<AttributionEntry>,
}

impl AttributionCollector {
    /// Records only datasets actually fetched during the build.
    /// Optional non-commercial sources should be recorded via `add_optional` only when fetched.
    pub fn for_actual_sources(
        used_osm: bool,
        used_terrarium: bool,
        include_non_commercial: bool,
    ) -> Self {
        Self::for_actual_sources_detailed(
            used_osm,
            used_terrarium,
            false,
            false,
            include_non_commercial,
        )
    }

    pub fn for_actual_sources_detailed(
        used_osm: bool,
        used_terrarium: bool,
        used_copernicus: bool,
        used_osm_landcover: bool,
        _include_non_commercial: bool,
    ) -> Self {
        let mut c = Self::default();
        if used_osm {
            c.add_optional("OpenStreetMap", "ODbL", false);
        }
        if used_osm_landcover {
            c.add_optional("OpenStreetMap Landuse / Natural Polygons", "ODbL", false);
        }
        if used_copernicus {
            c.add_optional("Copernicus DEM GLO-30 (ESA / Airbus)", "CC-BY 4.0", false);
        }
        if used_terrarium {
            c.add_optional(
                "AWS Mapzen Terrarium DEM (SRTM / NED / ETOPO1 / GMTED)",
                "Open / Public Domain",
                false,
            );
        }
        c
    }

    pub fn for_preset(preset: DataPreset) -> Self {
        let mut c = Self::default();
        c.add_optional("OpenStreetMap", "ODbL", false);
        c.add_optional(
            "AWS Mapzen Terrarium DEM (SRTM / NED / ETOPO1 / GMTED)",
            "Open / Public Domain",
            false,
        );
        c.add_optional("ESA WorldCover 10m", "CC-BY 4.0", false);
        if matches!(preset, DataPreset::Balanced | DataPreset::Ultra) {
            c.add_optional(
                "Overture Maps",
                "CC-BY 4.0 / ODbL / CDLA-Permissive-2.0",
                false,
            );
            c.add_optional("Meta / WRI Global Canopy Height", "CC-BY 4.0", false);
            c.add_optional("Köppen-Geiger 1km", "CC-BY 4.0", false);
            c.add_optional("ISRIC SoilGrids 250m", "CC-BY 4.0", false);
        }
        c
    }

    pub fn add_optional(&mut self, dataset: &str, license: &str, non_commercial: bool) {
        if !self.entries.iter().any(|e| e.dataset == dataset) {
            self.entries.push(AttributionEntry {
                dataset: dataset.to_string(),
                license: license.to_string(),
                non_commercial,
            });
        }
    }

    pub fn entries(&self) -> Vec<AttributionEntry> {
        self.entries.clone()
    }
}

pub fn render_attribution_txt(entries: &[AttributionEntry]) -> String {
    let mut out = String::from(
        "WorldForge Generated Mod — Dataset Attribution\n==============================================\n\n",
    );
    let has_nc = entries.iter().any(|e| e.non_commercial);
    if has_nc {
        out.push_str(
            "WARNING: NON-COMMERCIAL datasets enabled. Do not distribute commercially.\n\n",
        );
    }
    for entry in entries {
        let tag = if entry.non_commercial {
            " [NON-COMMERCIAL]"
        } else {
            ""
        };
        out.push_str(&format!("- {} ({}){}\n", entry.dataset, entry.license, tag));
    }
    out
}
