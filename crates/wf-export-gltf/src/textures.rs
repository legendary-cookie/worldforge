use anyhow::Result;

fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(rgba)?;
    }
    Ok(out)
}

#[inline]
fn hash2d(x: u32, y: u32, seed: u32) -> u32 {
    let mut h = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263) ^ seed;
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^ (h >> 16)
}

/// Subtle bright organic micro-detail texture multiplied with biome `COLOR_0` vertex colors.
pub fn terrain_albedo_png() -> Result<Vec<u8>> {
    const S: u32 = 64;
    let mut rgba = vec![0u8; (S * S * 4) as usize];
    for y in 0..S {
        for x in 0..S {
            let n1 = (hash2d(x, y, 11) & 0xFF) as i32;
            let n2 = (hash2d(x / 2, y / 2, 29) & 0xFF) as i32;
            let delta = ((n1 - 128) / 14) + ((n2 - 128) / 18);
            let r = (242 + delta).clamp(212, 255) as u8;
            let g = (245 + delta).clamp(215, 255) as u8;
            let b = (238 + delta).clamp(208, 255) as u8;
            let i = ((y * S + x) * 4) as usize;
            rgba[i] = r;
            rgba[i + 1] = g;
            rgba[i + 2] = b;
            rgba[i + 3] = 255;
        }
    }
    encode_rgba_png(S, S, &rgba)
}

/// Weathered dark asphalt with continuous white edge lines and dashed centerline (`u` across width, `v` along road).
pub fn road_albedo_png() -> Result<Vec<u8>> {
    const S: u32 = 128;
    let mut rgba = vec![0u8; (S * S * 4) as usize];
    for y in 0..S {
        for x in 0..S {
            let u = x as f32 / S as f32;
            let v = y as f32 / S as f32;
            let grain = ((hash2d(x, y, 101) & 0x1F) as i32) - 16;
            // Subtle tire wear tracks around u=0.25 and u=0.75
            let track_l = ((u - 0.25).abs() * 14.0).clamp(0.0, 1.0);
            let track_r = ((u - 0.75).abs() * 14.0).clamp(0.0, 1.0);
            let wear = if track_l < 1.0 || track_r < 1.0 {
                -6
            } else {
                0
            };
            let base = (48 + grain / 2 + wear).clamp(26, 74) as u8;
            let mut r = base;
            let mut g = base.saturating_add(2);
            let mut b = base.saturating_add(5);

            // Crisp continuous shoulder edge lines
            let on_edge = (0.045..=0.075).contains(&u) || (0.925..=0.955).contains(&u);
            // Dashed white centerline (50% dash, 50% gap)
            let on_center = (0.484..=0.516).contains(&u) && ((v * 2.0).fract() < 0.52);
            if on_edge || on_center {
                let paint = (232 + grain / 4).clamp(210, 248) as u8;
                r = paint;
                g = paint;
                b = paint.saturating_sub(4);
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

/// Multi-story architectural masonry facade with recessed glass windows, mullions, and floor cornices.
pub fn building_facade_png() -> Result<Vec<u8>> {
    const S: u32 = 128;
    let mut rgba = vec![0u8; (S * S * 4) as usize];
    for y in 0..S {
        for x in 0..S {
            let grain = ((hash2d(x, y, 211) & 0x1F) as i32) - 16;
            // 4x4 window grid per tile (represents ~12m wide x ~12m tall = 4 floors)
            let cell_x = x % 32;
            let cell_y = y % 32;
            let win_col = x / 32;
            let win_row = y / 32;

            // Warm stone/plaster wall with subtle floor band
            let mut r = (206 + grain / 2).clamp(170, 232) as u8;
            let mut g = (192 + grain / 2).clamp(158, 220) as u8;
            let mut b = (174 + grain / 2).clamp(142, 204) as u8;

            if cell_y <= 2 {
                // Horizontal floor cornice shadow
                r = r.saturating_sub(28);
                g = g.saturating_sub(28);
                b = b.saturating_sub(26);
            } else if (6..26).contains(&cell_x) && (7..24).contains(&cell_y) {
                // Window frame & glass
                let is_frame =
                    cell_x == 6 || cell_x == 25 || cell_y == 7 || cell_y == 23 || cell_x == 16;
                if is_frame {
                    r = 112;
                    g = 116;
                    b = 122;
                } else {
                    let lit = (hash2d(win_col, win_row, 503) & 7) == 0;
                    if lit {
                        r = 218;
                        g = 198;
                        b = 148;
                    } else {
                        // Sky-reflected dark architectural glass with subtle vertical gradient
                        let grad = ((cell_y - 7) * 2) as u8;
                        r = 56u8.saturating_add(grad / 2);
                        g = 78u8.saturating_add(grad);
                        b = 104u8.saturating_add(grad);
                    }
                }
            } else if (5..27).contains(&cell_x) && cell_y == 24 {
                // Stone window sill
                r = 228;
                g = 220;
                b = 208;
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

/// Architectural terracotta/slate roof shingle texture.
pub fn building_roof_png() -> Result<Vec<u8>> {
    const S: u32 = 64;
    let mut rgba = vec![0u8; (S * S * 4) as usize];
    for y in 0..S {
        for x in 0..S {
            let row = y / 8;
            let col = (x + (row % 2) * 4) / 8;
            let tile_var = ((hash2d(col, row, 307) & 0x1F) as i32) - 16;
            let seam = if y % 8 == 0 || (x + (row % 2) * 4) % 8 == 0 {
                -24
            } else {
                0
            };
            let r = (146 + tile_var + seam).clamp(88, 185) as u8;
            let g = (94 + tile_var / 2 + seam).clamp(56, 132) as u8;
            let b = (78 + tile_var / 2 + seam).clamp(48, 112) as u8;
            let i = ((y * S + x) * 4) as usize;
            rgba[i] = r;
            rgba[i + 1] = g;
            rgba[i + 2] = b;
            rgba[i + 3] = 255;
        }
    }
    encode_rgba_png(S, S, &rgba)
}

/// Gravel ballast bed with wooden railway sleepers and twin steel rails.
pub fn rail_albedo_png() -> Result<Vec<u8>> {
    const S: u32 = 64;
    let mut rgba = vec![0u8; (S * S * 4) as usize];
    for y in 0..S {
        for x in 0..S {
            let u = x as f32 / S as f32;
            let grain = ((hash2d(x, y, 401) & 0x1F) as i32) - 16;
            let mut r = (122 + grain).clamp(80, 160) as u8;
            let mut g = (114 + grain).clamp(74, 152) as u8;
            let mut b = (104 + grain).clamp(68, 142) as u8;

            // Wooden sleepers across track
            if (0.14..=0.86).contains(&u) && (y % 16) < 5 {
                r = (84 + grain / 3).clamp(58, 110) as u8;
                g = (62 + grain / 3).clamp(42, 86) as u8;
                b = (44 + grain / 3).clamp(28, 66) as u8;
            }
            // Twin steel rails
            if (0.24..=0.29).contains(&u) || (0.71..=0.76).contains(&u) {
                r = 166;
                g = 172;
                b = 178;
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

/// Subtle water surface ripple texture with translucent alpha.
pub fn water_albedo_png() -> Result<Vec<u8>> {
    const S: u32 = 64;
    let mut rgba = vec![0u8; (S * S * 4) as usize];
    for y in 0..S {
        for x in 0..S {
            let fx = x as f32 / S as f32 * std::f32::consts::TAU;
            let fy = y as f32 / S as f32 * std::f32::consts::TAU;
            let wave = ((fx * 2.0 + fy).sin() * 0.5 + (fy * 3.0 - fx).cos() * 0.5) * 14.0;
            let r = (36.0 + wave * 0.7).clamp(18.0, 72.0) as u8;
            let g = (106.0 + wave).clamp(72.0, 148.0) as u8;
            let b = (168.0 + wave * 1.1).clamp(128.0, 212.0) as u8;
            let i = ((y * S + x) * 4) as usize;
            rgba[i] = r;
            rgba[i + 1] = g;
            rgba[i + 2] = b;
            rgba[i + 3] = 220;
        }
    }
    encode_rgba_png(S, S, &rgba)
}
