use wf_ir::schema::{AttributionEntry, DataPreset};

/// Official Copernicus DEM GLO-30 modified-data attribution notice (exact wording prescribed by
/// Copernicus Data Space Ecosystem / ESA / DLR / Airbus guidelines).
pub const COPERNICUS_GLO30_MODIFIED_ATTRIBUTION: &str = "produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved.";
pub const COPERNICUS_GLO30_LICENSE: &str = "Copernicus DEM License (https://dataspace.copernicus.eu/explore-data/data-collections/copernicus-contributing-missions/collections-description/COP-DEM)";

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
            c.add_optional(
                COPERNICUS_GLO30_MODIFIED_ATTRIBUTION,
                COPERNICUS_GLO30_LICENSE,
                false,
            );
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
    let has_eox_cc_by_nc_sa = entries.iter().any(|e| {
        e.dataset.contains("s2maps.eu")
            || e.dataset.contains("Sentinel-2 cloudless")
            || e.license.contains("CC BY-NC-SA 4.0")
    });
    for entry in entries {
        let tag = if entry.non_commercial {
            " [NON-COMMERCIAL]"
        } else {
            ""
        };
        out.push_str(&format!("- {} ({}){}\n", entry.dataset, entry.license, tag));
    }
    if has_eox_cc_by_nc_sa {
        out.push_str(
            "\nEOX Sentinel-2 Cloudless 2024 — CC BY-NC-SA 4.0 Notice:\n\
             - License: https://creativecommons.org/licenses/by-nc-sa/4.0/\n\
             - Modifications by WorldForge: source imagery was cropped, resampled, color/brightness-adjusted, micro-grain filtered, and encoded into DXT1 ground textures or sampled into terrain vertex colors.\n\
             - ShareAlike: adapted imagery derivatives must be distributed under the same CC BY-NC-SA 4.0 license (https://creativecommons.org/licenses/by-nc-sa/4.0/) for non-commercial use only.\n",
        );
    }
    out
}
