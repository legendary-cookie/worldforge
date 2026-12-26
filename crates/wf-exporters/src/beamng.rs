use crate::{build_attribution_txt, load_stitched_world, sample_bilinear, write_zip_entry};
use anyhow::Result;
use serde::Serialize;
use std::io::Cursor;
use std::path::Path;
use wf_ir::schema::{BuildingFeature, RoadFeature};
use zip::ZipWriter;

#[derive(Debug, Serialize)]
pub struct BeamNgSummary {
    pub zip_path: String,
    pub road_count: usize,
    pub bridge_count: usize,
    pub building_count: usize,
    pub forest_count: usize,
    pub heightmap_size: u32,
}

#[inline]
fn hash2d(x: u32, y: u32, seed: u32) -> u32 {
    let mut h = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263) ^ seed;
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^ (h >> 16)
}

fn encode_rgba_png(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    {
        let mut enc = png::Encoder::new(Cursor::new(&mut buf), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header()?;
        writer.write_image_data(rgba)?;
    }
    Ok(buf)
}

fn make_road_texture_png(kind: &str) -> Result<Vec<u8>> {
    const S: u32 = 128;
    let mut rgba = vec![0u8; (S * S * 4) as usize];
    for y in 0..S {
        for x in 0..S {
            let u = x as f32 / S as f32;
            let v = y as f32 / S as f32;
            let grain = ((hash2d(x, y, 71) & 0x1F) as i32) - 16;
            let base = match kind {
                "motorway" => (42 + grain / 2).clamp(24, 66) as u8,
                "local" => (62 + grain / 2).clamp(40, 86) as u8,
                _ => (48 + grain / 2).clamp(28, 74) as u8,
            };
            let mut r = base;
            let mut g = base.saturating_add(2);
            let mut b = base.saturating_add(4);

            match kind {
                "motorway" => {
                    // Continuous white shoulders, twin dashed lane dividers, double yellow median
                    let edge = (0.04..=0.065).contains(&u) || (0.935..=0.96).contains(&u);
                    let lane = ((0.255..=0.275).contains(&u) || (0.725..=0.745).contains(&u))
                        && (v * 2.0).fract() < 0.45;
                    let median = (0.478..=0.494).contains(&u) || (0.506..=0.522).contains(&u);
                    if median {
                        r = 232;
                        g = 194;
                        b = 42;
                    } else if edge || lane {
                        r = 238;
                        g = 238;
                        b = 234;
                    }
                }
                "local" => {
                    // Subtle curb gutters at edges, weathered street asphalt
                    if !(0.06..=0.94).contains(&u) {
                        r = r.saturating_add(34);
                        g = g.saturating_add(34);
                        b = b.saturating_add(32);
                    }
                }
                _ => {
                    let edge = (0.05..=0.075).contains(&u) || (0.925..=0.95).contains(&u);
                    let center = (0.485..=0.515).contains(&u) && (v * 2.0).fract() < 0.50;
                    if edge || center {
                        r = 236;
                        g = 236;
                        b = 230;
                    }
                }
            }
            let i = ((y * S + x) * 4) as usize;
            rgba[i] = r;
            rgba[i + 1] = g;
            rgba[i + 2] = b;
            rgba[i + 3] = 255;
        }
    }
    encode_rgba_png(S, S, &rgba)
}

fn make_building_facade_png() -> Result<Vec<u8>> {
    const S: u32 = 128;
    let mut rgba = vec![0u8; (S * S * 4) as usize];
    for y in 0..S {
        for x in 0..S {
            let grain = ((hash2d(x, y, 211) & 0x1F) as i32) - 16;
            let cx = x % 32;
            let cy = y % 32;
            let mut r = (204 + grain / 2).clamp(170, 232) as u8;
            let mut g = (190 + grain / 2).clamp(158, 220) as u8;
            let mut b = (172 + grain / 2).clamp(142, 204) as u8;
            if cy <= 2 {
                r = r.saturating_sub(26);
                g = g.saturating_sub(26);
                b = b.saturating_sub(24);
            } else if (6..26).contains(&cx) && (7..24).contains(&cy) {
                if cx == 6 || cx == 25 || cy == 7 || cy == 23 || cx == 16 {
                    r = 108;
                    g = 112;
                    b = 118;
                } else {
                    r = 62;
                    g = 86;
                    b = 114;
                }
            }
            let i = ((y * S + x) * 4) as usize;
            rgba[i] = r;
            rgba[i + 1] = g;
            rgba[i + 2] = b;
            rgba[i + 3] = 255;
        }
    }
    encode_rgba_png(S, S, &rgba)
}

fn make_building_roof_png() -> Result<Vec<u8>> {
    const S: u32 = 64;
    let mut rgba = vec![0u8; (S * S * 4) as usize];
    for y in 0..S {
        for x in 0..S {
            let row = y / 8;
            let col = (x + (row % 2) * 4) / 8;
            let tv = ((hash2d(col, row, 313) & 0x1F) as i32) - 16;
            let seam = if y % 8 == 0 { -22 } else { 0 };
            let i = ((y * S + x) * 4) as usize;
            rgba[i] = (144 + tv + seam).clamp(84, 182) as u8;
            rgba[i + 1] = (92 + tv / 2 + seam).clamp(54, 130) as u8;
            rgba[i + 2] = (78 + tv / 2 + seam).clamp(48, 110) as u8;
            rgba[i + 3] = 255;
        }
    }
    encode_rgba_png(S, S, &rgba)
}

fn make_terrain_swatch_png(rgb: [i32; 3], seed: u32) -> Result<Vec<u8>> {
    const S: u32 = 64;
    let mut rgba = vec![0u8; (S * S * 4) as usize];
    for y in 0..S {
        for x in 0..S {
            let n = ((hash2d(x, y, seed) & 0x1F) as i32) - 16;
            let i = ((y * S + x) * 4) as usize;
            rgba[i] = (rgb[0] + n).clamp(16, 245) as u8;
            rgba[i + 1] = (rgb[1] + n).clamp(16, 245) as u8;
            rgba[i + 2] = (rgb[2] + n).clamp(16, 245) as u8;
            rgba[i + 3] = 255;
        }
    }
    encode_rgba_png(S, S, &rgba)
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

/// Builds a valid Collada 1.4.1 `.dae` mesh containing extruded buildings in BeamNG Z-up coordinates
/// with UV coordinates and separate wall facade (`wf_building_walls`) vs roof shingle (`wf_building_roof`) materials.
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
    let mut uvs: Vec<f32> = Vec::new();
    let mut wall_indices: Vec<usize> = Vec::new();
    let mut roof_indices: Vec<usize> = Vec::new();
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
        let h = b.height_m.max(3.0);
        let min_h = b.min_height_m.clamp(0.0, (h - 1.5).max(0.0));
        let base_z = ground_z + min_h;
        let roof_z = ground_z + h;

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

        // Walls (outward-facing CCW quads with architectural facade UVs)
        let v_top = (roof_z - base_z).max(1.5) / 12.0;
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
            let u1 = len / 12.0;

            let vbase = positions.len() / 3;
            positions.extend_from_slice(&[
                x0, y0, base_z, x1, y1, base_z, x1, y1, roof_z, x0, y0, roof_z,
            ]);
            let tbase = uvs.len() / 2;
            uvs.extend_from_slice(&[0.0, 0.0, u1, 0.0, u1, v_top, 0.0, v_top]);
            let ni = normal_count;
            normals.extend_from_slice(&[nx, ny, 0.0]);
            normal_count += 1;
            wall_indices.extend_from_slice(&[
                vbase,
                ni,
                tbase,
                vbase + 1,
                ni,
                tbase + 1,
                vbase + 2,
                ni,
                tbase + 2,
                vbase,
                ni,
                tbase,
                vbase + 2,
                ni,
                tbase + 2,
                vbase + 3,
                ni,
                tbase + 3,
            ]);
        }

        // Pitched/domed roof ONLY on strictly convex footprints (with true per-face sloped normals!), or Earcut flat roof cap
        let rs_l = b.roof_shape.to_ascii_lowercase();
        let is_peaked = matches!(
            rs_l.as_str(),
            "gabled" | "gable" | "hipped" | "pyramidal" | "dome" | "onion"
        );
        let is_convex = {
            let mut sign = 0.0f64;
            let mut ok = n >= 3;
            for i in 0..n {
                let a = ring[i];
                let bb = ring[(i + 1) % n];
                let c = ring[(i + 2) % n];
                let cross = (bb[0] - a[0]) * (c[1] - bb[1]) - (bb[1] - a[1]) * (c[0] - bb[0]);
                if cross.abs() > 1e-6 {
                    if sign == 0.0 {
                        sign = cross;
                    } else if sign * cross < 0.0 {
                        ok = false;
                        break;
                    }
                }
            }
            ok && sign != 0.0
        };
        if is_peaked && n <= 12 && is_convex {
            let bx = (cx - half_w) as f32;
            let by = (half_d - cz) as f32;
            let max_r = ring
                .iter()
                .map(|p| (p[0] as f32 - bx).hypot(p[1] as f32 - by))
                .fold(0.0f32, f32::max);
            let peak_z = roof_z + (max_r * 0.36).clamp(1.5, 9.0);
            for i in 0..n {
                let p0 = ring[i];
                let p1 = ring[(i + 1) % n];
                let a = [p0[0] as f32, p0[1] as f32, roof_z];
                let bb = [p1[0] as f32, p1[1] as f32, roof_z];
                let c = [bx, by, peak_z];
                let ux = bb[0] - a[0];
                let uy = bb[1] - a[1];
                let uz = bb[2] - a[2];
                let vx = c[0] - a[0];
                let vy = c[1] - a[1];
                let vz = c[2] - a[2];
                let mut nx = uy * vz - uz * vy;
                let mut ny = uz * vx - ux * vz;
                let mut nz = ux * vy - uy * vx;
                let nlen = (nx * nx + ny * ny + nz * nz).sqrt();
                if nlen > 1e-6 {
                    nx /= nlen;
                    ny /= nlen;
                    nz /= nlen;
                } else {
                    nx = 0.0;
                    ny = 0.0;
                    nz = 1.0;
                }
                let rni = normal_count;
                normals.extend_from_slice(&[nx, ny, nz]);
                normal_count += 1;
                let vb = positions.len() / 3;
                let tb = uvs.len() / 2;
                positions
                    .extend_from_slice(&[a[0], a[1], a[2], bb[0], bb[1], bb[2], c[0], c[1], c[2]]);
                uvs.extend_from_slice(&[0.0, 0.0, 1.0, 0.0, 0.5, 1.0]);
                roof_indices.extend_from_slice(&[
                    vb,
                    rni,
                    tb,
                    vb + 1,
                    rni,
                    tb + 1,
                    vb + 2,
                    rni,
                    tb + 2,
                ]);
            }
        } else {
            let rbase = positions.len() / 3;
            let rtbase = uvs.len() / 2;
            let rni = normal_count;
            normals.extend_from_slice(&[0.0, 0.0, 1.0]);
            normal_count += 1;
            let mut flat = Vec::with_capacity(n * 2);
            for pt in &ring {
                positions.extend_from_slice(&[pt[0] as f32, pt[1] as f32, roof_z]);
                uvs.extend_from_slice(&[(pt[0] / 8.0) as f32, (pt[1] / 8.0) as f32]);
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
                roof_indices.extend_from_slice(&[
                    rbase + a,
                    rni,
                    rtbase + a,
                    rbase + b_idx,
                    rni,
                    rtbase + b_idx,
                    rbase + c,
                    rni,
                    rtbase + c,
                ]);
            }
        }
        exported_count += 1;
    }

    let pos_count = positions.len();
    let norm_floats = normals.len();
    let uv_floats = uvs.len();
    let vert_count = pos_count / 3;
    let uv_count = uv_floats / 2;
    let wall_tri_count = wall_indices.len() / 9;
    let roof_tri_count = roof_indices.len() / 9;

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
    let uv_str = uvs
        .iter()
        .map(|v| format!("{v:.3}"))
        .collect::<Vec<_>>()
        .join(" ");
    let wall_idx_str = wall_indices
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    let roof_idx_str = roof_indices
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(" ");

    let dae = format!(
        r##"<?xml version="1.0" encoding="utf-8"?>
<COLLADA xmlns="http://www.collada.org/2005/11/COLLADASchema" version="1.4.1">
  <asset>
    <contributor><authoring_tool>WorldForge 0.11.0</authoring_tool></contributor>
    <created>2026-01-01T00:00:00Z</created>
    <modified>2026-01-01T00:00:00Z</modified>
    <unit name="meter" meter="1"/>
    <up_axis>Z_UP</up_axis>
  </asset>
  <library_materials>
    <material id="wf_building_walls" name="wf_building_walls">
      <instance_effect url="#wf_building_walls_fx"/>
    </material>
    <material id="wf_building_roof" name="wf_building_roof">
      <instance_effect url="#wf_building_roof_fx"/>
    </material>
  </library_materials>
  <library_effects>
    <effect id="wf_building_walls_fx">
      <profile_COMMON>
        <technique sid="common">
          <lambert><diffuse><color>0.80 0.75 0.68 1.0</color></diffuse></lambert>
        </technique>
      </profile_COMMON>
    </effect>
    <effect id="wf_building_roof_fx">
      <profile_COMMON>
        <technique sid="common">
          <lambert><diffuse><color>0.55 0.36 0.30 1.0</color></diffuse></lambert>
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
        <source id="buildings_uv">
          <float_array id="buildings_uv_arr" count="{uv_floats}">{uv_str}</float_array>
          <technique_common>
            <accessor source="#buildings_uv_arr" count="{uv_count}" stride="2">
              <param name="S" type="float"/><param name="T" type="float"/>
            </accessor>
          </technique_common>
        </source>
        <vertices id="buildings_verts">
          <input semantic="POSITION" source="#buildings_pos"/>
        </vertices>
        <triangles count="{wall_tri_count}" material="wf_building_walls">
          <input semantic="VERTEX" source="#buildings_verts" offset="0"/>
          <input semantic="NORMAL" source="#buildings_norm" offset="1"/>
          <input semantic="TEXCOORD" source="#buildings_uv" offset="2" set="0"/>
          <p>{wall_idx_str}</p>
        </triangles>
        <triangles count="{roof_tri_count}" material="wf_building_roof">
          <input semantic="VERTEX" source="#buildings_verts" offset="0"/>
          <input semantic="NORMAL" source="#buildings_norm" offset="1"/>
          <input semantic="TEXCOORD" source="#buildings_uv" offset="2" set="0"/>
          <p>{roof_idx_str}</p>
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
              <instance_material symbol="wf_building_walls" target="#wf_building_walls"/>
              <instance_material symbol="wf_building_roof" target="#wf_building_roof"/>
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

/// Builds a 3D Collada 1.4.1 `.dae` bridge deck + concrete safety parapet mesh for `z_layer > 0` roads.
fn build_bridges_collada_dae(
    roads: &[RoadFeature],
    rasters: &wf_ir::schema::TileRasters,
    world_w: f64,
    world_d: f64,
    half_w: f64,
    half_d: f64,
    min_e: f32,
) -> (Vec<u8>, usize) {
    let mut positions: Vec<f32> = Vec::new();
    let mut normals: Vec<f32> = Vec::new();
    let mut uvs: Vec<f32> = Vec::new();
    let mut deck_indices: Vec<usize> = Vec::new();
    let mut parapet_indices: Vec<usize> = Vec::new();
    let mut normal_count = 0usize;
    let mut bridge_count = 0usize;

    let mut push_quad = |p0: [f32; 3],
                         p1: [f32; 3],
                         p2: [f32; 3],
                         p3: [f32; 3],
                         nrm: [f32; 3],
                         uv_scale: (f32, f32),
                         target: &mut Vec<usize>| {
        let vb = positions.len() / 3;
        let tb = uvs.len() / 2;
        let ni = normal_count;
        positions.extend_from_slice(&[
            p0[0], p0[1], p0[2], p1[0], p1[1], p1[2], p2[0], p2[1], p2[2], p3[0], p3[1], p3[2],
        ]);
        normals.extend_from_slice(&nrm);
        normal_count += 1;
        uvs.extend_from_slice(&[
            0.0, 0.0, uv_scale.0, 0.0, uv_scale.0, uv_scale.1, 0.0, uv_scale.1,
        ]);
        target.extend_from_slice(&[
            vb,
            ni,
            tb,
            vb + 1,
            ni,
            tb + 1,
            vb + 2,
            ni,
            tb + 2,
            vb,
            ni,
            tb,
            vb + 2,
            ni,
            tb + 2,
            vb + 3,
            ni,
            tb + 3,
        ]);
    };

    for road in roads.iter().filter(|r| r.z_layer > 0).take(400) {
        if road.points_xyz.len() < 2 {
            continue;
        }
        let hw = (road.width_m.max(5.0) * 0.5) + 0.5;
        // Build cumulative distance profile so bridge endpoints smoothly ramp down to terrain level
        // (preventing vertical cliff drops at bridge approaches).
        let mut cum_dist = Vec::with_capacity(road.points_xyz.len());
        cum_dist.push(0.0f64);
        for win in road.points_xyz.windows(2) {
            let d = (win[1][0] - win[0][0]).hypot(win[1][2] - win[0][2]);
            cum_dist.push(cum_dist.last().copied().unwrap_or(0.0) + d);
        }
        let total_len = cum_dist.last().copied().unwrap_or(0.0).max(1.0);
        let ramp_len = (total_len * 0.25).clamp(4.0, 24.0);
        let sample_deck_z = |pt: [f64; 3], dist_along: f64| -> f32 {
            let u = (pt[0] / world_w).clamp(0.0, 1.0);
            let v = (pt[2] / world_d).clamp(0.0, 1.0);
            let ground_z = (sample_bilinear(rasters, u, v) - min_e).max(0.0) + 0.08;
            let raw_deck_z = (pt[1] as f32 - min_e).max(ground_z) + 0.35;
            let edge_d = dist_along.min((total_len - dist_along).max(0.0));
            let t = (edge_d / ramp_len).clamp(0.0, 1.0) as f32;
            let smooth_t = t * t * (3.0 - 2.0 * t);
            ground_z + (raw_deck_z - ground_z) * smooth_t
        };

        let mut added = false;
        for (seg_idx, win) in road.points_xyz.windows(2).enumerate() {
            let ax = (win[0][0] - half_w) as f32;
            let ay = (half_d - win[0][2]) as f32;
            let az = sample_deck_z(win[0], cum_dist[seg_idx]);
            let bx = (win[1][0] - half_w) as f32;
            let by = (half_d - win[1][2]) as f32;
            let bz = sample_deck_z(win[1], cum_dist[seg_idx + 1]);
            let dx = bx - ax;
            let dy = by - ay;
            let len = (dx * dx + dy * dy).sqrt();
            if len < 1.0 {
                continue;
            }
            let nx = -dy / len * hw;
            let ny = dx / len * hw;
            let deck_thick = 0.85f32;
            let wall_h = 1.05f32;

            // Top drivable asphalt deck (+Z)
            let a_l = [ax + nx, ay + ny, az];
            let a_r = [ax - nx, ay - ny, az];
            let b_r = [bx - nx, by - ny, bz];
            let b_l = [bx + nx, by + ny, bz];
            push_quad(
                a_l,
                a_r,
                b_r,
                b_l,
                [0.0, 0.0, 1.0],
                (1.0, len / 12.0),
                &mut deck_indices,
            );

            // Underside concrete slab (-Z)
            let a_lb = [a_l[0], a_l[1], az - deck_thick];
            let a_rb = [a_r[0], a_r[1], az - deck_thick];
            let b_rb = [b_r[0], b_r[1], bz - deck_thick];
            let b_lb = [b_l[0], b_l[1], bz - deck_thick];
            push_quad(
                a_rb,
                a_lb,
                b_lb,
                b_rb,
                [0.0, 0.0, -1.0],
                (1.0, len / 8.0),
                &mut parapet_indices,
            );

            // Left & right concrete safety parapets: emit both outward and inward faces with matching CCW normals
            let left_out = [-dy / len, dx / len, 0.0];
            let left_in = [dy / len, -dx / len, 0.0];
            let a_lt = [a_l[0], a_l[1], az + wall_h];
            let b_lt = [b_l[0], b_l[1], bz + wall_h];
            push_quad(
                b_lb,
                a_lb,
                a_lt,
                b_lt,
                left_out,
                (len / 6.0, 1.0),
                &mut parapet_indices,
            );
            push_quad(
                a_lb,
                b_lb,
                b_lt,
                a_lt,
                left_in,
                (len / 6.0, 1.0),
                &mut parapet_indices,
            );

            let right_out = [dy / len, -dx / len, 0.0];
            let right_in = [-dy / len, dx / len, 0.0];
            let a_rt = [a_r[0], a_r[1], az + wall_h];
            let b_rt = [b_r[0], b_r[1], bz + wall_h];
            push_quad(
                a_rb,
                b_rb,
                b_rt,
                a_rt,
                right_out,
                (len / 6.0, 1.0),
                &mut parapet_indices,
            );
            push_quad(
                b_rb,
                a_rb,
                a_rt,
                b_rt,
                right_in,
                (len / 6.0, 1.0),
                &mut parapet_indices,
            );
            // Iconic bridge suspension/arch twin 3D pylon towers + double-sided high crossbeam with exact outward normals!
            if seg_idx == 0 && (total_len >= 42.0 || !road.bridge_structure.is_empty()) {
                let tower_h = (total_len as f32 * 0.22).clamp(14.0, 32.0);
                let tw = 0.85f32;
                let fwd = [dx / len, dy / len, 0.0f32];
                let bwd = [-fwd[0], -fwd[1], 0.0f32];
                let dir_x = fwd[0] * tw;
                let dir_y = fwd[1] * tw;
                let lat_x = right_out[0] * tw;
                let lat_y = right_out[1] * tw;
                for (px, py, pz) in [(a_l[0], a_l[1], az), (a_r[0], a_r[1], az)] {
                    // 4 vertical outward-facing prism faces (right, forward, left, backward) in Z-up CCW order
                    let c0 = [px - dir_x + lat_x, py - dir_y + lat_y];
                    let c1 = [px + dir_x + lat_x, py + dir_y + lat_y];
                    let c2 = [px + dir_x - lat_x, py + dir_y - lat_y];
                    let c3 = [px - dir_x - lat_x, py - dir_y - lat_y];
                    let faces = [
                        (c0, c1, right_out),
                        (c1, c2, fwd),
                        (c2, c3, left_out),
                        (c3, c0, bwd),
                    ];
                    for (fa, fb, fnrm) in faces {
                        push_quad(
                            [fa[0], fa[1], pz],
                            [fb[0], fb[1], pz],
                            [fb[0], fb[1], pz + tower_h],
                            [fa[0], fa[1], pz + tower_h],
                            fnrm,
                            (1.0, tower_h / 6.0),
                            &mut parapet_indices,
                        );
                    }
                }
                // High crossbeam at >= 8.5m above deck (both forward and backward faces with matching winding & normals!)
                let cross_z = az + (tower_h * 0.72).max(8.5);
                push_quad(
                    [a_r[0], a_r[1], cross_z],
                    [a_l[0], a_l[1], cross_z],
                    [a_l[0], a_l[1], cross_z + 1.4],
                    [a_r[0], a_r[1], cross_z + 1.4],
                    fwd,
                    (hw / 4.0, 1.0),
                    &mut parapet_indices,
                );
                push_quad(
                    [a_l[0], a_l[1], cross_z],
                    [a_r[0], a_r[1], cross_z],
                    [a_r[0], a_r[1], cross_z + 1.4],
                    [a_l[0], a_l[1], cross_z + 1.4],
                    bwd,
                    (hw / 4.0, 1.0),
                    &mut parapet_indices,
                );
            }
            added = true;
        }
        if added {
            bridge_count += 1;
        }
    }

    if bridge_count == 0 {
        return (Vec::new(), 0);
    }

    let pos_count = positions.len();
    let norm_floats = normals.len();
    let uv_floats = uvs.len();
    let vert_count = pos_count / 3;
    let uv_count = uv_floats / 2;
    let deck_tri_count = deck_indices.len() / 9;
    let parapet_tri_count = parapet_indices.len() / 9;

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
    let uv_str = uvs
        .iter()
        .map(|v| format!("{v:.3}"))
        .collect::<Vec<_>>()
        .join(" ");
    let deck_idx_str = deck_indices
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    let para_idx_str = parapet_indices
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(" ");

    let dae = format!(
        r##"<?xml version="1.0" encoding="utf-8"?>
<COLLADA xmlns="http://www.collada.org/2005/11/COLLADASchema" version="1.4.1">
  <asset>
    <contributor><authoring_tool>WorldForge 0.11.0</authoring_tool></contributor>
    <created>2026-01-01T00:00:00Z</created>
    <modified>2026-01-01T00:00:00Z</modified>
    <unit name="meter" meter="1"/>
    <up_axis>Z_UP</up_axis>
  </asset>
  <library_materials>
    <material id="road_asphalt_2lane" name="road_asphalt_2lane"><instance_effect url="#bridge_deck_fx"/></material>
    <material id="wf_bridge_concrete" name="wf_bridge_concrete"><instance_effect url="#bridge_para_fx"/></material>
  </library_materials>
  <library_effects>
    <effect id="bridge_deck_fx"><profile_COMMON><technique sid="common"><lambert><diffuse><color>0.22 0.23 0.25 1.0</color></diffuse></lambert></technique></profile_COMMON></effect>
    <effect id="bridge_para_fx"><profile_COMMON><technique sid="common"><lambert><diffuse><color>0.68 0.68 0.66 1.0</color></diffuse></lambert></technique></profile_COMMON></effect>
  </library_effects>
  <library_geometries>
    <geometry id="bridges_mesh" name="bridges_mesh">
      <mesh>
        <source id="bridges_pos">
          <float_array id="bridges_pos_arr" count="{pos_count}">{pos_str}</float_array>
          <technique_common><accessor source="#bridges_pos_arr" count="{vert_count}" stride="3"><param name="X" type="float"/><param name="Y" type="float"/><param name="Z" type="float"/></accessor></technique_common>
        </source>
        <source id="bridges_norm">
          <float_array id="bridges_norm_arr" count="{norm_floats}">{norm_str}</float_array>
          <technique_common><accessor source="#bridges_norm_arr" count="{normal_count}" stride="3"><param name="X" type="float"/><param name="Y" type="float"/><param name="Z" type="float"/></accessor></technique_common>
        </source>
        <source id="bridges_uv">
          <float_array id="bridges_uv_arr" count="{uv_floats}">{uv_str}</float_array>
          <technique_common><accessor source="#bridges_uv_arr" count="{uv_count}" stride="2"><param name="S" type="float"/><param name="T" type="float"/></accessor></technique_common>
        </source>
        <vertices id="bridges_verts"><input semantic="POSITION" source="#bridges_pos"/></vertices>
        <triangles count="{deck_tri_count}" material="road_asphalt_2lane">
          <input semantic="VERTEX" source="#bridges_verts" offset="0"/>
          <input semantic="NORMAL" source="#bridges_norm" offset="1"/>
          <input semantic="TEXCOORD" source="#bridges_uv" offset="2" set="0"/>
          <p>{deck_idx_str}</p>
        </triangles>
        <triangles count="{parapet_tri_count}" material="wf_bridge_concrete">
          <input semantic="VERTEX" source="#bridges_verts" offset="0"/>
          <input semantic="NORMAL" source="#bridges_norm" offset="1"/>
          <input semantic="TEXCOORD" source="#bridges_uv" offset="2" set="0"/>
          <p>{para_idx_str}</p>
        </triangles>
      </mesh>
    </geometry>
  </library_geometries>
  <library_visual_scenes>
    <visual_scene id="Scene" name="Scene">
      <node id="bridges" name="bridges" type="NODE">
        <instance_geometry url="#bridges_mesh">
          <bind_material>
            <technique_common>
              <instance_material symbol="road_asphalt_2lane" target="#road_asphalt_2lane"/>
              <instance_material symbol="wf_bridge_concrete" target="#wf_bridge_concrete"/>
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
    (dae.into_bytes(), bridge_count)
}

fn road_material_and_priority(road: &RoadFeature) -> (&'static str, u32, f32) {
    match road.class.as_str() {
        "motorway" | "motorway_link" | "trunk" | "trunk_link" => ("road_motorway", 10, 16.0),
        "primary" | "primary_link" | "secondary" | "secondary_link" | "tertiary"
        | "tertiary_link" => ("road_asphalt_2lane", 8, 12.0),
        _ => ("road_urban_narrow", 6, 8.0),
    }
}

/// Computes a grounded, road-aligned spawn point & 3x3 Z-up rotation matrix on the flattest drivable road segment.
fn compute_road_aligned_spawn(
    roads: &[RoadFeature],
    rasters: &wf_ir::schema::TileRasters,
    world_w: f64,
    world_d: f64,
    half_w: f64,
    half_d: f64,
    min_e: f32,
) -> ([f64; 3], [f64; 9]) {
    let sample_ground_z = |wx: f64, wz: f64| -> f64 {
        let u = (wx / world_w).clamp(0.0, 1.0);
        let v = (wz / world_d).clamp(0.0, 1.0);
        f64::from((sample_bilinear(rasters, u, v) - min_e).max(0.0)) + 0.65
    };
    let mut best: Option<(f64, [f64; 3], f64)> = None;
    for road in roads
        .iter()
        .filter(|r| r.z_layer == 0 && r.points_xyz.len() >= 2)
    {
        for win in road.points_xyz.windows(2) {
            let a = win[0];
            let b = win[1];
            let dx = b[0] - a[0];
            let dz = b[2] - a[2];
            let len = dx.hypot(dz);
            if len < 8.0 {
                continue;
            }
            let slope = (b[1] - a[1]).abs() / len;
            let raw_x = (a[0] + b[0]) * 0.5;
            let raw_z = (a[2] + b[2]) * 0.5;
            let mx = raw_x - half_w;
            let my = half_d - raw_z;
            let mz = sample_ground_z(raw_x, raw_z);
            // Prefer low slope & central major roads
            let class_bonus = match road.class.as_str() {
                "primary" | "secondary" => -120.0,
                "motorway" | "trunk" => -60.0,
                _ => 0.0,
            };
            let score = slope * 2000.0 + mx.hypot(my) * 0.1 + class_bonus;
            // BeamNG forward is +Y; align vehicle forward along (dx, -dz)
            let bx = dx;
            let by = -dz;
            let yaw = (-bx).atan2(by);
            if best.as_ref().is_none_or(|b_cur| score < b_cur.0) {
                best = Some((score, [mx, my, mz], yaw));
            }
        }
    }
    let fallback_z = sample_ground_z(half_w, half_d);
    let (pos, yaw) = best
        .map(|(_, p, y)| (p, y))
        .unwrap_or(([0.0, 0.0, fallback_z], 0.0));
    let (s, c) = yaw.sin_cos();
    (pos, [c, -s, 0.0, s, c, 0.0, 0.0, 0.0, 1.0])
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
        "description": "Real-world terrain, multi-class PBR OSM roads, 3D bridges, textured buildings, and mixed forest generated by WorldForge Studio",
        "size": [size_sq, size_sq],
        "authors": "WorldForge",
        "defaultSpawnPointName": "spawn_start"
    });

    let mut items = String::new();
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

    let (bridges_dae, bridge_count) = build_bridges_collada_dae(
        &vectors.roads,
        &rasters,
        world_w,
        world_d,
        half_w,
        half_d,
        min_e,
    );
    if bridge_count > 0 {
        items.push_str(
            &serde_json::json!({
                "name": "wf_bridges",
                "class": "TSStatic",
                "persistentId": "wf-bridges",
                "__parent": "MissionGroup",
                "shapeName": format!("/levels/{mod_name}/art/shapes/bridges.dae"),
                "position": [0.0, 0.0, 0.0],
                "collisionType": "Visible Mesh Final"
            })
            .to_string(),
        );
        items.push('\n');
    }

    let (spawn_pos, spawn_rot) = compute_road_aligned_spawn(
        &vectors.roads,
        &rasters,
        world_w,
        world_d,
        half_w,
        half_d,
        min_e,
    );
    items.push_str(
        &serde_json::json!({
            "name": "spawn_start",
            "class": "SpawnSphere",
            "persistentId": "wf-spawn",
            "__parent": "MissionGroup",
            "position": spawn_pos,
            "rotationMatrix": spawn_rot,
            "radius": 2.0
        })
        .to_string(),
    );
    items.push('\n');

    let mut road_count = 0usize;
    for road in vectors.roads.iter().filter(|r| r.z_layer == 0).take(1200) {
        if road.points_xyz.len() < 2 {
            continue;
        }
        let (mat, prio, tex_len) = road_material_and_priority(road);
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
                "material": mat,
                "textureLength": tex_len,
                "renderPriority": prio,
                "drivability": 1.0,
                "nodes": nodes
            })
            .to_string(),
        );
        items.push('\n');
        road_count += 1;
    }

    let tex_root = format!("/levels/{mod_name}/art");
    let materials_json = serde_json::json!({
        "Grass": {
            "name": "Grass",
            "class": "TerrainMaterial",
            "persistentId": "wf-mat-grass",
            "internalName": "Grass",
            "version": 1.5,
            "diffuseColor": [0.35, 0.52, 0.24, 1.0],
            "baseColorBaseTex": format!("{tex_root}/terrains/wf_grass_d.png"),
            "roughnessFactor": 0.90
        },
        "Asphalt": {
            "name": "Asphalt",
            "class": "TerrainMaterial",
            "persistentId": "wf-mat-asphalt",
            "internalName": "Asphalt",
            "version": 1.5,
            "diffuseColor": [0.22, 0.23, 0.25, 1.0],
            "baseColorBaseTex": format!("{tex_root}/terrains/wf_asphalt_d.png"),
            "roughnessFactor": 0.82
        },
        "Rock": {
            "name": "Rock",
            "class": "TerrainMaterial",
            "persistentId": "wf-mat-rock",
            "internalName": "Rock",
            "version": 1.5,
            "diffuseColor": [0.46, 0.44, 0.41, 1.0],
            "baseColorBaseTex": format!("{tex_root}/terrains/wf_rock_d.png"),
            "roughnessFactor": 0.95
        },
        "Forest": {
            "name": "Forest",
            "class": "TerrainMaterial",
            "persistentId": "wf-mat-forest",
            "internalName": "Forest",
            "version": 1.5,
            "diffuseColor": [0.20, 0.34, 0.17, 1.0],
            "baseColorBaseTex": format!("{tex_root}/terrains/wf_forest_d.png"),
            "roughnessFactor": 0.94
        },
        "road_motorway": {
            "name": "road_motorway",
            "mapTo": "road_motorway",
            "class": "Material",
            "persistentId": "wf-road-motorway",
            "version": 1.5,
            "Stages": [{
                "baseColorMap": format!("{tex_root}/shapes/road_motorway_d.png"),
                "roughnessFactor": 0.78
            }]
        },
        "road_asphalt_2lane": {
            "name": "road_asphalt_2lane",
            "mapTo": "road_asphalt_2lane",
            "class": "Material",
            "persistentId": "wf-road-asphalt-2lane",
            "version": 1.5,
            "Stages": [{
                "baseColorMap": format!("{tex_root}/shapes/road_2lane_d.png"),
                "roughnessFactor": 0.82
            }]
        },
        "road_urban_narrow": {
            "name": "road_urban_narrow",
            "mapTo": "road_urban_narrow",
            "class": "Material",
            "persistentId": "wf-road-urban-narrow",
            "version": 1.5,
            "Stages": [{
                "baseColorMap": format!("{tex_root}/shapes/road_local_d.png"),
                "roughnessFactor": 0.86
            }]
        },
        "wf_building_walls": {
            "name": "wf_building_walls",
            "mapTo": "wf_building_walls",
            "class": "Material",
            "persistentId": "wf-building-walls",
            "version": 1.5,
            "Stages": [{
                "baseColorMap": format!("{tex_root}/shapes/building_facade_d.png"),
                "roughnessFactor": 0.70
            }]
        },
        "wf_building_roof": {
            "name": "wf_building_roof",
            "mapTo": "wf_building_roof",
            "class": "Material",
            "persistentId": "wf-building-roof",
            "version": 1.5,
            "Stages": [{
                "baseColorMap": format!("{tex_root}/shapes/building_roof_d.png"),
                "roughnessFactor": 0.78
            }]
        },
        "wf_bridge_concrete": {
            "name": "wf_bridge_concrete",
            "mapTo": "wf_bridge_concrete",
            "class": "Material",
            "persistentId": "wf-bridge-concrete",
            "version": 1.5,
            "Stages": [{
                "diffuseColor": [0.68, 0.68, 0.66, 1.0],
                "roughnessFactor": 0.88
            }]
        }
    });

    // Valid BeamNG forest/ NDJSON items referencing base east_coast_usa spruce & oak shapes
    let managed_item_data = serde_json::json!({
        "pine_tree": {
            "name": "pine_tree",
            "internalName": "pine_tree",
            "class": "TSForestItemData",
            "persistentId": "wf-forest-pine",
            "shapeFile": "/levels/east_coast_usa/art/shapes/trees/trees_spruce/spruce_01.dae"
        },
        "oak_tree": {
            "name": "oak_tree",
            "internalName": "oak_tree",
            "class": "TSForestItemData",
            "persistentId": "wf-forest-oak",
            "shapeFile": "/levels/east_coast_usa/art/shapes/trees/trees_oak/tree_oak_large_a.dae"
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
    const MAX_TREES: usize = 800;
    let mut forest_ndjson = String::new();
    let mut forest_count = 0usize;
    if !forest_cells.is_empty() {
        let count_to_take = forest_cells.len().min(MAX_TREES);
        for i in 0..count_to_take {
            let idx = if forest_cells.len() <= MAX_TREES {
                i
            } else {
                ((i as u64).wrapping_mul(forest_cells.len() as u64) / (count_to_take as u64))
                    as usize
            };
            let (row, col) = forest_cells[idx.min(forest_cells.len() - 1)];
            let u_base = col as f64 / (rw.saturating_sub(1).max(1) as f64);
            let v_base = row as f64 / (rh.saturating_sub(1).max(1) as f64);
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
            let species = if (row + col).is_multiple_of(3) {
                "oak_tree"
            } else {
                "pine_tree"
            };
            forest_ndjson.push_str(
                &serde_json::json!({
                    "type": species,
                    "pos": [wx, wy_north, wz_up],
                    "rotationMatrix": [c, -s, 0.0, s, c, 0.0, 0.0, 0.0, 1.0],
                    "scale": 0.85 + ((row + col) % 5) as f32 * 0.09
                })
                .to_string(),
            );
            forest_ndjson.push('\n');
            forest_count += 1;
        }
    }

    // Generate self-contained PBR PNG textures
    let grass_png = make_terrain_swatch_png([88, 132, 62], 13)?;
    let asphalt_png = make_terrain_swatch_png([56, 58, 64], 23)?;
    let rock_png = make_terrain_swatch_png([122, 118, 110], 37)?;
    let forest_png = make_terrain_swatch_png([54, 86, 44], 53)?;
    let road_mw_png = make_road_texture_png("motorway")?;
    let road_2l_png = make_road_texture_png("2lane")?;
    let road_loc_png = make_road_texture_png("local")?;
    let bld_wall_png = make_building_facade_png()?;
    let bld_roof_png = make_building_roof_png()?;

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
        &format!("levels/{mod_name}/art/terrains/wf_grass_d.png"),
        &grass_png,
    )?;
    write_zip_entry(
        &mut zip,
        &format!("levels/{mod_name}/art/terrains/wf_asphalt_d.png"),
        &asphalt_png,
    )?;
    write_zip_entry(
        &mut zip,
        &format!("levels/{mod_name}/art/terrains/wf_rock_d.png"),
        &rock_png,
    )?;
    write_zip_entry(
        &mut zip,
        &format!("levels/{mod_name}/art/terrains/wf_forest_d.png"),
        &forest_png,
    )?;
    write_zip_entry(
        &mut zip,
        &format!("levels/{mod_name}/art/shapes/road_motorway_d.png"),
        &road_mw_png,
    )?;
    write_zip_entry(
        &mut zip,
        &format!("levels/{mod_name}/art/shapes/road_2lane_d.png"),
        &road_2l_png,
    )?;
    write_zip_entry(
        &mut zip,
        &format!("levels/{mod_name}/art/shapes/road_local_d.png"),
        &road_loc_png,
    )?;
    write_zip_entry(
        &mut zip,
        &format!("levels/{mod_name}/art/shapes/building_facade_d.png"),
        &bld_wall_png,
    )?;
    write_zip_entry(
        &mut zip,
        &format!("levels/{mod_name}/art/shapes/building_roof_d.png"),
        &bld_roof_png,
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
    if bridge_count > 0 {
        write_zip_entry(
            &mut zip,
            &format!("levels/{mod_name}/art/shapes/bridges.dae"),
            &bridges_dae,
        )?;
    }
    write_zip_entry(&mut zip, "ATTRIBUTION.txt", attr.as_bytes())?;
    zip.finish()?;

    Ok(BeamNgSummary {
        zip_path: out_zip.to_string_lossy().to_string(),
        road_count,
        bridge_count,
        building_count,
        forest_count,
        heightmap_size: TER_SIZE,
    })
}
