use crate::{build_attribution_txt, load_stitched_world, sample_bilinear, write_zip_entry};
use anyhow::Result;
use serde::Serialize;
use std::path::Path;
use wf_ir::schema::BuildingFeature;
use zip::ZipWriter;

#[derive(Debug, Serialize)]
pub struct BeamNgSummary {
    pub zip_path: String,
    pub road_count: usize,
    pub building_count: usize,
    pub forest_count: usize,
    pub heightmap_size: u32,
}

fn sample_landcover_nearest(rasters: &wf_ir::schema::TileRasters, u: f64, v: f64) -> u8 {
    let w = rasters.width as usize;
    let h = rasters.height as usize;
    if w == 0 || h == 0 || rasters.landcover.is_empty() {
        return 1;
    }
    let px = (u.clamp(0.0, 1.0) * (w.saturating_sub(1) as f64)).round() as usize;
    let py = (v.clamp(0.0, 1.0) * (h.saturating_sub(1) as f64)).round() as usize;
    rasters.landcover.get(py * w + px).copied().unwrap_or(1)
}

/// Encodes a genuine BeamNG.drive binary `.ter` v9 terrain file:
/// - `u8` version (`9`)
/// - `u32` size (`512`)
/// - `size * size` `u16` little-endian heightmap samples
/// - `size * size` `u8` material layer indices (`0=Grass, 1=Asphalt, 2=Rock, 3=Forest`)
/// - `u32` material count (`4`)
/// - length-prefixed (`u8`) material names
fn encode_beamng_ter_v9(
    rasters: &wf_ir::schema::TileRasters,
    size: u32,
    world_w: f64,
    world_d: f64,
    square_extent: f64,
    min_e: f32,
    max_height: f32,
) -> Vec<u8> {
    let materials = ["Grass", "Asphalt", "Rock", "Forest"];
    let count = (size as usize) * (size as usize);
    let mut out = Vec::with_capacity(5 + count * 3 + 64);

    // Header: version 9 + grid size
    out.push(9u8);
    out.extend_from_slice(&size.to_le_bytes());

    let span = max_height.max(1.0);
    let pad_x = (square_extent - world_w) * 0.5;
    let pad_z = (square_extent - world_d) * 0.5;
    let mut layer_indices = Vec::with_capacity(count);

    for row in 0..size {
        // Flip vertical axis so `.ter` row 0 = SOUTH (position.y = -half_size) and row size-1 = NORTH (+Y)
        let src_row = size - 1 - row;
        let wz = (f64::from(src_row) / f64::from(size.saturating_sub(1).max(1))) * square_extent;
        let v = ((wz - pad_z) / world_d).clamp(0.0, 1.0);
        for col in 0..size {
            let wx = (f64::from(col) / f64::from(size.saturating_sub(1).max(1))) * square_extent;
            let u = ((wx - pad_x) / world_w).clamp(0.0, 1.0);
            let e = sample_bilinear(rasters, u, v);
            let norm = ((e - min_e) / span).clamp(0.0, 1.0);
            let h_u16 = (norm * 65535.0).round() as u16;
            out.extend_from_slice(&h_u16.to_le_bytes());

            let lc = sample_landcover_nearest(rasters, u, v);
            let mat_idx: u8 = match lc {
                4 => 1, // Asphalt (urban)
                6 => 2, // Rock
                2 => 3, // Forest
                _ => 0, // Grass
            };
            layer_indices.push(mat_idx);
        }
    }

    out.extend_from_slice(&layer_indices);
    out.extend_from_slice(&(materials.len() as u32).to_le_bytes());
    for name in materials {
        let b = name.as_bytes();
        out.push(b.len() as u8);
        out.extend_from_slice(b);
    }
    out
}

/// Builds a valid Collada 1.4.1 `.dae` mesh containing extruded buildings in BeamNG Z-up coordinates.
fn build_buildings_collada_dae(
    buildings: &[BuildingFeature],
    rasters: &wf_ir::schema::TileRasters,
    world_w: f64,
    world_d: f64,
    half_w: f64,
    half_d: f64,
    min_e: f32,
) -> (Vec<u8>, usize) {
    let mut positions: Vec<f32> = Vec::new();
    let mut normals: Vec<f32> = Vec::new();
    let mut tri_indices: Vec<usize> = Vec::new();
    let mut normal_count = 0usize;
    let mut exported_count = 0usize;

    for b in buildings.iter().take(1500) {
        if b.footprint_xy.len() < 3 {
            continue;
        }
        let n_raw = b.footprint_xy.len();
        let cx = b.footprint_xy.iter().map(|p| p[0]).sum::<f64>() / (n_raw as f64);
        let cz = b.footprint_xy.iter().map(|p| p[1]).sum::<f64>() / (n_raw as f64);
        let u = (cx / world_w).clamp(0.0, 1.0);
        let v = (cz / world_d).clamp(0.0, 1.0);
        let ground_z = (sample_bilinear(rasters, u, v) - min_e).max(0.0);
        let roof_z = ground_z + b.height_m.max(3.0);

        // Transform to BeamNG Z-up XY: x = wx - half_w, y = half_d - wz
        let mut ring: Vec<[f64; 2]> = b
            .footprint_xy
            .iter()
            .map(|p| [p[0] - half_w, half_d - p[1]])
            .collect();
        if ring.len() >= 2 {
            let first = ring[0];
            let last = ring[ring.len() - 1];
            if (last[0] - first[0]).hypot(last[1] - first[1]) < 1e-6 {
                ring.pop();
            }
        }
        if ring.len() < 3 {
            continue;
        }
        // Normalize winding to CCW (positive signed area) so wall normals point outward & roof faces +Z
        let signed_area: f64 = ring
            .iter()
            .enumerate()
            .map(|(i, p0)| {
                let p1 = ring[(i + 1) % ring.len()];
                p0[0] * p1[1] - p1[0] * p0[1]
            })
            .sum::<f64>()
            * 0.5;
        if signed_area.abs() < 1e-6 {
            continue;
        }
        if signed_area < 0.0 {
            ring.reverse();
        }
        let n = ring.len();

        // Walls (outward-facing CCW quads)
        for i in 0..n {
            let p0 = ring[i];
            let p1 = ring[(i + 1) % n];
            let x0 = p0[0] as f32;
            let y0 = p0[1] as f32;
            let x1 = p1[0] as f32;
            let y1 = p1[1] as f32;
            let dx = x1 - x0;
            let dy = y1 - y0;
            let len = (dx * dx + dy * dy).sqrt().max(1e-5);
            let nx = dy / len;
            let ny = -dx / len;

            let vbase = positions.len() / 3;
            positions.extend_from_slice(&[
                x0, y0, ground_z, x1, y1, ground_z, x1, y1, roof_z, x0, y0, roof_z,
            ]);
            let ni = normal_count;
            normals.extend_from_slice(&[nx, ny, 0.0]);
            normal_count += 1;
            tri_indices.extend_from_slice(&[
                vbase,
                ni,
                vbase + 1,
                ni,
                vbase + 2,
                ni,
                vbase,
                ni,
                vbase + 2,
                ni,
                vbase + 3,
                ni,
            ]);
        }

        // Earcut-triangulated roof (handles concave footprints with +Z CCW winding)
        let rbase = positions.len() / 3;
        let rni = normal_count;
        normals.extend_from_slice(&[0.0, 0.0, 1.0]);
        normal_count += 1;
        let mut flat = Vec::with_capacity(n * 2);
        for pt in &ring {
            positions.extend_from_slice(&[pt[0] as f32, pt[1] as f32, roof_z]);
            flat.push(pt[0]);
            flat.push(pt[1]);
        }
        let roof_tris = earcutr::earcut(&flat, &[], 2).unwrap_or_default();
        for tri in roof_tris.as_chunks::<3>().0 {
            let (i0, i1, i2) = (tri[0], tri[1], tri[2]);
            let p0 = ring[i0];
            let p1 = ring[i1];
            let p2 = ring[i2];
            let cross = (p1[0] - p0[0]) * (p2[1] - p0[1]) - (p1[1] - p0[1]) * (p2[0] - p0[0]);
            let (a, b_idx, c) = if cross >= 0.0 {
                (i0, i1, i2)
            } else {
                (i0, i2, i1)
            };
            tri_indices.extend_from_slice(&[rbase + a, rni, rbase + b_idx, rni, rbase + c, rni]);
        }
        exported_count += 1;
    }

    let pos_count = positions.len();
    let norm_floats = normals.len();
    let vert_count = pos_count / 3;
    let tri_count = tri_indices.len() / 6;

    let pos_str = positions
        .iter()
        .map(|v| format!("{v:.2}"))
        .collect::<Vec<_>>()
        .join(" ");
    let norm_str = normals
        .iter()
        .map(|v| format!("{v:.3}"))
        .collect::<Vec<_>>()
        .join(" ");
    let idx_str = tri_indices
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(" ");

    let dae = format!(
        r##"<?xml version="1.0" encoding="utf-8"?>
<COLLADA xmlns="http://www.collada.org/2005/11/COLLADASchema" version="1.4.1">
  <asset>
    <contributor><authoring_tool>WorldForge 0.4.0</authoring_tool></contributor>
    <unit name="meter" meter="1"/>
    <up_axis>Z_UP</up_axis>
  </asset>
  <library_materials>
    <material id="wf_building_mat" name="wf_building_mat">
      <instance_effect url="#wf_building_fx"/>
    </material>
  </library_materials>
  <library_effects>
    <effect id="wf_building_fx">
      <profile_COMMON>
        <technique sid="common">
          <lambert>
            <diffuse><color>0.78 0.72 0.65 1.0</color></diffuse>
          </lambert>
        </technique>
      </profile_COMMON>
    </effect>
  </library_effects>
  <library_geometries>
    <geometry id="buildings_mesh" name="buildings_mesh">
      <mesh>
        <source id="buildings_pos">
          <float_array id="buildings_pos_arr" count="{pos_count}">{pos_str}</float_array>
          <technique_common>
            <accessor source="#buildings_pos_arr" count="{vert_count}" stride="3">
              <param name="X" type="float"/><param name="Y" type="float"/><param name="Z" type="float"/>
            </accessor>
          </technique_common>
        </source>
        <source id="buildings_norm">
          <float_array id="buildings_norm_arr" count="{norm_floats}">{norm_str}</float_array>
          <technique_common>
            <accessor source="#buildings_norm_arr" count="{normal_count}" stride="3">
              <param name="X" type="float"/><param name="Y" type="float"/><param name="Z" type="float"/>
            </accessor>
          </technique_common>
        </source>
        <vertices id="buildings_verts">
          <input semantic="POSITION" source="#buildings_pos"/>
        </vertices>
        <triangles count="{tri_count}" material="wf_building_mat">
          <input semantic="VERTEX" source="#buildings_verts" offset="0"/>
          <input semantic="NORMAL" source="#buildings_norm" offset="1"/>
          <p>{idx_str}</p>
        </triangles>
      </mesh>
    </geometry>
  </library_geometries>
  <library_visual_scenes>
    <visual_scene id="Scene" name="Scene">
      <node id="buildings" name="buildings" type="NODE">
        <instance_geometry url="#buildings_mesh">
          <bind_material>
            <technique_common>
              <instance_material symbol="wf_building_mat" target="#wf_building_mat"/>
            </technique_common>
          </bind_material>
        </instance_geometry>
      </node>
    </visual_scene>
  </library_visual_scenes>
  <scene><instance_visual_scene url="#Scene"/></scene>
</COLLADA>
"##
    );
    (dae.into_bytes(), exported_count)
}

pub fn export_beamng_zip(ir_root: &Path, out_zip: &Path, mod_name: &str) -> Result<BeamNgSummary> {
    let world = load_stitched_world(ir_root)?;
    let rasters = world.rasters;
    let vectors = world.vectors;
    let world_w = world.world_width_m.max(1.0);
    let world_d = world.world_depth_m.max(1.0);
    // Pad rectangular worlds to square without distorting aspect ratio so terrain, roads & forest align 1:1
    let world_size = world_w.max(world_d);
    let half_size = world_size * 0.5;
    let half_w = world_w * 0.5;
    let half_d = world_d * 0.5;
    const TER_SIZE: u32 = 512;
    // Align terrain vertices 1:1 with roads/spawns (no 7.8m drift).
    let square_size = world_size / f64::from(TER_SIZE - 1);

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
    let max_height = if max_e.is_finite() {
        (max_e - min_e).max(1.0)
    } else {
        512.0
    };
    if let Some(parent) = out_zip.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let ter_bytes = encode_beamng_ter_v9(
        &rasters, TER_SIZE, world_w, world_d, world_size, min_e, max_height,
    );
    let attr = build_attribution_txt(ir_root)?;

    let size_sq = world_size.round() as u32;
    let info_json = serde_json::json!({
        "title": format!("WorldForge: {mod_name}"),
        "description": "Real-world terrain, OSM roads, buildings, and forest generated by WorldForge Studio",
        "size": [size_sq, size_sq],
        "authors": "WorldForge",
        "defaultSpawnPointName": "spawn_start"
    });

    let mut items = String::new();
    // Root SimGroup required by BeamNG.drive
    items.push_str(
        &serde_json::json!({
            "name": "MissionGroup",
            "class": "SimGroup",
            "persistentId": "wf-mission-group"
        })
        .to_string(),
    );
    items.push('\n');
    items.push_str(
        &serde_json::json!({
            "name": "theLevelInfo",
            "class": "LevelInfo",
            "persistentId": "wf-level-info",
            "__parent": "MissionGroup",
            "globalEnviromentMap": "BNG_Sky_02_cubemap",
            "nearClip": 0.1
        })
        .to_string(),
    );
    items.push('\n');
    items.push_str(
        &serde_json::json!({
            "name": "theSky",
            "class": "ScatterSky",
            "persistentId": "wf-scatter-sky",
            "__parent": "MissionGroup",
            "azimuth": 135.0,
            "elevation": 45.0,
            "skyBrightness": 40.0,
            "colorizeAmount": 0.2,
            "castShadows": true
        })
        .to_string(),
    );
    items.push('\n');
    items.push_str(
        &serde_json::json!({
            "name": "theSun",
            "class": "Sun",
            "persistentId": "wf-sun",
            "__parent": "MissionGroup",
            "azimuth": 135.0,
            "elevation": 45.0,
            "color": [1.0, 0.96, 0.88, 1.0],
            "ambient": [0.35, 0.40, 0.48, 1.0],
            "castShadows": true
        })
        .to_string(),
    );
    items.push('\n');
    items.push_str(
        &serde_json::json!({
            "name": "theTerrain",
            "class": "TerrainBlock",
            "persistentId": "wf-terrain",
            "__parent": "MissionGroup",
            "position": [-half_size, -half_size, 0.0],
            "squareSize": square_size,
            "maxHeight": max_height,
            "terrainFile": format!("/levels/{mod_name}/{mod_name}.ter")
        })
        .to_string(),
    );
    items.push('\n');
    items.push_str(
        &serde_json::json!({
            "name": "theForest",
            "class": "Forest",
            "persistentId": "wf-forest",
            "__parent": "MissionGroup",
            "dataFile": format!("/levels/{mod_name}/forest/pine_tree.forest4.json")
        })
        .to_string(),
    );
    items.push('\n');

    if !vectors.water.is_empty() {
        let water_z = vectors
            .water
            .first()
            .and_then(|w| w.points_xy.first())
            .map(|pt| {
                let u = (pt[0] / world_w).clamp(0.0, 1.0);
                let v = (pt[1] / world_d).clamp(0.0, 1.0);
                (sample_bilinear(&rasters, u, v) - min_e).max(0.0) + 0.1
            })
            .unwrap_or(0.5);
        items.push_str(
            &serde_json::json!({
                "name": "theWater",
                "class": "WaterPlane",
                "persistentId": "wf-water-plane",
                "__parent": "MissionGroup",
                "position": [0.0, 0.0, water_z],
                "gridSize": 101,
                "gridElementSize": 20.0,
                "fullReflect": true
            })
            .to_string(),
        );
        items.push('\n');
    }

    let (buildings_dae, building_count) = build_buildings_collada_dae(
        &vectors.buildings,
        &rasters,
        world_w,
        world_d,
        half_w,
        half_d,
        min_e,
    );
    if building_count > 0 {
        items.push_str(
            &serde_json::json!({
                "name": "wf_buildings",
                "class": "TSStatic",
                "persistentId": "wf-buildings",
                "__parent": "MissionGroup",
                "shapeName": format!("/levels/{mod_name}/art/shapes/buildings.dae"),
                "position": [0.0, 0.0, 0.0],
                "collisionType": "Visible Mesh Final"
            })
            .to_string(),
        );
        items.push('\n');
    }

    let spawn_pt = vectors
        .roads
        .first()
        .and_then(|r| r.points_xyz.first())
        .copied()
        .unwrap_or([half_w, f64::from(min_e) + 10.0, half_d]);
    items.push_str(
        &serde_json::json!({
            "name": "spawn_start",
            "class": "SpawnSphere",
            "persistentId": "wf-spawn",
            "__parent": "MissionGroup",
            "position": [spawn_pt[0] - half_w, half_d - spawn_pt[2], spawn_pt[1] - f64::from(min_e) + 2.0]
        })
        .to_string(),
    );
    items.push('\n');

    let mut road_count = 0usize;
    for road in vectors.roads.iter().take(1000) {
        if road.points_xyz.len() < 2 {
            continue;
        }
        let nodes: Vec<[f64; 4]> = road
            .points_xyz
            .iter()
            .map(|p| {
                [
                    p[0] - half_w,
                    half_d - p[2],
                    p[1] - f64::from(min_e) + 0.25,
                    f64::from(road.width_m.max(4.0)),
                ]
            })
            .collect();
        items.push_str(
            &serde_json::json!({
                "name": format!("road_{}", road.id),
                "class": "DecalRoad",
                "persistentId": format!("wf-road-{}", road.id),
                "__parent": "MissionGroup",
                "material": "road_asphalt_2lane",
                "nodes": nodes
            })
            .to_string(),
        );
        items.push('\n');
        road_count += 1;
    }

    let materials_json = serde_json::json!({
        "Grass": {
            "name": "Grass",
            "class": "TerrainMaterial",
            "persistentId": "wf-mat-grass",
            "internalName": "Grass",
            "version": 1.5,
            "diffuseColor": [0.35, 0.52, 0.24, 1.0],
            "baseColorBaseTex": "/levels/east_coast_usa/art/terrains/t_grass_b.color.png",
            "roughnessFactor": 0.90
        },
        "Asphalt": {
            "name": "Asphalt",
            "class": "TerrainMaterial",
            "persistentId": "wf-mat-asphalt",
            "internalName": "Asphalt",
            "version": 1.5,
            "diffuseColor": [0.22, 0.23, 0.25, 1.0],
            "baseColorBaseTex": "/levels/east_coast_usa/art/terrains/t_asphalt_b.color.png",
            "roughnessFactor": 0.82
        },
        "Rock": {
            "name": "Rock",
            "class": "TerrainMaterial",
            "persistentId": "wf-mat-rock",
            "internalName": "Rock",
            "version": 1.5,
            "diffuseColor": [0.46, 0.44, 0.41, 1.0],
            "baseColorBaseTex": "/levels/east_coast_usa/art/terrains/t_rock_b.color.png",
            "roughnessFactor": 0.95
        },
        "Forest": {
            "name": "Forest",
            "class": "TerrainMaterial",
            "persistentId": "wf-mat-forest",
            "internalName": "Forest",
            "version": 1.5,
            "diffuseColor": [0.20, 0.34, 0.17, 1.0],
            "baseColorBaseTex": "/levels/east_coast_usa/art/terrains/t_forest_b.color.png",
            "roughnessFactor": 0.94
        },
        "road_asphalt_2lane": {
            "name": "road_asphalt_2lane",
            "mapTo": "road_asphalt_2lane",
            "class": "Material",
            "persistentId": "wf-road-asphalt-2lane",
            "version": 1.5,
            "Stages": [
                {
                    "diffuseColor": [0.20, 0.21, 0.23, 1.0],
                    "roughnessFactor": 0.85
                }
            ]
        }
    });

    // Valid BeamNG forest/ NDJSON items referencing base east_coast_usa spruce shape
    let managed_item_data = serde_json::json!({
        "pine_tree": {
            "name": "pine_tree",
            "internalName": "pine_tree",
            "class": "TSForestItemData",
            "persistentId": "wf-forest-pine",
            "shapeFile": "/levels/east_coast_usa/art/shapes/trees/trees_spruce/spruce_01.dae"
        }
    });

    // Collect all forest cells and stride deterministically across the ENTIRE map
    let rw = rasters.width as usize;
    let rh = rasters.height as usize;
    let mut forest_cells: Vec<(usize, usize)> = Vec::new();
    for row in 0..rh {
        for col in 0..rw {
            if rasters.landcover.get(row * rw + col).copied() == Some(2) {
                forest_cells.push((row, col));
            }
        }
    }
    const MAX_TREES: usize = 600;
    let mut forest_ndjson = String::new();
    let mut forest_count = 0usize;
    if !forest_cells.is_empty() {
        let count_to_take = forest_cells.len().min(MAX_TREES);
        for i in 0..count_to_take {
            // Deterministic golden-ratio-like index permutation spreads trees uniformly over all rows/cols
            let idx = if forest_cells.len() <= MAX_TREES {
                i
            } else {
                ((i as u64).wrapping_mul(forest_cells.len() as u64) / (count_to_take as u64))
                    as usize
            };
            let (row, col) = forest_cells[idx.min(forest_cells.len() - 1)];
            let u_base = col as f64 / (rw.saturating_sub(1).max(1) as f64);
            let v_base = row as f64 / (rh.saturating_sub(1).max(1) as f64);
            // Small deterministic jitter inside cell so trees don't look gridded
            let hash = (row.wrapping_mul(73856093) ^ col.wrapping_mul(19349663)) as f64;
            let jx = ((hash % 97.0) / 97.0 - 0.5) / (rw.max(1) as f64);
            let jz = (((hash / 97.0) % 89.0) / 89.0 - 0.5) / (rh.max(1) as f64);
            let u = (u_base + jx).clamp(0.0, 1.0);
            let v = (v_base + jz).clamp(0.0, 1.0);
            let wx = u * world_w - half_w;
            let wy_north = half_d - v * world_d;
            let wz_up = (sample_bilinear(&rasters, u, v) - min_e).max(0.0);
            let angle = (((row * 31 + col * 17) % 360) as f64).to_radians();
            let (s, c) = angle.sin_cos();
            forest_ndjson.push_str(
                &serde_json::json!({
                    "type": "pine_tree",
                    "pos": [wx, wy_north, wz_up],
                    "rotationMatrix": [c, -s, 0.0, s, c, 0.0, 0.0, 0.0, 1.0],
                    "scale": 0.9 + ((row + col) % 4) as f32 * 0.1
                })
                .to_string(),
            );
            forest_ndjson.push('\n');
            forest_count += 1;
        }
    }

    let file = std::fs::File::create(out_zip)?;
    let mut zip = ZipWriter::new(file);
    write_zip_entry(
        &mut zip,
        &format!("levels/{mod_name}/info.json"),
        serde_json::to_string_pretty(&info_json)?.as_bytes(),
    )?;
    write_zip_entry(
        &mut zip,
        &format!("levels/{mod_name}/{mod_name}.ter"),
        &ter_bytes,
    )?;
    write_zip_entry(
        &mut zip,
        &format!("levels/{mod_name}/main/items.level.json"),
        items.as_bytes(),
    )?;
    write_zip_entry(
        &mut zip,
        &format!("levels/{mod_name}/art/terrains/main.materials.json"),
        serde_json::to_string_pretty(&materials_json)?.as_bytes(),
    )?;
    write_zip_entry(
        &mut zip,
        &format!("levels/{mod_name}/art/forest/managedItemData.json"),
        serde_json::to_string_pretty(&managed_item_data)?.as_bytes(),
    )?;
    write_zip_entry(
        &mut zip,
        &format!("levels/{mod_name}/forest/pine_tree.forest4.json"),
        forest_ndjson.as_bytes(),
    )?;
    if building_count > 0 {
        write_zip_entry(
            &mut zip,
            &format!("levels/{mod_name}/art/shapes/buildings.dae"),
            &buildings_dae,
        )?;
    }
    write_zip_entry(&mut zip, "ATTRIBUTION.txt", attr.as_bytes())?;
    zip.finish()?;

    Ok(BeamNgSummary {
        zip_path: out_zip.to_string_lossy().to_string(),
        road_count,
        building_count,
        forest_count,
        heightmap_size: TER_SIZE,
    })
}
