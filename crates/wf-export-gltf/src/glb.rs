use crate::buildings::build_building_submeshes_with_uvs;
use crate::roads::{
    build_rail_meshes_with_uvs, build_road_meshes_with_uvs, build_water_meshes_with_uvs,
};
use crate::terrain::build_terrain_mesh_with_colors_and_uvs;
use crate::textures::{
    building_facade_png, building_roof_png, rail_albedo_png, road_albedo_png, terrain_albedo_png,
    water_albedo_png,
};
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

struct PrimMesh {
    mat_name: &'static str,
    positions: Vec<[f32; 3]>,
    colors: Vec<[f32; 4]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
    base_color: [f32; 4],
    roughness: f32,
    metallic: f32,
    texture_png: Option<Vec<u8>>,
}

struct NodeLayer {
    name: &'static str,
    primitives: Vec<PrimMesh>,
}

impl PrimMesh {
    fn new(
        mat_name: &'static str,
        base_color: [f32; 4],
        roughness: f32,
        metallic: f32,
        texture_png: Option<Vec<u8>>,
    ) -> Self {
        Self {
            mat_name,
            positions: Vec::new(),
            colors: Vec::new(),
            uvs: Vec::new(),
            indices: Vec::new(),
            base_color,
            roughness,
            metallic,
            texture_png,
        }
    }

    fn append(
        &mut self,
        src_pos: Vec<[f32; 3]>,
        src_col: Vec<[f32; 4]>,
        src_uvs: Vec<[f32; 2]>,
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
        self.uvs.extend(src_uvs);
        for i in src_idx {
            self.indices.push(base + i);
        }
    }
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
    wf_ir::projection::parse_tile_id(tile_id).unwrap_or((0, 0))
}

fn align4(bin: &mut Vec<u8>) {
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
}

fn build_glb_copyright(entries: &[wf_ir::schema::AttributionEntry]) -> Option<String> {
    if entries.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = entries
        .iter()
        .map(|e| format!("{} ({})", e.dataset, e.license))
        .collect();
    let has_eox = entries.iter().any(|e| {
        e.dataset.contains("s2maps.eu")
            || e.dataset.contains("Sentinel-2 cloudless")
            || e.license.contains("CC BY-NC-SA 4.0")
    });
    if has_eox {
        parts.push(
            "EOX Sentinel-2 Cloudless 2024 CC BY-NC-SA 4.0 (https://creativecommons.org/licenses/by-nc-sa/4.0/): Modified by WorldForge (resampled and sampled into terrain vertex colors); ShareAlike applies to adapted imagery (non-commercial use only)."
                .to_string(),
        );
    }
    Some(parts.join(" | "))
}

fn encode_nodes_to_glb(nodes: &[NodeLayer], copyright: Option<&str>) -> Result<Vec<u8>> {
    let mut bin = Vec::new();
    let mut root = json::Root::default();
    root.asset.generator = Some("WorldForge".to_string());
    if let Some(c) = copyright {
        root.asset.copyright = Some(c.to_string());
    }
    let mut scene_nodes = Vec::new();
    let buffer_idx = json::Index::<json::Buffer>::new(0);
    let mut shared_sampler: Option<json::Index<json::texture::Sampler>> = None;

    for layer in nodes {
        let mut gltf_prims = Vec::new();
        for prim in &layer.primitives {
            if prim.positions.is_empty() || prim.indices.is_empty() {
                continue;
            }
            let normals = compute_smooth_normals(&prim.positions, &prim.indices);

            align4(&mut bin);
            let pos_offset = bin.len();
            let mut min = [f32::INFINITY; 3];
            let mut max = [f32::NEG_INFINITY; 3];
            for p in &prim.positions {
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

            let has_colors = prim.colors.len() == prim.positions.len();
            let color_offset = bin.len();
            if has_colors {
                for c in &prim.colors {
                    for &comp in c {
                        bin.extend_from_slice(&comp.to_le_bytes());
                    }
                }
            }
            let color_len = bin.len() - color_offset;

            let has_uvs = prim.uvs.len() == prim.positions.len() && !prim.uvs.is_empty();
            let uv_offset = bin.len();
            if has_uvs {
                for uv in &prim.uvs {
                    bin.extend_from_slice(&uv[0].to_le_bytes());
                    bin.extend_from_slice(&uv[1].to_le_bytes());
                }
            }
            let uv_len = bin.len() - uv_offset;

            let idx_offset = bin.len();
            for &i in &prim.indices {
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
                count: json::validation::USize64::from(prim.positions.len()),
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
                count: json::validation::USize64::from(prim.indices.len()),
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
                    count: json::validation::USize64::from(prim.colors.len()),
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

            if has_uvs {
                let bv_uv = root.push(json::buffer::View {
                    buffer: buffer_idx,
                    byte_length: json::validation::USize64::from(uv_len),
                    byte_offset: Some(json::validation::USize64::from(uv_offset)),
                    byte_stride: None,
                    extensions: Default::default(),
                    extras: Default::default(),
                    name: None,
                    target: Some(Valid(json::buffer::Target::ArrayBuffer)),
                });
                let acc_uv = root.push(json::Accessor {
                    buffer_view: Some(bv_uv),
                    byte_offset: Some(json::validation::USize64(0)),
                    count: json::validation::USize64::from(prim.uvs.len()),
                    component_type: Valid(json::accessor::GenericComponentType(
                        json::accessor::ComponentType::F32,
                    )),
                    extensions: Default::default(),
                    extras: Default::default(),
                    type_: Valid(json::accessor::Type::Vec2),
                    min: None,
                    max: None,
                    name: None,
                    normalized: false,
                    sparse: None,
                });
                attributes.insert(Valid(json::mesh::Semantic::TexCoords(0)), acc_uv);
            }

            let base_color_texture = if let (true, Some(png_bytes)) = (has_uvs, &prim.texture_png) {
                let sampler_idx = *shared_sampler.get_or_insert_with(|| {
                    root.push(json::texture::Sampler {
                        mag_filter: Some(Valid(json::texture::MagFilter::Linear)),
                        min_filter: Some(Valid(json::texture::MinFilter::LinearMipmapLinear)),
                        name: Some("worldforge_repeat_sampler".to_string()),
                        wrap_s: Valid(json::texture::WrappingMode::Repeat),
                        wrap_t: Valid(json::texture::WrappingMode::Repeat),
                        extensions: Default::default(),
                        extras: Default::default(),
                    })
                });
                align4(&mut bin);
                let img_offset = bin.len();
                bin.extend_from_slice(png_bytes);
                let img_len = bin.len() - img_offset;
                align4(&mut bin);

                let bv_img = root.push(json::buffer::View {
                    buffer: buffer_idx,
                    byte_length: json::validation::USize64::from(img_len),
                    byte_offset: Some(json::validation::USize64::from(img_offset)),
                    byte_stride: None,
                    extensions: Default::default(),
                    extras: Default::default(),
                    name: None,
                    target: None,
                });
                let img_idx = root.push(json::Image {
                    buffer_view: Some(bv_img),
                    mime_type: Some(json::image::MimeType("image/png".to_string())),
                    name: Some(format!("{}_albedo", prim.mat_name)),
                    uri: None,
                    extensions: Default::default(),
                    extras: Default::default(),
                });
                let tex_idx = root.push(json::Texture {
                    name: Some(format!("{}_tex", prim.mat_name)),
                    sampler: Some(sampler_idx),
                    source: img_idx,
                    extensions: Default::default(),
                    extras: Default::default(),
                });
                Some(json::texture::Info {
                    index: tex_idx,
                    tex_coord: 0,
                    extensions: Default::default(),
                    extras: Default::default(),
                })
            } else {
                None
            };

            let mat = root.push(json::Material {
                name: Some(format!("{}_mat", prim.mat_name)),
                alpha_mode: if prim.base_color[3] < 0.99 {
                    Valid(json::material::AlphaMode::Blend)
                } else {
                    Valid(json::material::AlphaMode::Opaque)
                },
                pbr_metallic_roughness: json::material::PbrMetallicRoughness {
                    base_color_factor: json::material::PbrBaseColorFactor(prim.base_color),
                    base_color_texture,
                    metallic_factor: json::material::StrengthFactor(prim.metallic),
                    roughness_factor: json::material::StrengthFactor(prim.roughness),
                    ..Default::default()
                },
                ..Default::default()
            });

            gltf_prims.push(json::mesh::Primitive {
                attributes,
                extensions: Default::default(),
                extras: Default::default(),
                indices: Some(acc_idx),
                material: Some(mat),
                mode: Valid(json::mesh::Mode::Triangles),
                targets: None,
            });
        }

        if gltf_prims.is_empty() {
            continue;
        }
        let mesh = root.push(json::Mesh {
            extensions: Default::default(),
            extras: Default::default(),
            name: Some(layer.name.to_string()),
            primitives: gltf_prims,
            weights: None,
        });
        let node = root.push(json::Node {
            name: Some(layer.name.to_string()),
            mesh: Some(mesh),
            ..Default::default()
        });
        scene_nodes.push(node);
    }

    align4(&mut bin);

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
    while !json_bytes.len().is_multiple_of(4) {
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

pub fn export_tile_glb_bytes(
    ir_root: &Path,
    tile_id: &str,
    options: GlbExportOptions,
) -> Result<(Vec<u8>, String)> {
    let manifest = read_manifest(ir_root)?;
    if !manifest.tiles.iter().any(|t| t == tile_id) {
        anyhow::bail!("Tile '{tile_id}' is not present in the current world manifest");
    }
    let tile_dir = ir_root.join("tiles").join(tile_id);
    let rasters = read_tile_rasters(&tile_dir)?;
    let vectors = read_tile_vectors(&tile_dir)?;

    let (t_pos, t_col, t_uv, t_idx) =
        build_terrain_mesh_with_colors_and_uvs(&rasters, manifest.tile_size_m, options.lod);
    let (w_pos, w_uv, w_idx) =
        build_water_meshes_with_uvs(&vectors.water, &rasters, manifest.tile_size_m);
    let (r_pos, r_uv, r_idx) = build_road_meshes_with_uvs(&vectors.roads);
    let (rail_pos, rail_uv, rail_idx) = build_rail_meshes_with_uvs(&vectors.rails);
    let b_sub =
        build_building_submeshes_with_uvs(&vectors.buildings, &rasters, manifest.tile_size_m);

    let nodes = [
        NodeLayer {
            name: "terrain",
            primitives: vec![PrimMesh {
                mat_name: "terrain",
                positions: t_pos,
                colors: t_col,
                uvs: t_uv,
                indices: t_idx,
                base_color: [1.0, 1.0, 1.0, 1.0], // Multiplied by biome COLOR_0 + micro-detail albedo
                roughness: 0.90,
                metallic: 0.02,
                texture_png: Some(terrain_albedo_png()?),
            }],
        },
        NodeLayer {
            name: "water",
            primitives: vec![PrimMesh {
                mat_name: "water",
                positions: w_pos,
                colors: Vec::new(),
                uvs: w_uv,
                indices: w_idx,
                base_color: [1.0, 1.0, 1.0, 0.86],
                roughness: 0.14,
                metallic: 0.08,
                texture_png: Some(water_albedo_png()?),
            }],
        },
        NodeLayer {
            name: "roads",
            primitives: vec![PrimMesh {
                mat_name: "roads",
                positions: r_pos,
                colors: Vec::new(),
                uvs: r_uv,
                indices: r_idx,
                base_color: [1.0, 1.0, 1.0, 1.0],
                roughness: 0.80,
                metallic: 0.04,
                texture_png: Some(road_albedo_png()?),
            }],
        },
        NodeLayer {
            name: "rails",
            primitives: vec![PrimMesh {
                mat_name: "rails",
                positions: rail_pos,
                colors: Vec::new(),
                uvs: rail_uv,
                indices: rail_idx,
                base_color: [1.0, 1.0, 1.0, 1.0],
                roughness: 0.72,
                metallic: 0.20,
                texture_png: Some(rail_albedo_png()?),
            }],
        },
        NodeLayer {
            name: "buildings",
            primitives: vec![
                PrimMesh {
                    mat_name: "building_walls",
                    positions: b_sub.wall_positions,
                    colors: Vec::new(),
                    uvs: b_sub.wall_uvs,
                    indices: b_sub.wall_indices,
                    base_color: [1.0, 1.0, 1.0, 1.0],
                    roughness: 0.68,
                    metallic: 0.06,
                    texture_png: Some(building_facade_png()?),
                },
                PrimMesh {
                    mat_name: "building_roofs",
                    positions: b_sub.roof_positions,
                    colors: Vec::new(),
                    uvs: b_sub.roof_uvs,
                    indices: b_sub.roof_indices,
                    base_color: [1.0, 1.0, 1.0, 1.0],
                    roughness: 0.76,
                    metallic: 0.04,
                    texture_png: Some(building_roof_png()?),
                },
            ],
        },
    ];

    let copyright = build_glb_copyright(&manifest.attribution);
    let glb = encode_nodes_to_glb(&nodes, copyright.as_deref())?;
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

    let mut terrain_prim = PrimMesh::new(
        "terrain",
        [1.0, 1.0, 1.0, 1.0],
        0.90,
        0.02,
        Some(terrain_albedo_png()?),
    );
    let mut water_prim = PrimMesh::new(
        "water",
        [1.0, 1.0, 1.0, 0.86],
        0.14,
        0.08,
        Some(water_albedo_png()?),
    );
    let mut road_prim = PrimMesh::new(
        "roads",
        [1.0, 1.0, 1.0, 1.0],
        0.80,
        0.04,
        Some(road_albedo_png()?),
    );
    let mut rail_prim = PrimMesh::new(
        "rails",
        [1.0, 1.0, 1.0, 1.0],
        0.72,
        0.20,
        Some(rail_albedo_png()?),
    );
    let mut b_wall_prim = PrimMesh::new(
        "building_walls",
        [1.0, 1.0, 1.0, 1.0],
        0.68,
        0.06,
        Some(building_facade_png()?),
    );
    let mut b_roof_prim = PrimMesh::new(
        "building_roofs",
        [1.0, 1.0, 1.0, 1.0],
        0.76,
        0.04,
        Some(building_roof_png()?),
    );

    let mut seen_buildings = std::collections::HashSet::new();

    for (tid, tx, ty) in coords {
        let tile_dir = ir_root.join("tiles").join(&tid);
        let rasters = read_tile_rasters(&tile_dir)?;
        let vectors = read_tile_vectors(&tile_dir)?;
        let off_x = ((tx - min_tx) as f64 * manifest.tile_size_m) as f32;
        let off_z = ((max_ty - ty) as f64 * manifest.tile_size_m) as f32;

        let (tp, tc, tuv, ti) =
            build_terrain_mesh_with_colors_and_uvs(&rasters, manifest.tile_size_m, effective_lod);
        terrain_prim.append(tp, tc, tuv, ti, off_x, off_z);

        let (wp, wuv, wi) =
            build_water_meshes_with_uvs(&vectors.water, &rasters, manifest.tile_size_m);
        water_prim.append(wp, Vec::new(), wuv, wi, off_x, off_z);

        let (rp, ruv, ri) = build_road_meshes_with_uvs(&vectors.roads);
        road_prim.append(rp, Vec::new(), ruv, ri, off_x, off_z);

        let (lp, luv, li) = build_rail_meshes_with_uvs(&vectors.rails);
        rail_prim.append(lp, Vec::new(), luv, li, off_x, off_z);

        let unique_buildings: Vec<_> = vectors
            .buildings
            .into_iter()
            .filter(|b| seen_buildings.insert(b.id))
            .collect();
        let b_sub =
            build_building_submeshes_with_uvs(&unique_buildings, &rasters, manifest.tile_size_m);
        b_wall_prim.append(
            b_sub.wall_positions,
            Vec::new(),
            b_sub.wall_uvs,
            b_sub.wall_indices,
            off_x,
            off_z,
        );
        b_roof_prim.append(
            b_sub.roof_positions,
            Vec::new(),
            b_sub.roof_uvs,
            b_sub.roof_indices,
            off_x,
            off_z,
        );
    }

    let nodes = [
        NodeLayer {
            name: "terrain",
            primitives: vec![terrain_prim],
        },
        NodeLayer {
            name: "water",
            primitives: vec![water_prim],
        },
        NodeLayer {
            name: "roads",
            primitives: vec![road_prim],
        },
        NodeLayer {
            name: "rails",
            primitives: vec![rail_prim],
        },
        NodeLayer {
            name: "buildings",
            primitives: vec![b_wall_prim, b_roof_prim],
        },
    ];

    let copyright = build_glb_copyright(&manifest.attribution);
    let glb = encode_nodes_to_glb(&nodes, copyright.as_deref())?;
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
