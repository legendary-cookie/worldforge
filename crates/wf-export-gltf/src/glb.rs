use crate::buildings::build_building_meshes;
use crate::roads::{build_rail_meshes, build_road_and_water_meshes, build_water_meshes};
use crate::terrain::build_terrain_mesh;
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
    positions: Vec<[f32; 3]>,
    indices: Vec<u32>,
    base_color: [f32; 4],
    roughness: f32,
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

    let (t_pos, t_idx) = build_terrain_mesh(&rasters, manifest.tile_size_m, options.lod);
    let (r_pos, r_idx) = build_road_and_water_meshes(&vectors.roads);
    let (w_pos, w_idx) = build_water_meshes(&vectors.water, &rasters, manifest.tile_size_m);
    let (rail_pos, rail_idx) = build_rail_meshes(&vectors.rails);
    let (b_pos, b_idx) = build_building_meshes(&vectors.buildings, &rasters, manifest.tile_size_m);

    let layers = [
        LayerMesh {
            positions: t_pos,
            indices: t_idx,
            base_color: [0.29, 0.42, 0.28, 1.0], // Sage-olive terrain
            roughness: 0.92,
        },
        LayerMesh {
            positions: w_pos,
            indices: w_idx,
            base_color: [0.16, 0.42, 0.68, 0.85], // Water surface
            roughness: 0.18,
        },
        LayerMesh {
            positions: r_pos,
            indices: r_idx,
            base_color: [0.15, 0.17, 0.19, 1.0], // Asphalt roads
            roughness: 0.78,
        },
        LayerMesh {
            positions: rail_pos,
            indices: rail_idx,
            base_color: [0.42, 0.36, 0.30, 1.0], // Rail ballast/track
            roughness: 0.82,
        },
        LayerMesh {
            positions: b_pos,
            indices: b_idx,
            base_color: [0.80, 0.73, 0.66, 1.0], // Warm architectural stone
            roughness: 0.70,
        },
    ];

    let mut bin = Vec::new();
    let mut root = json::Root::default();
    let mut primitives = Vec::new();

    // Reserve buffer index 0
    let buffer_idx = json::Index::<json::Buffer>::new(0);

    for layer in &layers {
        if layer.positions.is_empty() || layer.indices.is_empty() {
            continue;
        }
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

        let mat = root.push(json::Material {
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

        let mut attributes = std::collections::BTreeMap::new();
        attributes.insert(Valid(json::mesh::Semantic::Positions), acc_pos);
        primitives.push(json::mesh::Primitive {
            attributes,
            extensions: Default::default(),
            extras: Default::default(),
            indices: Some(acc_idx),
            material: Some(mat),
            mode: Valid(json::mesh::Mode::Triangles),
            targets: None,
        });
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

    let mesh = root.push(json::Mesh {
        extensions: Default::default(),
        extras: Default::default(),
        name: Some(tile_id.to_string()),
        primitives,
        weights: None,
    });
    let node = root.push(json::Node {
        mesh: Some(mesh),
        ..Default::default()
    });
    let scene = root.push(json::Scene {
        extensions: Default::default(),
        extras: Default::default(),
        name: None,
        nodes: vec![node],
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
