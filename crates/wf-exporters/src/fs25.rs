use crate::{
    build_attribution_txt, encode_16bit_gray_png, load_stitched_world, sample_bilinear,
    write_zip_entry,
};
use anyhow::Result;
use serde::Serialize;
use std::path::Path;
use zip::ZipWriter;

#[derive(Debug, Serialize)]
pub struct Fs25Summary {
    pub zip_path: String,
    pub dem_size: u32,
    pub road_count: usize,
    pub building_count: usize,
    pub units_per_pixel: f64,
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn encode_gray8_png(grid: &[u8], w: u32, h: u32) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    {
        let mut enc = png::Encoder::new(std::io::Cursor::new(&mut buf), w, h);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header()?;
        writer.write_image_data(grid)?;
    }
    Ok(buf)
}

fn encode_mod_icon_png(
    rasters: &wf_ir::schema::TileRasters,
    asphalt_grid: &[u8],
    weight_size: usize,
) -> Result<Vec<u8>> {
    const ICON_SIZE: u32 = 256;
    let mut rgb = vec![0u8; (ICON_SIZE * ICON_SIZE * 3) as usize];
    let min_e = rasters
        .elevation_m
        .iter()
        .copied()
        .fold(f32::INFINITY, f32::min);
    let max_e = rasters
        .elevation_m
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max);
    let min_e = if min_e.is_finite() { min_e } else { 0.0 };
    let span = (max_e - min_e).max(1.0);
    let rw = rasters.width.max(1) as usize;
    let rh = rasters.height.max(1) as usize;

    for y in 0..(ICON_SIZE as usize) {
        let v = y as f64 / (ICON_SIZE - 1) as f64;
        let wy = ((v * (weight_size - 1) as f64).round() as usize).min(weight_size - 1);
        let ly = ((v * (rh - 1) as f64).round() as usize).min(rh - 1);
        for x in 0..(ICON_SIZE as usize) {
            let u = x as f64 / (ICON_SIZE - 1) as f64;
            let wx = ((u * (weight_size - 1) as f64).round() as usize).min(weight_size - 1);
            let lx = ((u * (rw - 1) as f64).round() as usize).min(rw - 1);
            let e_norm = ((sample_bilinear(rasters, u, v) - min_e) / span).clamp(0.0, 1.0);
            let shade = 0.65 + 0.35 * e_norm;
            let lc = rasters.landcover.get(ly * rw + lx).copied().unwrap_or(1);
            let mut c = match lc {
                5 => [46.0f32, 108.0, 174.0], // water
                4 => [115.0, 118.0, 124.0],   // urban
                3 => [164.0, 152.0, 74.0],    // farmland
                2 => [42.0, 92.0, 44.0],      // forest
                6 => [130.0, 126.0, 120.0],   // rock
                _ => [88.0, 134.0, 68.0],     // grass
            };
            if asphalt_grid[wy * weight_size + wx] > 128 {
                c = [52.0, 56.0, 62.0];
            }
            let idx = (y * (ICON_SIZE as usize) + x) * 3;
            rgb[idx] = (c[0] * shade).clamp(0.0, 255.0) as u8;
            rgb[idx + 1] = (c[1] * shade).clamp(0.0, 255.0) as u8;
            rgb[idx + 2] = (c[2] * shade).clamp(0.0, 255.0) as u8;
        }
    }

    let mut buf = Vec::new();
    {
        let mut enc = png::Encoder::new(std::io::Cursor::new(&mut buf), ICON_SIZE, ICON_SIZE);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header()?;
        writer.write_image_data(&rgb)?;
    }
    Ok(buf)
}

pub fn export_fs25_zip(ir_root: &Path, out_zip: &Path, mod_name: &str) -> Result<Fs25Summary> {
    let world = load_stitched_world(ir_root)?;
    let rasters = world.rasters;
    let vectors = world.vectors;
    let world_w = world.world_width_m.max(1.0);
    let world_d = world.world_depth_m.max(1.0);
    let world_size = world_w.max(world_d);
    if let Some(parent) = out_zip.parent() {
        std::fs::create_dir_all(parent)?;
    }

    const DEM_SIZE: u32 = 1025;
    let units_per_pixel = (world_size / 1024.0).clamp(1.0, 8.0);
    let terrain_span = 1024.0 * units_per_pixel;
    let terrain_half = terrain_span * 0.5;

    let safe_name = xml_escape(mod_name);
    let png_bytes = encode_16bit_gray_png(&rasters, DEM_SIZE, DEM_SIZE)?;
    let attr = build_attribution_txt(ir_root)?;

    let max_e = rasters
        .elevation_m
        .iter()
        .copied()
        .fold(f32::NEG_INFINITY, f32::max);
    let min_e = rasters
        .elevation_m
        .iter()
        .copied()
        .fold(f32::INFINITY, f32::min);
    let min_e = if min_e.is_finite() { min_e } else { 0.0 };
    let height_scale = if max_e.is_finite() {
        (max_e - min_e).max(1.0)
    } else {
        255.0
    };

    let mod_desc = format!(
        r#"<?xml version="1.0" encoding="utf-8" standalone="no" ?>
<modDesc descVersion="95">
    <author>WorldForge</author>
    <version>0.4.0.0</version>
    <title>
        <en>WorldForge: {safe_name}</en>
    </title>
    <description>
        <en>Real-world terrain, roads, farmlands, forests, and buildings generated by WorldForge Studio.</en>
    </description>
    <iconFilename>icon.png</iconFilename>
    <multiplayer supported="true"/>
    <maps>
        <map id="{safe_name}" className="FSBaseMission" filename="maps/map.i3d" configFilename="maps/map.xml" defaultVehiclesXMLFilename="maps/vehicles.xml" defaultPlaceablesXMLFilename="maps/placeables.xml">
            <title><en>{safe_name}</en></title>
            <description><en>WorldForge real-world map</en></description>
        </map>
    </maps>
</modDesc>
"#
    );

    let mut i3d = format!(
        r#"<?xml version="1.0" encoding="iso-8859-1"?>
<i3D name="{safe_name}" version="1.6" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="http://i3d.giants.ch/schema/i3d-1.6.xsd">
  <Asset>
    <Export program="WorldForge" version="0.4.0"/>
  </Asset>
  <Files>
    <File fileId="1" filename="map_dem.png"/>
    <File fileId="2" filename="data/grass01_weight.png"/>
    <File fileId="3" filename="data/asphalt01_weight.png"/>
    <File fileId="4" filename="data/forest01_weight.png"/>
    <File fileId="5" filename="data/farmland01_weight.png"/>
  </Files>
  <Materials>
    <Material name="terrain_mat" materialId="1" diffuseColor="0.36 0.48 0.28 1"/>
  </Materials>
  <Shapes>
    <TerrainData name="terrainData" terrainDataId="1" heightMapId="1" heightScale="{height_scale:.2}" unitsPerPixel="{units_per_pixel:.3}" lodBlendStart="200" lodBlendEnd="300" detailLodBlendDelta="64" normalMapMaxUpdate="64" patchSize="64">
      <Layers>
        <Layer name="grass01" weightMapId="2"/>
        <Layer name="asphalt01" weightMapId="3"/>
        <Layer name="forest01" weightMapId="4"/>
        <Layer name="farmland01" weightMapId="5"/>
      </Layers>
    </TerrainData>
  </Shapes>
  <Scene>
    <TerrainTransformGroup name="terrain" nodeId="1" terrainDataId="1" materialIds="1"/>
    <Light name="sun" nodeId="2" type="directional" color="1 0.98 0.92" emitDiffuse="true"/>
    <Camera name="persp" nodeId="3" translation="0 150 0" rotation="-35 0 0"/>
"#
    );
    let mut node_id = 10u32;
    let mut building_count = 0usize;
    for b in vectors.buildings.iter().take(250) {
        if b.footprint_xy.is_empty() {
            continue;
        }
        let cx = b.footprint_xy.iter().map(|p| p[0]).sum::<f64>() / (b.footprint_xy.len() as f64);
        let cz = b.footprint_xy.iter().map(|p| p[1]).sum::<f64>() / (b.footprint_xy.len() as f64);
        // Scale building positions cleanly into [-terrain_half..+terrain_half]
        let tx = ((cx / world_w).clamp(0.0, 1.0) * terrain_span) - terrain_half;
        let tz = ((cz / world_d).clamp(0.0, 1.0) * terrain_span) - terrain_half;
        let ty = (b.ground_y - min_e).max(0.0);
        i3d.push_str(&format!(
            "    <TransformGroup name=\"bldg_{}\" nodeId=\"{}\" translation=\"{:.2} {:.2} {:.2}\"/>\n",
            b.id, node_id, tx, ty, tz
        ));
        node_id += 1;
        building_count += 1;
    }
    i3d.push_str("  </Scene>\n</i3D>\n");

    let map_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8" standalone="no" ?>
<map width="{span}" height="{span}" imageFilename="maps/map_dem.png">
    <filename>maps/map.i3d</filename>
    <base>
        <filename>maps/map.i3d</filename>
    </base>
    <hotspots/>
    <farmlands filename="maps/farmlands.xml"/>
</map>
"#,
        span = terrain_span.round() as u32
    );
    let farmlands_xml = r#"<?xml version="1.0" encoding="utf-8" standalone="no" ?>
<map>
    <farmlands densityMapFilename="maps/data/infoLayer_farmland.png" numChannels="8" pricePerHa="15000">
        <farmland id="1" priceScale="1.0" npcName="NPC_DEFAULT" defaultFarmProperty="true"/>
        <farmland id="2" priceScale="1.2" npcName="NPC_DEFAULT"/>
    </farmlands>
</map>
"#;
    let empty_items_xml =
        "<?xml version=\"1.0\" encoding=\"utf-8\" standalone=\"no\" ?>\n<items/>\n";

    const WSIZE: usize = 512;
    let mut asphalt_grid = vec![0u8; WSIZE * WSIZE];
    let mut forest_grid = vec![0u8; WSIZE * WSIZE];
    let mut farmland_grid = vec![0u8; WSIZE * WSIZE];
    let mut grass_grid = vec![0u8; WSIZE * WSIZE];
    let mut info_farmland = vec![1u8; WSIZE * WSIZE];

    let rw = rasters.width.max(1) as usize;
    let rh = rasters.height.max(1) as usize;
    for row in 0..WSIZE {
        let ly = ((row as f64 / (WSIZE - 1) as f64) * (rh - 1) as f64).round() as usize;
        for col in 0..WSIZE {
            let lx = ((col as f64 / (WSIZE - 1) as f64) * (rw - 1) as f64).round() as usize;
            let idx = row * WSIZE + col;
            match rasters.landcover.get(ly * rw + lx).copied().unwrap_or(1) {
                2 => forest_grid[idx] = 255,
                3 => {
                    farmland_grid[idx] = 255;
                    info_farmland[idx] = 2;
                }
                _ => grass_grid[idx] = 255,
            }
        }
    }

    let px_per_m = (WSIZE as f64) / world_size;
    for road in vectors.roads.iter().take(1000) {
        let brush_r = ((f64::from(road.width_m.max(4.0)) * 0.5 * px_per_m).ceil() as isize).max(1);
        let r2 = (brush_r as f64 + 0.25).powi(2);
        for win in road.points_xyz.windows(2) {
            let x0 = ((win[0][0] / world_w) * (WSIZE - 1) as f64).clamp(0.0, (WSIZE - 1) as f64);
            let z0 = ((win[0][2] / world_d) * (WSIZE - 1) as f64).clamp(0.0, (WSIZE - 1) as f64);
            let x1 = ((win[1][0] / world_w) * (WSIZE - 1) as f64).clamp(0.0, (WSIZE - 1) as f64);
            let z1 = ((win[1][2] / world_d) * (WSIZE - 1) as f64).clamp(0.0, (WSIZE - 1) as f64);
            let steps = ((x1 - x0).abs().max((z1 - z0).abs()).ceil() as usize).max(1);
            for s in 0..=steps {
                let t = s as f64 / steps as f64;
                let cx = (x0 + (x1 - x0) * t).round() as isize;
                let cz = (z0 + (z1 - z0) * t).round() as isize;
                for dz in -brush_r..=brush_r {
                    let pz = cz + dz;
                    if pz < 0 || pz >= WSIZE as isize {
                        continue;
                    }
                    for dx in -brush_r..=brush_r {
                        let px = cx + dx;
                        if px < 0 || px >= WSIZE as isize {
                            continue;
                        }
                        if (dx * dx + dz * dz) as f64 <= r2 {
                            let idx = (pz as usize) * WSIZE + (px as usize);
                            asphalt_grid[idx] = 255;
                            grass_grid[idx] = 0;
                            forest_grid[idx] = 0;
                            farmland_grid[idx] = 0;
                        }
                    }
                }
            }
        }
    }

    let asphalt_buf = encode_gray8_png(&asphalt_grid, WSIZE as u32, WSIZE as u32)?;
    let grass_buf = encode_gray8_png(&grass_grid, WSIZE as u32, WSIZE as u32)?;
    let forest_buf = encode_gray8_png(&forest_grid, WSIZE as u32, WSIZE as u32)?;
    let farmland_buf = encode_gray8_png(&farmland_grid, WSIZE as u32, WSIZE as u32)?;
    let info_farmland_buf = encode_gray8_png(&info_farmland, WSIZE as u32, WSIZE as u32)?;
    let icon_buf = encode_mod_icon_png(&rasters, &asphalt_grid, WSIZE)?;

    let file = std::fs::File::create(out_zip)?;
    let mut zip = ZipWriter::new(file);
    write_zip_entry(&mut zip, "modDesc.xml", mod_desc.as_bytes())?;
    write_zip_entry(&mut zip, "icon.png", &icon_buf)?;
    write_zip_entry(&mut zip, "maps/map_dem.png", &png_bytes)?;
    write_zip_entry(&mut zip, "maps/map.i3d", i3d.as_bytes())?;
    write_zip_entry(&mut zip, "maps/map.xml", map_xml.as_bytes())?;
    write_zip_entry(&mut zip, "maps/farmlands.xml", farmlands_xml.as_bytes())?;
    write_zip_entry(&mut zip, "maps/vehicles.xml", empty_items_xml.as_bytes())?;
    write_zip_entry(&mut zip, "maps/placeables.xml", empty_items_xml.as_bytes())?;
    write_zip_entry(&mut zip, "maps/data/grass01_weight.png", &grass_buf)?;
    write_zip_entry(&mut zip, "maps/data/asphalt01_weight.png", &asphalt_buf)?;
    write_zip_entry(&mut zip, "maps/data/forest01_weight.png", &forest_buf)?;
    write_zip_entry(&mut zip, "maps/data/farmland01_weight.png", &farmland_buf)?;
    write_zip_entry(
        &mut zip,
        "maps/data/infoLayer_farmland.png",
        &info_farmland_buf,
    )?;
    write_zip_entry(&mut zip, "ATTRIBUTION.txt", attr.as_bytes())?;
    zip.finish()?;

    Ok(Fs25Summary {
        zip_path: out_zip.to_string_lossy().to_string(),
        dem_size: DEM_SIZE,
        road_count: vectors.roads.len(),
        building_count,
        units_per_pixel,
    })
}
