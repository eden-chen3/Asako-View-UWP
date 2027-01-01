//! 利用 tiny-skia 只光栅化笔迹包围盒内的覆盖率，保留其余区域原始 RGBA 数据。
use super::*;
use ab_glyph::{Font, FontRef, ScaleFont, point};
use anyhow::Context;
use image::Pixel;
use std::sync::OnceLock;
use tiny_skia::{FillRule, LineCap, LineJoin, Mask, PathBuilder, Stroke, Transform};

fn color(rgb: u32, alpha: u8) -> Rgba<u8> {
    let [_, r, g, b] = rgb.to_be_bytes();
    Rgba([r, g, b, alpha])
}

pub(super) fn border(img: &mut RgbaImage, rgb: u32, width: u32) {
    let h = img.height();
    let c = color(rgb, 255);
    for (y, row) in img.rows_mut().enumerate() {
        if (y as u32) < width || y as u32 >= h.saturating_sub(width) {
            for p in row {
                *p = c;
            }
        } else {
            let mut row = row;
            for p in row.by_ref().take(width as usize) {
                *p = c;
            }
            for p in row.rev().take(width as usize) {
                *p = c;
            }
        }
    }
}

pub(super) fn line(
    img: &mut RgbaImage,
    points: &[Pos],
    rgb: u32,
    width: f32,
    arrow: bool,
) -> Result<()> {
    let (w, h) = img.dimensions();
    let to_px = |&(x, y): &Pos| (x * w as f32, y * h as f32);
    let Some(first) = points.first().map(to_px) else {
        return Ok(());
    };
    let mut path = PathBuilder::new();
    path.move_to(first.0, first.1);
    let mut end = first;
    for (x, y) in points.iter().skip(1).map(to_px) {
        path.line_to(x, y);
        end = (x, y);
    }
    // 仅点击未拖动时，画一枚圆点。
    if points.len() == 1 || (points.len() == 2 && first == end) {
        path.line_to(end.0 + 0.01, end.1);
    }
    if arrow {
        let (dx, dy) = (end.0 - first.0, end.1 - first.1);
        let len = dx.hypot(dy);
        if len > 0. {
            let scale = (5. * width / len).min(0.45);
            for side in [-0.55, 0.55] {
                path.move_to(end.0, end.1);
                path.line_to(
                    end.0 - scale * (dx + side * dy),
                    end.1 - scale * (dy - side * dx),
                );
            }
        }
    }
    stroke(img, path, rgb, width)
}

/// 两个端点描述外接框，反向拖动与正向拖动得到相同的闭合轮廓。
/// 不画填充，描边采用与画笔、箭头相同的抗锯齿和透明度混合。
pub(super) fn outline(
    img: &mut RgbaImage,
    [(x, y), (u, v)]: Region,
    rgb: u32,
    width: f32,
    ellipse: bool,
) -> Result<()> {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let Some(rect) =
        tiny_skia::Rect::from_ltrb(x.min(u) * w, y.min(v) * h, x.max(u) * w, y.max(v) * h)
    else {
        return Ok(());
    };
    let mut path = PathBuilder::new();
    if ellipse {
        path.push_oval(rect);
    } else {
        path.push_rect(rect);
    }
    stroke(img, path, rgb, width)
}

fn stroke(img: &mut RgbaImage, path: PathBuilder, rgb: u32, width: f32) -> Result<()> {
    let (w, h) = img.dimensions();
    let style = Stroke {
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    let shape = path
        .finish()
        .and_then(|p| p.stroke(&style, 1.))
        .context("笔迹无效")?;
    let b = shape.bounds();
    let x = b.left().floor() as u32;
    let y = b.top().floor() as u32;
    let right = (b.right().ceil() as u32).min(w);
    let bottom = (b.bottom().ceil() as u32).min(h);
    if x >= right || y >= bottom {
        return Ok(());
    }
    // 全图套框的包围盒几乎和原图一样大。大图导出按水平带复用约 4 MiB 的覆盖率
    // 缓冲区，整数像素平移不改变采样相位；普通小笔迹仍只需光栅化一次。
    let stride = right - x;
    let rows = (4 * 1024 * 1024 / stride).clamp(1, bottom - y);
    let mut mask = Mask::new(stride, rows).context("无法绘制笔迹")?;
    for top in (y..bottom).step_by(rows as usize) {
        if top != y {
            mask.clear();
        }
        mask.fill_path(
            &shape,
            FillRule::Winding,
            true,
            Transform::from_translate(-(x as f32), -(top as f32)),
        );
        for (j, row) in mask
            .data()
            .chunks_exact(stride as usize)
            .take((bottom - top) as usize)
            .enumerate()
        {
            for (i, &alpha) in row.iter().enumerate() {
                if alpha > 0 {
                    img[(x + i as u32, top + j as u32)].blend(&color(rgb, alpha));
                }
            }
        }
    }
    Ok(())
}

/// 继续使用旧版字宽、ascent 和回退顺序。只保存文件索引，with_face_data 在闭包
/// 生命周期内映射文件；绝不让 FontRef 逃逸，也不把 6 份字体复制进静态 Vec。
fn legacy_fonts() -> &'static resvg::usvg::fontdb::Database {
    static DB: OnceLock<resvg::usvg::fontdb::Database> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = resvg::usvg::fontdb::Database::new();
        if let Some(root) =
            std::env::var_os("WINDIR").map(|d| std::path::PathBuf::from(d).join("Fonts"))
        {
            for name in [
                "msyh.ttc",
                "simhei.ttf",
                "simsun.ttc",
                "seguisym.ttf",
                "seguiemj.ttf",
                "arial.ttf",
            ] {
                let _ = db.load_font_file(root.join(name));
            }
        }
        db
    })
}
pub(super) fn text(
    img: &mut RgbaImage,
    (x, y): Pos,
    value: &str,
    rgb: u32,
    height: f32,
) -> Result<()> {
    let (w, h) = img.dimensions();
    layout((w, h), (x, y), value, height, |font, glyph| {
        if let Some(outline) = font.outline_glyph(glyph) {
            let min = outline.px_bounds().min;
            outline.draw(|i, j, v| {
                let x = min.x as i32 + i as i32;
                let y = min.y as i32 + j as i32;
                if (0..w as i32).contains(&x) && (0..h as i32).contains(&y) {
                    img[(x as u32, y as u32)].blend(&color(rgb, (255. * v).round() as u8));
                }
            });
        }
    })?;
    Ok(())
}

/// 文字框命中、拖动时的小纹理和最终导出共用同一套字宽与字体回退。
/// 长行或多行粘贴至多占用当前预览大小，不根据输入字符串长度申请任意大的位图。
pub fn text_size(size: Dimensions, value: &str, fraction: f32) -> Result<Dimensions> {
    ensure!(size.0 > 0 && size.1 > 0, "图像尺寸为空");
    let height = (fraction.clamp(0., 1.) * size.0.min(size.1) as f32).max(1.);
    layout(size, (0., 0.), value, height, |_, _| {})
}

/// 只生成编辑中那段文字的透明小图。拖动与缩放只改变显示位置，不重新排字。
pub fn text_stamp(size: Dimensions, value: &str, rgb: u32, fraction: f32) -> Result<RgbaImage> {
    let (w, h) = text_size(size, value, fraction)?;
    let mut stamp = RgbaImage::new(w, h);
    let height = (fraction.clamp(0., 1.) * size.0.min(size.1) as f32).max(1.);
    text(&mut stamp, (0., 0.), value, rgb, height)?;
    Ok(stamp)
}

fn layout(
    (w, h): Dimensions,
    (x, y): Pos,
    value: &str,
    height: f32,
    mut visit: impl FnMut(&FontRef, ab_glyph::Glyph),
) -> Result<Dimensions> {
    let db = legacy_fonts();
    let ids: Vec<_> = db.faces().filter(|face| face.index == 0).collect();
    let mut faces = ids.into_iter();
    let first = faces.next().context("未找到可用的系统字体")?.id;
    db.with_face_data(first, |data, _| -> Result<Dimensions> {
        let primary_font = FontRef::try_from_slice(data)?;
        let px = height.min(4096.);
        let primary = primary_font.as_scaled(px);
        let line_height = (primary.ascent() - primary.descent() + primary.line_gap()).max(px);
        let start_x = x * w as f32;
        let mut cursor = point(start_x, y * h as f32 + primary.ascent());
        let mut width = 0f32;
        for ch in value.chars() {
            if ch == '\r' {
                continue;
            }
            if ch == '\n' {
                width = width.max(cursor.x - start_x);
                cursor.x = start_x;
                cursor.y += line_height;
                if cursor.y - primary.ascent() >= h as f32 {
                    break;
                }
                continue;
            }
            if ch == '\t' {
                cursor.x += primary.h_advance(primary.glyph_id(' ')) * 4.;
                continue;
            }
            if cursor.x >= w as f32 {
                continue;
            }
            let mut place = |font: &FontRef| {
                let f = font.as_scaled(px);
                if f.glyph_id(ch).0 == 0 {
                    return false;
                }
                let mut glyph = f.scaled_glyph(ch);
                glyph.position = cursor;
                cursor.x += f.h_advance(glyph.id);
                visit(font, glyph);
                true
            };
            if !place(&primary_font)
                && !faces.clone().any(|face| {
                    db.with_face_data(face.id, |data, _| {
                        FontRef::try_from_slice(data).is_ok_and(|f| place(&f))
                    })
                    .unwrap_or(false)
                })
            {
                anyhow::bail!("当前字体不包含字符「{ch}」");
            }
        }
        let width = width.max(cursor.x - start_x);
        let height = cursor.y - primary.descent() - y * h as f32;
        Ok((
            (width.ceil() as u32).clamp(1, w),
            (height.ceil() as u32).clamp(1, h),
        ))
    })
    .context("无法映射系统字体")?
}
