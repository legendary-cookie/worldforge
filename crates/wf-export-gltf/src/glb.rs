use crate::buildings::build_building_meshes;
use crate::roads::{build_rail_meshes, build_road_and_water_meshes, build_water_meshes};
use crate::terrain::build_terrain_mesh_with_colors;
use anyhow::Result;
use gltf_json as json;
use json::validation::Checked::Valid;
use std::fs;
use std::path::Path;
use wf_ir::io::{read_manifest, read_tile_rasters, read_tile_vectors};
use wf_sources::enrichers::render_attribution_txt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LodLevel {
    Lod0,
    Lod1,
}

#[derive(Debug, Clone, Copy)]
pub struct GlbExportOptions {
    pub lod: LodLevel,
}

struct LayerMesh {
    name: &'static str,
    positions: Vec<[f32; 3]>,
    colors: Vec<[f32; 4]>,
    indices: Vec<u32>,
    base_color: [f32; 4],
    roughness: f32,
}

fn compute_smooth_normals(positions: &[[f32; 3]], indices: &[u32]) -> Vec<[f32; 3]> {
    let mut normals = vec![[0.0f32; 3]; positions.len()];
    for tri in indices.as_chunks::<3>().0 {
        let i0 = tri[0] as usize;
        let i1 = tri[1] as usize;
        let i2 = tri[2] as usize;
        if i0 >= positions.len() || i1 >= positions.len() || i2 >= positions.len() {
            continue;
        }
        let p0 = positions[i0];
        let p1 = positions[i1];
        let p2 = positions[i2];
        let ux = p1[0] - p0[0];
        let uy = p1[1] - p0[1];
        let uz = p1[2] - p0[2];
        let vx = p2[0] - p0[0];
        let vy = p2[1] - p0[1];
        let vz = p2[2] - p0[2];
        let nx = uy * vz - uz * vy;
        let ny = uz * vx - ux * vz;
        let nz = ux * vy - uy * vx;
        for idx in [i0, i1, i2] {
            normals[idx][0] += nx;
            normals[idx][1] += ny;
            normals[idx][2] += nz;
        }
    }
    for n in &mut normals {
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if len > 1e-8 {
            n[0] /= len;
            n[1] /= len;
            n[2] /= len;
        } else {
            *n = [0.0, 1.0, 0.0];
        }
    }
    normals
}

fn parse_tile_xy(tile_id: &str) -> (i32, i32) {
    if tile_id.len() >= 11 && tile_id.starts_with('t') {
        let tx = tile_id[1..6].parse::<i32>().unwrap_or(0);
        let ty = tile_id[6..11].parse::<i32>().unwrap_or(0);
        return (tx, ty);
    }
    (0, 0)
}

fn encode_layers_to_glb(layers: &[LayerMesh]) -> Result<Vec<u8>> {
    let mut bin = Vec::new();
    let mut root = json::Root::default();
    let mut scene_nodes = Vec::new();
    let buffer_idx = json::Index::<json::Buffer>::new(0);

    for layer in layers {
        if layer.positions.is_empty() || layer.indices.is_empty() {
            continue;
        }
        let normals = compute_smooth_normals(&layer.positions, &layer.indices);

        let pos_offset = bin.len();
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for p in &layer.positions {
            for k in 0..3 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
                bin.extend_from_slice(&p[k].to_le_bytes());
            }
        }
        let pos_len = bin.len() - pos_offset;

        let norm_offset = bin.len();
        for n in &normals {
            for &comp in n {
                bin.extend_from_slice(&comp.to_le_bytes());
            }
        }
        let norm_len = bin.len() - norm_offset;

        let has_colors = layer.colors.len() == layer.positions.len();
        let color_offset = bin.len();
        if has_colors {
            for c in &layer.colors {
                for &comp in c {
                    bin.extend_from_slice(&comp.to_le_bytes());
                }
            }
        }
        let color_len = bin.len() - color_offset;

        let idx_offset = bin.len();
        for &i in &layer.indices {
            bin.extend_from_slice(&i.to_le_bytes());
        }
        let idx_len = bin.len() - idx_offset;

        let bv_pos = root.push(json::buffer::View {
            buffer: buffer_idx,
            byte_length: json::validation::USize64::from(pos_len),
            byte_offset: Some(json::validation::USize64::from(pos_offset)),
            byte_stride: None,
            extensions: Default::default(),
            extras: Default::default(),
            name: None,
            target: Some(Valid(json::buffer::Target::ArrayBuffer)),
        });
        let bv_norm = root.push(json::buffer::View {
            buffer: buffer_idx,
            byte_length: json::validation::USize64::from(norm_len),
            byte_offset: Some(json::validation::USize64::from(norm_offset)),
            byte_stride: None,
            extensions: Default::default(),
            extras: Default::default(),
            name: None,
            target: Some(Valid(json::buffer::Target::ArrayBuffer)),
        });
        let bv_idx = root.push(json::buffer::View {
            buffer: buffer_idx,
            byte_length: json::validation::USize64::from(idx_len),
            byte_offset: Some(json::validation::USize64::from(idx_offset)),
            byte_stride: None,
            extensions: Default::default(),
            extras: Default::default(),
            name: None,
            target: Some(Valid(json::buffer::Target::ElementArrayBuffer)),
        });
        let acc_pos = root.push(json::Accessor {
            buffer_view: Some(bv_pos),
            byte_offset: Some(json::validation::USize64(0)),
            count: json::validation::USize64::from(layer.positions.len()),
            component_type: Valid(json::accessor::GenericComponentType(
                json::accessor::ComponentType::F32,
            )),
            extensions: Default::default(),
            extras: Default::default(),
            type_: Valid(json::accessor::Type::Vec3),
            min: Some(json::Value::from(min.to_vec())),
            max: Some(json::Value::from(max.to_vec())),
            name: None,
            normalized: false,
            sparse: None,
        });
        let acc_norm = root.push(json::Accessor {
            buffer_view: Some(bv_norm),
            byte_offset: Some(json::validation::USize64(0)),
            count: json::validation::USize64::from(normals.len()),
            component_type: Valid(json::accessor::GenericComponentType(
                json::accessor::ComponentType::F32,
            )),
            extensions: Default::default(),
            extras: Default::default(),
            type_: Valid(json::accessor::Type::Vec3),
            min: None,
            max: None,
            name: None,
            normalized: false,
            sparse: None,
        });
        let acc_idx = root.push(json::Accessor {
            buffer_view: Some(bv_idx),
            byte_offset: Some(json::validation::USize64(0)),
            count: json::validation::USize64::from(layer.indices.len()),
            component_type: Valid(json::accessor::GenericComponentType(
                json::accessor::ComponentType::U32,
            )),
            extensions: Default::default(),
            extras: Default::default(),
            type_: Valid(json::accessor::Type::Scalar),
            min: None,
            max: None,
            name: None,
            normalized: false,
            sparse: None,
        });

        let mut attributes = std::collections::BTreeMap::new();
        attributes.insert(Valid(json::mesh::Semantic::Positions), acc_pos);
        attributes.insert(Valid(json::mesh::Semantic::Normals), acc_norm);

        if has_colors {
            let bv_col = root.push(json::buffer::View {
                buffer: buffer_idx,
                byte_length: json::validation::USize64::from(color_len),
                byte_offset: Some(json::validation::USize64::from(color_offset)),
                byte_stride: None,
                extensions: Default::default(),
                extras: Default::default(),
                name: None,
                target: Some(Valid(json::buffer::Target::ArrayBuffer)),
            });
            let acc_col = root.push(json::Accessor {
                buffer_view: Some(bv_col),
                byte_offset: Some(json::validation::USize64(0)),
                count: json::validation::USize64::from(layer.colors.len()),
                component_type: Valid(json::accessor::GenericComponentType(
                    json::accessor::ComponentType::F32,
                )),
                extensions: Default::default(),
                extras: Default::default(),
                type_: Valid(json::accessor::Type::Vec4),
                min: None,
                max: None,
                name: None,
                normalized: false,
                sparse: None,
            });
            attributes.insert(Valid(json::mesh::Semantic::Colors(0)), acc_col);
        }

        let mat = root.push(json::Material {
            name: Some(format!("{}_mat", layer.name)),
            alpha_mode: if layer.base_color[3] < 0.99 {
                Valid(json::material::AlphaMode::Blend)
            } else {
                Valid(json::material::AlphaMode::Opaque)
            },
            pbr_metallic_roughness: json::material::PbrMetallicRoughness {
                base_color_factor: json::material::PbrBaseColorFactor(layer.base_color),
                metallic_factor: json::material::StrengthFactor(0.05),
                roughness_factor: json::material::StrengthFactor(layer.roughness),
                ..Default::default()
            },
            ..Default::default()
        });

        let mesh = root.push(json::Mesh {
            extensions: Default::default(),
            extras: Default::default(),
            name: Some(layer.name.to_string()),
            primitives: vec![json::mesh::Primitive {
                attributes,
                extensions: Default::default(),
                extras: Default::default(),
                indices: Some(acc_idx),
                material: Some(mat),
                mode: Valid(json::mesh::Mode::Triangles),
                targets: None,
            }],
            weights: None,
        });
        let node = root.push(json::Node {
            name: Some(layer.name.to_string()),
            mesh: Some(mesh),
            ..Default::default()
        });
        scene_nodes.push(node);
    }

    while bin.len() % 4 != 0 {
        bin.push(0);
    }

    root.push(json::Buffer {
        byte_length: json::validation::USize64::from(bin.len()),
        extensions: Default::default(),
        extras: Default::default(),
        name: None,
        uri: None,
    });

    let scene = root.push(json::Scene {
        extensions: Default::default(),
        extras: Default::default(),
        name: Some("worldforge_scene".to_string()),
        nodes: scene_nodes,
    });
    root.scene = Some(scene);

    let mut json_bytes = serde_json::to_vec(&root)?;
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut glb = Vec::with_capacity(total_len);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total_len as u32).to_le_bytes());
    glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
    glb.extend_from_slice(&json_bytes);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x004E4942u32.to_le_bytes());
    glb.extend_from_slice(&bin);
    Ok(glb)
}

impl LayerMesh {
    fn new(name: &'static str, base_color: [f32; 4], roughness: f32) -> Self {
        Self {
            name,
            positions: Vec::new(),
            colors: Vec::new(),
            indices: Vec::new(),
            base_color,
            roughness,
        }
    }

    fn append(
        &mut self,
        src_pos: Vec<[f32; 3]>,
        src_col: Vec<[f32; 4]>,
        src_idx: Vec<u32>,
        off_x: f32,
        off_z: f32,
    ) {
        let base = self.positions.len() as u32;
        for mut p in src_pos {
            p[0] += off_x;
            p[2] += off_z;
            self.positions.push(p);
        }
        self.colors.extend(src_col);
        for i in src_idx {
            self.indices.push(base + i);
        }
    }
}

pub fn export_tile_glb_bytes(
    ir_root: &Path,
    tile_id: &str,
    options: GlbExportOptions,
) -> Result<(Vec<u8>, String)> {
    let manifest = read_manifest(ir_root)?;
    let tile_dir = ir_root.join("tiles").join(tile_id);
    let rasters = read_tile_rasters(&tile_dir)?;
    let vectors = read_tile_vectors(&tile_dir)?;

    let (t_pos, t_col, t_idx) =
        build_terrain_mesh_with_colors(&rasters, manifest.tile_size_m, options.lod);
    let (r_pos, r_idx) = build_road_and_water_meshes(&vectors.roads);
    let (w_pos, w_idx) = build_water_meshes(&vectors.water, &rasters, manifest.tile_size_m);
    let (rail_pos, rail_idx) = build_rail_meshes(&vectors.rails);
    let (b_pos, b_idx) = build_building_meshes(&vectors.buildings, &rasters, manifest.tile_size_m);

    let layers = [
        LayerMesh {
            name: "terrain",
            positions: t_pos,
            colors: t_col,
            indices: t_idx,
            base_color: [1.0, 1.0, 1.0, 1.0], // Multiplied by biome COLOR_0
            roughness: 0.92,
        },
        LayerMesh {
            name: "water",
            positions: w_pos,
            colors: Vec::new(),
            indices: w_idx,
            base_color: [0.16, 0.42, 0.68, 0.85], // Water surface
            roughness: 0.18,
        },
        LayerMesh {
            name: "roads",
            positions: r_pos,
            colors: Vec::new(),
            indices: r_idx,
            base_color: [0.15, 0.17, 0.19, 1.0], // Asphalt roads
            roughness: 0.78,
        },
        LayerMesh {
            name: "rails",
            positions: rail_pos,
            colors: Vec::new(),
            indices: rail_idx,
            base_color: [0.42, 0.36, 0.30, 1.0], // Rail ballast/track
            roughness: 0.82,
        },
        LayerMesh {
            name: "buildings",
            positions: b_pos,
            colors: Vec::new(),
            indices: b_idx,
            base_color: [0.80, 0.73, 0.66, 1.0], // Warm architectural stone
            roughness: 0.70,
        },
    ];

    let glb = encode_layers_to_glb(&layers)?;
    let attribution = render_attribution_txt(&manifest.attribution);
    Ok((glb, attribution))
}

/// Stitches all compiled tiles in `ir_root` into one multi-tile 3D world GLB.
/// Automatically switches to `LodLevel::Lod1` when `tiles.len() > 4` to stay snappy.
pub fn export_stitched_world_glb_bytes(
    ir_root: &Path,
    options: GlbExportOptions,
) -> Result<(Vec<u8>, String)> {
    let manifest = read_manifest(ir_root)?;
    if manifest.tiles.len() == 1 {
        return export_tile_glb_bytes(ir_root, &manifest.tiles[0], options);
    }
    let effective_lod = if manifest.tiles.len() > 4 {
        LodLevel::Lod1
    } else {
        options.lod
    };

    let coords: Vec<(String, i32, i32)> = manifest
        .tiles
        .iter()
        .map(|tid| {
            let (tx, ty) = parse_tile_xy(tid);
            (tid.clone(), tx, ty)
        })
        .collect();
    let min_tx = coords.iter().map(|c| c.1).min().unwrap_or(0);
    let max_ty = coords.iter().map(|c| c.2).max().unwrap_or(0);

    let mut layers = [
        LayerMesh::new("terrain", [1.0, 1.0, 1.0, 1.0], 0.92),
        LayerMesh::new("water", [0.16, 0.42, 0.68, 0.85], 0.18),
        LayerMesh::new("roads", [0.15, 0.17, 0.19, 1.0], 0.78),
        LayerMesh::new("rails", [0.42, 0.36, 0.30, 1.0], 0.82),
        LayerMesh::new("buildings", [0.80, 0.73, 0.66, 1.0], 0.70),
    ];

    let mut seen_buildings = std::collections::HashSet::new();

    for (tid, tx, ty) in coords {
        let tile_dir = ir_root.join("tiles").join(&tid);
        let rasters = read_tile_rasters(&tile_dir)?;
        let vectors = read_tile_vectors(&tile_dir)?;
        let off_x = ((tx - min_tx) as f64 * manifest.tile_size_m) as f32;
        let off_z = ((max_ty - ty) as f64 * manifest.tile_size_m) as f32;

        let (tp, tc, ti) =
            build_terrain_mesh_with_colors(&rasters, manifest.tile_size_m, effective_lod);
        layers[0].append(tp, tc, ti, off_x, off_z);

        let (wp, wi) = build_water_meshes(&vectors.water, &rasters, manifest.tile_size_m);
        layers[1].append(wp, Vec::new(), wi, off_x, off_z);

        let (rp, ri) = build_road_and_water_meshes(&vectors.roads);
        layers[2].append(rp, Vec::new(), ri, off_x, off_z);

        let (lp, li) = build_rail_meshes(&vectors.rails);
        layers[3].append(lp, Vec::new(), li, off_x, off_z);

        let unique_buildings: Vec<_> = vectors
            .buildings
            .into_iter()
            .filter(|b| seen_buildings.insert(b.id))
            .collect();
        let (bp, bi) = build_building_meshes(&unique_buildings, &rasters, manifest.tile_size_m);
        layers[4].append(bp, Vec::new(), bi, off_x, off_z);
    }

    let glb = encode_layers_to_glb(&layers)?;
    let attribution = render_attribution_txt(&manifest.attribution);
    Ok((glb, attribution))
}

pub fn export_tile_glb(
    ir_root: &Path,
    tile_id: &str,
    out_glb: &Path,
    options: GlbExportOptions,
) -> Result<()> {
    let (glb, attribution) = export_tile_glb_bytes(ir_root, tile_id, options)?;
    if let Some(parent) = out_glb.parent() {
        fs::create_dir_all(parent)?;
        fs::write(parent.join("ATTRIBUTION.txt"), attribution)?;
    }
    fs::write(out_glb, glb)?;
    Ok(())
}
