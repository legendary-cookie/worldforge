use crate::{
    build_attribution_txt, encode_16bit_gray_png, load_stitched_world, sample_bilinear,
    write_zip_entry,
};
use anyhow::Result;
use serde::Serialize;
use std::fmt::Write as _;
use std::path::Path;
use wf_ir::schema::{BuildingFeature, RoadFeature, TileRasters};
use zip::ZipWriter;

#[derive(Debug, Serialize)]
pub struct Fs25Summary {
    pub zip_path: String,
    pub dem_size: u32,
    pub road_count: usize,
    pub building_count: usize,
    pub tree_mesh_count: usize,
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
    rasters: &TileRasters,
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

#[derive(Default)]
struct I3dMeshBuf {
    verts: Vec<([f32; 3], [f32; 3])>,
    tris: Vec<[usize; 3]>,
}

impl I3dMeshBuf {
    fn push_quad(&mut self, p0: [f32; 3], p1: [f32; 3], p2: [f32; 3], p3: [f32; 3], n: [f32; 3]) {
        let base = self.verts.len();
        self.verts.push((p0, n));
        self.verts.push((p1, n));
        self.verts.push((p2, n));
        self.verts.push((p3, n));
        self.tris.push([base, base + 1, base + 2]);
        self.tris.push([base, base + 2, base + 3]);
    }

    fn write_xml(&self, out: &mut String, name: &str, shape_id: u32) {
        if self.verts.is_empty() || self.tris.is_empty() {
            return;
        }
        let _ = writeln!(
            out,
            "    <IndexedTriangleSet name=\"{name}\" shapeId=\"{shape_id}\">"
        );
        let _ = writeln!(
            out,
            "      <Vertices count=\"{}\" normal=\"true\">",
            self.verts.len()
        );
        for (p, n) in &self.verts {
            let _ = writeln!(
                out,
                "        <v p=\"{:.2} {:.2} {:.2}\" n=\"{:.3} {:.3} {:.3}\"/>",
                p[0], p[1], p[2], n[0], n[1], n[2]
            );
        }
        out.push_str("      </Vertices>\n");
        let _ = writeln!(out, "      <Triangles count=\"{}\">", self.tris.len());
        for t in &self.tris {
            let _ = writeln!(out, "        <t vi=\"{} {} {}\"/>", t[0], t[1], t[2]);
        }
        out.push_str("      </Triangles>\n");
        let _ = writeln!(
            out,
            "      <Subsets count=\"1\"><Subset firstVertex=\"0\" numVertices=\"{}\" firstIndex=\"0\" numIndices=\"{}\"/></Subsets>",
            self.verts.len(),
            self.tris.len() * 3
        );
        out.push_str("    </IndexedTriangleSet>\n");
    }
}

struct BuildingI3dOutput {
    walls: I3dMeshBuf,
    roofs: I3dMeshBuf,
    anchors: Vec<(u64, f64, f32, f64)>,
}

#[allow(clippy::too_many_arguments)]
fn build_i3d_building_meshes(
    buildings: &[BuildingFeature],
    rasters: &TileRasters,
    world_w: f64,
    world_d: f64,
    terrain_span: f64,
    terrain_half: f64,
    min_e: f32,
) -> BuildingI3dOutput {
    let mut walls = I3dMeshBuf::default();
    let mut roofs = I3dMeshBuf::default();
    let mut anchors = Vec::new();
    let scale_x = terrain_span / world_w;
    let scale_z = terrain_span / world_d;

    for b in buildings.iter().take(400) {
        if b.footprint_xy.len() < 3 {
            continue;
        }
        let mut ring: Vec<[f64; 2]> = b
            .footprint_xy
            .iter()
            .map(|p| [p[0] * scale_x - terrain_half, p[1] * scale_z - terrain_half])
            .collect();
        if ring.len() >= 2 {
            let first = ring[0];
            let last = ring[ring.len() - 1];
            if (last[0] - first[0]).hypot(last[1] - first[1]) < 1e-4 {
                ring.pop();
            }
        }
        if ring.len() < 3 {
            continue;
        }
        // Normalize ring orientation to negative 2D signed area in (x, z) so CCW-from-+Y wall quads
        // `(p0_bot, p1_bot, p1_top, p0_top)` always face outward with normal `(-dz, 0, +dx)`.
        let mut area2 = 0.0f64;
        for i in 0..ring.len() {
            let a = ring[i];
            let c = ring[(i + 1) % ring.len()];
            area2 += a[0] * c[1] - c[0] * a[1];
        }
        if area2 > 0.0 {
            ring.reverse();
        }
        let cx_raw = b.footprint_xy.iter().map(|p| p[0]).sum::<f64>() / b.footprint_xy.len() as f64;
        let cz_raw = b.footprint_xy.iter().map(|p| p[1]).sum::<f64>() / b.footprint_xy.len() as f64;
        let u = (cx_raw / world_w).clamp(0.0, 1.0);
        let v = (cz_raw / world_d).clamp(0.0, 1.0);
        let gy = (sample_bilinear(rasters, u, v) - min_e).max(0.0);
        let h_m = b.height_m.max(3.5);
        let min_h = b.min_height_m.clamp(0.0, (h_m - 1.5).max(0.0));
        let by = gy + min_h;
        let ry = gy + h_m;
        let tx = cx_raw * scale_x - terrain_half;
        let tz = cz_raw * scale_z - terrain_half;
        anchors.push((b.id, tx, gy, tz));

        // Extrude 3D walls in GIANTS Y-up coordinates with outward normals matching quad winding
        let n = ring.len();
        for i in 0..n {
            let p0 = ring[i];
            let p1 = ring[(i + 1) % n];
            let dx = (p1[0] - p0[0]) as f32;
            let dz = (p1[1] - p0[1]) as f32;
            let len = dx.hypot(dz).max(1e-4);
            let nrm = [-dz / len, 0.0, dx / len];
            walls.push_quad(
                [p0[0] as f32, by, p0[1] as f32],
                [p1[0] as f32, by, p1[1] as f32],
                [p1[0] as f32, ry, p1[1] as f32],
                [p0[0] as f32, ry, p0[1] as f32],
                nrm,
            );
        }

        // Pitched pyramidal/domed roof ONLY on strictly convex footprints (with true sloped normals!), else Earcut flat cap
        let rs_l = b.roof_shape.to_ascii_lowercase();
        let peaked = matches!(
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
        if peaked && n <= 12 && is_convex {
            let r_max = ring
                .iter()
                .map(|p| (p[0] - tx).hypot(p[1] - tz) as f32)
                .fold(0.0f32, f32::max);
            let peak_y = ry + (r_max * 0.35).clamp(1.4, 8.5);
            let apex = [tx as f32, peak_y, tz as f32];
            for i in 0..n {
                let p0 = ring[i];
                let p1 = ring[(i + 1) % n];
                let a = [p0[0] as f32, ry, p0[1] as f32];
                let bb = [p1[0] as f32, ry, p1[1] as f32];
                let ux = bb[0] - a[0];
                let uy = bb[1] - a[1];
                let uz = bb[2] - a[2];
                let vx = apex[0] - a[0];
                let vy = apex[1] - a[1];
                let vz = apex[2] - a[2];
                let mut nx = uy * vz - uz * vy;
                let mut ny = uz * vx - ux * vz;
                let mut nz = ux * vy - uy * vx;
                let nlen = (nx * nx + ny * ny + nz * nz).sqrt();
                let nrm = if nlen > 1e-6 {
                    nx /= nlen;
                    ny /= nlen;
                    nz /= nlen;
                    if ny < 0.0 {
                        [-nx, -ny, -nz]
                    } else {
                        [nx, ny, nz]
                    }
                } else {
                    [0.0, 1.0, 0.0]
                };
                let rb = roofs.verts.len();
                roofs.verts.push((a, nrm));
                roofs.verts.push((bb, nrm));
                roofs.verts.push((apex, nrm));
                roofs.tris.push([rb, rb + 1, rb + 2]);
            }
        } else {
            let mut flat = Vec::with_capacity(n * 2);
            for pt in &ring {
                flat.push(pt[0]);
                flat.push(pt[1]);
            }
            if let Ok(tris) = earcutr::earcut(&flat, &[], 2) {
                let rbase = roofs.verts.len();
                for pt in &ring {
                    roofs
                        .verts
                        .push(([pt[0] as f32, ry, pt[1] as f32], [0.0, 1.0, 0.0]));
                }
                for tri in tris.as_chunks::<3>().0 {
                    roofs
                        .tris
                        .push([rbase + tri[0], rbase + tri[2], rbase + tri[1]]);
                }
            }
        }
    }
    BuildingI3dOutput {
        walls,
        roofs,
        anchors,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_i3d_road_mesh(
    roads: &[RoadFeature],
    rasters: &TileRasters,
    world_w: f64,
    world_d: f64,
    terrain_span: f64,
    terrain_half: f64,
    min_e: f32,
) -> I3dMeshBuf {
    let mut mesh = I3dMeshBuf::default();
    let scale_x = terrain_span / world_w;
    let scale_z = terrain_span / world_d;
    let width_scale = ((scale_x + scale_z) * 0.5) as f32;

    for road in roads.iter().take(600) {
        let hw = (road.width_m.max(4.5) * 0.5 * width_scale).clamp(2.0, 12.0);
        for win in road.points_xyz.windows(2) {
            let ax = (win[0][0] * scale_x - terrain_half) as f32;
            let az = (win[0][2] * scale_z - terrain_half) as f32;
            let bx = (win[1][0] * scale_x - terrain_half) as f32;
            let bz = (win[1][2] * scale_z - terrain_half) as f32;
            let dx = bx - ax;
            let dz = bz - az;
            let len = dx.hypot(dz);
            if len < 0.5 {
                continue;
            }
            let nx = -dz / len * hw;
            let nz = dx / len * hw;
            let ya = (sample_bilinear(
                rasters,
                (win[0][0] / world_w).clamp(0.0, 1.0),
                (win[0][2] / world_d).clamp(0.0, 1.0),
            ) - min_e)
                .max(0.0)
                + 0.12;
            let yb = (sample_bilinear(
                rasters,
                (win[1][0] / world_w).clamp(0.0, 1.0),
                (win[1][2] / world_d).clamp(0.0, 1.0),
            ) - min_e)
                .max(0.0)
                + 0.12;
            mesh.push_quad(
                [ax + nx, ya, az + nz],
                [bx + nx, yb, bz + nz],
                [bx - nx, yb, bz - nz],
                [ax - nx, ya, az - nz],
                [0.0, 1.0, 0.0],
            );
        }
    }
    mesh
}

fn build_i3d_forest_mesh(
    rasters: &TileRasters,
    terrain_span: f64,
    terrain_half: f64,
    min_e: f32,
) -> (I3dMeshBuf, usize) {
    let mut mesh = I3dMeshBuf::default();
    let rw = rasters.width.max(1) as usize;
    let rh = rasters.height.max(1) as usize;
    let mut cells = Vec::new();
    for r in 0..rh {
        for c in 0..rw {
            if rasters.landcover.get(r * rw + c).copied() == Some(2) {
                cells.push((r, c));
            }
        }
    }
    let mut tree_count = 0usize;
    let max_trees = 240usize;
    let take = cells.len().min(max_trees);
    for i in 0..take {
        let idx = if cells.len() <= max_trees {
            i
        } else {
            ((i as u64).wrapping_mul(cells.len() as u64) / (take as u64)) as usize
        };
        let (r, c) = cells[idx.min(cells.len() - 1)];
        let u = c as f64 / rw.saturating_sub(1).max(1) as f64;
        let v = r as f64 / rh.saturating_sub(1).max(1) as f64;
        let tx = (u * terrain_span - terrain_half) as f32;
        let tz = (v * terrain_span - terrain_half) as f32;
        let ty = (sample_bilinear(rasters, u, v) - min_e).max(0.0);
        let h = 11.0 + ((r + c) % 4) as f32 * 1.8;
        let rad = 3.2f32;
        let base_y = ty + 2.2;
        let tip = [tx, ty + h, tz];
        let c0 = [tx - rad, base_y, tz - rad];
        let c1 = [tx + rad, base_y, tz - rad];
        let c2 = [tx + rad, base_y, tz + rad];
        let c3 = [tx - rad, base_y, tz + rad];
        let vb = mesh.verts.len();
        mesh.verts.push((tip, [0.0, 1.0, 0.0]));
        mesh.verts.push((c0, [-0.7, 0.3, -0.7]));
        mesh.verts.push((c1, [0.7, 0.3, -0.7]));
        mesh.verts.push((c2, [0.7, 0.3, 0.7]));
        mesh.verts.push((c3, [-0.7, 0.3, 0.7]));
        mesh.tris.push([vb, vb + 2, vb + 1]);
        mesh.tris.push([vb, vb + 3, vb + 2]);
        mesh.tris.push([vb, vb + 4, vb + 3]);
        mesh.tris.push([vb, vb + 1, vb + 4]);
        tree_count += 1;
    }
    (mesh, tree_count)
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

    // Build real 3D IndexedTriangleSet meshes for buildings, roads, and forests
    let BuildingI3dOutput {
        walls: walls_mesh,
        roofs: roofs_mesh,
        anchors: bldg_anchors,
    } = build_i3d_building_meshes(
        &vectors.buildings,
        &rasters,
        world_w,
        world_d,
        terrain_span,
        terrain_half,
        min_e,
    );
    let roads_mesh = build_i3d_road_mesh(
        &vectors.roads,
        &rasters,
        world_w,
        world_d,
        terrain_span,
        terrain_half,
        min_e,
    );
    let (forest_mesh, tree_mesh_count) =
        build_i3d_forest_mesh(&rasters, terrain_span, terrain_half, min_e);
    let building_count = bldg_anchors.len();

    // Place starter farmyard off the road with separate buildable pads for farmhouse, career start, and tractor,
    // independently sampling and clamping each position to the exported terrain bounds.
    let sample_fs_y = |x: f64, z: f64| -> f32 {
        let u = ((x + terrain_half) / terrain_span).clamp(0.0, 1.0);
        let v = ((z + terrain_half) / terrain_span).clamp(0.0, 1.0);
        (sample_bilinear(&rasters, u, v) - min_e).max(0.0)
    };
    let clamp_pad = |v: f64| v.clamp(-terrain_half + 32.0, terrain_half - 32.0);
    let (road_x, road_z, perp_x, perp_z) = vectors
        .roads
        .iter()
        .find(|r| r.z_layer == 0 && r.points_xyz.len() >= 2)
        .or_else(|| vectors.roads.iter().find(|r| r.points_xyz.len() >= 2))
        .map(|r| {
            let a = r.points_xyz[0];
            let b = r.points_xyz[1];
            let ax = (a[0] / world_w).clamp(0.0, 1.0) * terrain_span - terrain_half;
            let az = (a[2] / world_d).clamp(0.0, 1.0) * terrain_span - terrain_half;
            let bx = (b[0] / world_w).clamp(0.0, 1.0) * terrain_span - terrain_half;
            let bz = (b[2] / world_d).clamp(0.0, 1.0) * terrain_span - terrain_half;
            let dx = bx - ax;
            let dz = bz - az;
            let len = dx.hypot(dz).max(1e-3);
            (ax, az, -dz / len, dx / len)
        })
        .unwrap_or((0.0, 0.0, 1.0, 0.0));

    // Farmhouse sits 28m off-road; player spawns on a clear yard pad 14m off-road facing it; tractor parks beside yard.
    let farm_x = clamp_pad(road_x + perp_x * 28.0);
    let farm_z = clamp_pad(road_z + perp_z * 28.0);
    let farm_y = sample_fs_y(farm_x, farm_z);

    let start_x = clamp_pad(road_x + perp_x * 14.0);
    let start_z = clamp_pad(road_z + perp_z * 14.0);
    let start_y = sample_fs_y(start_x, start_z) + 0.25;

    let tractor_x = clamp_pad(start_x - perp_z * 12.0);
    let tractor_z = clamp_pad(start_z + perp_x * 12.0);
    let tractor_y = sample_fs_y(tractor_x, tractor_z) + 0.35;

    let shop_x = clamp_pad(start_x + 48.0);
    let shop_z = clamp_pad(start_z + 24.0);
    let shop_y = sample_fs_y(shop_x, shop_z);
    let sell_x = clamp_pad(start_x - 64.0);
    let sell_z = clamp_pad(start_z - 32.0);
    let sell_y = sample_fs_y(sell_x, sell_z);

    let mod_desc = format!(
        r#"<?xml version="1.0" encoding="utf-8" standalone="no" ?>
<modDesc descVersion="95">
    <author>WorldForge</author>
    <version>0.11.0.0</version>
    <title>
        <en>WorldForge: {safe_name}</en>
    </title>
    <description>
        <en>Real-world terrain, 3D road meshes, farmlands, 3D buildings, forests, and starter farm generated by WorldForge Studio.</en>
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
    <Export program="WorldForge" version="0.10.0"/>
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
    <Material name="bldg_wall_mat" materialId="2" diffuseColor="0.78 0.74 0.68 1"/>
    <Material name="bldg_roof_mat" materialId="3" diffuseColor="0.54 0.30 0.24 1"/>
    <Material name="road_asphalt_mat" materialId="4" diffuseColor="0.20 0.21 0.23 1"/>
    <Material name="tree_foliage_mat" materialId="5" diffuseColor="0.18 0.36 0.16 1"/>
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
"#
    );
    walls_mesh.write_xml(&mut i3d, "wfBuildingsWalls", 2);
    roofs_mesh.write_xml(&mut i3d, "wfBuildingsRoofs", 3);
    roads_mesh.write_xml(&mut i3d, "wfRoadNetwork", 4);
    forest_mesh.write_xml(&mut i3d, "wfForestCanopy", 5);
    i3d.push_str("  </Shapes>\n  <Scene>\n");
    let _ = writeln!(
        i3d,
        "    <TerrainTransformGroup name=\"terrain\" nodeId=\"1\" terrainDataId=\"1\" materialIds=\"1\"/>"
    );
    let _ = writeln!(
        i3d,
        "    <Light name=\"sun\" nodeId=\"2\" type=\"directional\" color=\"1 0.98 0.92\" emitDiffuse=\"true\"/>"
    );
    let _ = writeln!(
        i3d,
        "    <Camera name=\"persp\" nodeId=\"3\" translation=\"{start_x:.2} {:.2} {:.2}\" rotation=\"-35 0 0\"/>",
        start_y + 120.0,
        start_z + 120.0
    );
    let _ = writeln!(
        i3d,
        "    <TransformGroup name=\"careerStartPoint\" nodeId=\"4\" translation=\"{start_x:.2} {start_y:.2} {start_z:.2}\" rotation=\"0 0 0\"/>"
    );
    if !walls_mesh.tris.is_empty() {
        let _ = writeln!(
            i3d,
            "    <Shape name=\"wfBuildingsWallsShape\" shapeId=\"2\" nodeId=\"5\" materialIds=\"2\" static=\"true\" castsShadows=\"true\" receiveShadows=\"true\"/>"
        );
    }
    if !roofs_mesh.tris.is_empty() {
        let _ = writeln!(
            i3d,
            "    <Shape name=\"wfBuildingsRoofsShape\" shapeId=\"3\" nodeId=\"6\" materialIds=\"3\" static=\"true\" castsShadows=\"true\" receiveShadows=\"true\"/>"
        );
    }
    if !roads_mesh.tris.is_empty() {
        let _ = writeln!(
            i3d,
            "    <Shape name=\"wfRoadNetworkShape\" shapeId=\"4\" nodeId=\"7\" materialIds=\"4\" static=\"true\" receiveShadows=\"true\"/>"
        );
    }
    if !forest_mesh.tris.is_empty() {
        let _ = writeln!(
            i3d,
            "    <Shape name=\"wfForestCanopyShape\" shapeId=\"5\" nodeId=\"8\" materialIds=\"5\" static=\"true\" castsShadows=\"true\" receiveShadows=\"true\"/>"
        );
    }
    let _ = writeln!(
        i3d,
        "    <TransformGroup name=\"vehicleShopPoint\" nodeId=\"9\" translation=\"{shop_x:.2} {shop_y:.2} {shop_z:.2}\"/>"
    );
    let _ = writeln!(
        i3d,
        "    <TransformGroup name=\"grainSellPoint\" nodeId=\"10\" translation=\"{sell_x:.2} {sell_y:.2} {sell_z:.2}\"/>"
    );

    for (node_id, (bid, tx, ty, tz)) in (20u32..).zip(bldg_anchors.iter()) {
        let _ = writeln!(
            i3d,
            "    <TransformGroup name=\"bldg_{bid}\" nodeId=\"{node_id}\" translation=\"{tx:.2} {ty:.2} {tz:.2}\"/>"
        );
    }
    i3d.push_str("  </Scene>\n</i3D>\n");

    let map_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8" standalone="no" ?>
<map width="{span}" height="{span}" imageFilename="maps/map_dem.png">
    <filename>maps/map.i3d</filename>
    <base>
        <filename>maps/map.i3d</filename>
    </base>
    <hotspots>
        <placeableHotspot type="SHOP" worldPosition="{shop_x:.1} {shop_z:.1}" teleportWorldPosition="{shop_x:.1} {shop_y:.1} {shop_z:.1}" text="Vehicle Dealer"/>
        <placeableHotspot type="UNLOADING" worldPosition="{sell_x:.1} {sell_z:.1}" teleportWorldPosition="{sell_x:.1} {sell_y:.1} {sell_z:.1}" text="Grain Elevator"/>
    </hotspots>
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
        <farmland id="3" priceScale="0.9" npcName="NPC_DEFAULT"/>
        <farmland id="4" priceScale="1.1" npcName="NPC_DEFAULT"/>
    </farmlands>
</map>
"#;
    let placeables_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8" standalone="no" ?>
<placeables>
    <placeable mapBoundId="wfStarterFarmhouse" filename="$data/placeables/mapUS/farmBuildings/farmHouse01/farmHouse01.xml" position="{farm_x:.2} {farm_y:.2} {farm_z:.2}" rotation="0 0 0" defaultFarmProperty="true" farmId="1"/>
    <placeable mapBoundId="wfVehicleShop" filename="$data/placeables/mapUS/sellingStationVehicles/sellingStationVehicles.xml" position="{shop_x:.2} {shop_y:.2} {shop_z:.2}" rotation="0 0 0" farmId="0"/>
    <placeable mapBoundId="wfGrainSellpoint" filename="$data/placeables/mapUS/sellingStationGeneric/sellingStationGeneric.xml" position="{sell_x:.2} {sell_y:.2} {sell_z:.2}" rotation="0 0 0" farmId="0"/>
</placeables>
"#
    );
    let vehicles_xml = format!(
        r#"<?xml version="1.0" encoding="utf-8" standalone="no" ?>
<vehicles>
    <vehicle filename="$data/vehicles/johnDeere/series6M/series6M.xml" isAbsolute="true" defaultFarmProperty="true" farmId="1">
        <component1 position="{tractor_x:.2} {tractor_y:.2} {tractor_z:.2}" rotation="0 0 0"/>
    </vehicle>
</vehicles>
"#
    );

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
                2 => {
                    forest_grid[idx] = 255;
                    info_farmland[idx] = 3;
                }
                3 => {
                    farmland_grid[idx] = 255;
                    info_farmland[idx] = 2;
                }
                _ => {
                    grass_grid[idx] = 255;
                    info_farmland[idx] = if row < WSIZE / 2 && col < WSIZE / 2 {
                        1
                    } else {
                        4
                    };
                }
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
    write_zip_entry(&mut zip, "maps/vehicles.xml", vehicles_xml.as_bytes())?;
    write_zip_entry(&mut zip, "maps/placeables.xml", placeables_xml.as_bytes())?;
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
        tree_mesh_count,
        units_per_pixel,
    })
}
