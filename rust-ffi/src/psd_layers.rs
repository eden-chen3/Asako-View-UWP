//! PSD/PSB layer probing and UWP-friendly preview compositing.
//!
//! The desktop viewer composes only the layer tiles that intersect the visible
//! viewport. The UWP viewer is a plain XAML Image, so it asks this bridge for a
//! bounded preview (<=4096 px) after each visibility change. Layer metadata and
//! the probe/render implementation are reused from `asakoview-image` 1.11.0.

use anyhow::{Context, Result};
use asakoview_image::{PsdLayerKind, probe_psd_layers, render_psd_layers};
use std::{collections::HashMap, path::Path};

fn kind_name(kind: PsdLayerKind) -> &'static str {
    match kind {
        PsdLayerKind::Normal => "normal",
        PsdLayerKind::GroupStart => "group_start",
        PsdLayerKind::GroupEnd => "group_end",
        PsdLayerKind::AdjustmentOrSpecial => "adjustment",
    }
}

/// Returns `Ok(None)` when the file has no editable PSD layer tree.
pub fn probe_json(path: &Path) -> Result<Option<Vec<u8>>> {
    let Some(tree) = probe_psd_layers(path)
        .with_context(|| format!("无法读取 PSD 图层树：{}", path.display()))?
    else {
        return Ok(None);
    };
    let layers: Vec<serde_json::Value> = tree
        .layers
        .iter()
        .map(|layer| {
            serde_json::json!({
                "id": layer.id,
                "name": layer.name,
                "visible": layer.visible,
                "opacity": layer.opacity,
                "depth": layer.depth,
                "parent": layer.parent_id,
                "kind": kind_name(layer.kind),
                "blend": format!("{:?}", layer.blend_mode),
                "bounds": [
                    layer.bounds.0,
                    layer.bounds.1,
                    layer.bounds.2,
                    layer.bounds.3,
                ],
            })
        })
        .collect();
    let json = serde_json::json!({
        "available": true,
        "multiple": tree.has_multiple_layers(),
        "width": tree.width,
        "height": tree.height,
        "bitDepth": tree.bit_depth,
        "colorMode": tree.color_mode,
        "complex": tree.has_complex_layers,
        "layers": layers,
    });
    Ok(Some(serde_json::to_vec(&json)?))
}

fn parse_visibility(json: &str) -> Result<HashMap<u32, bool>> {
    let value: serde_json::Value = if json.trim().is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_str(json).context("图层可见性不是有效的 JSON")?
    };
    let object = value.as_object().context("图层可见性必须是对象")?;
    let mut out = HashMap::with_capacity(object.len());
    for (key, value) in object {
        let id = key.parse::<u32>().context("图层 id 无效")?;
        let visible = value.as_bool().context("图层可见性必须是布尔值")?;
        out.insert(id, visible);
    }
    Ok(out)
}

fn premultiplied_bgra(rgba: &mut image::RgbaImage) -> Vec<u8> {
    let mut bgra = std::mem::take(rgba).into_raw();
    for pixel in bgra.chunks_exact_mut(4) {
        let alpha = u16::from(pixel[3]);
        let red = (u16::from(pixel[0]) * alpha + 127) / 255;
        let green = (u16::from(pixel[1]) * alpha + 127) / 255;
        let blue = (u16::from(pixel[2]) * alpha + 127) / 255;
        pixel[0] = blue as u8;
        pixel[1] = green as u8;
        pixel[2] = red as u8;
    }
    bgra
}

/// Renders the selected layers into an RGBA preview and returns premultiplied
/// BGRA8 plus its dimensions and the upstream "approximate" marker.
pub fn render_preview(
    path: &Path,
    visibility_json: &str,
    max_edge: u32,
) -> Result<(Vec<u8>, u32, u32, bool)> {
    let visibility = parse_visibility(visibility_json)?;
    let composite = render_psd_layers(path, &visibility, &|| true)
        .with_context(|| format!("无法合成 PSD 图层：{}", path.display()))?;
    let mut image = composite.image;
    let (mut width, mut height) = image.dimensions();
    let cap = max_edge.clamp(64, 4096);
    if width.max(height) > cap {
        let scale = f64::from(cap) / f64::from(width.max(height));
        let target_w = (f64::from(width) * scale).round().max(1.0) as u32;
        let target_h = (f64::from(height) * scale).round().max(1.0) as u32;
        if let Some(shrunk) = asakoview_image::shrink_area(
            image.as_raw(),
            (width, height),
            (target_w, target_h),
            || true,
        ) {
            image = shrunk;
            width = image.width();
            height = image.height();
        }
    }
    let bgra = premultiplied_bgra(&mut image);
    Ok((bgra, width, height, composite.approximate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_json_accepts_ids_and_rejects_bad_values() {
        let map = parse_visibility(r#"{"12":false,"99":true}"#).unwrap();
        assert_eq!(map.get(&12), Some(&false));
        assert_eq!(map.get(&99), Some(&true));
        assert!(parse_visibility(r#"{"x":true}"#).is_err());
        assert!(parse_visibility(r#"{"1":"yes"}"#).is_err());
        assert!(parse_visibility("[]").is_err());
        assert!(parse_visibility("").unwrap().is_empty());
    }
}
