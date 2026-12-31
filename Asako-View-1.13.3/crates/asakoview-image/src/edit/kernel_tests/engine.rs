//! 交互内核回归。旧公式、手工像素和公开渲染结果相互核对，不用新扫笔算法自身作金样。
use super::*;
use crate::edit::color::{ANCHORS, approximate_name, color_info};

fn legacy_mask(points: &[Point], brush: Brush, x: u32, y: u32) -> u8 {
    let r = brush.diameter_px as f64 * 0.5;
    let band = (0.5 + r * (1. - brush.hardness as f64)).max(1.);
    let p = (x as f64 + 0.5, y as f64 + 0.5);
    points
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            let a = points[i.saturating_sub(1)];
            let (a, b) = if a.1 <= b.1 { (a, b) } else { (b, a) };
            let v = ((r + 0.5 - segment_distance(p, a, b)) / band)
                .clamp(0., 1.)
                .min(2. * r);
            alpha(v as f32 * brush.opacity)
        })
        .max()
        .unwrap_or(0)
}

#[test]
fn incremental_8k_matches_old_capsule_and_reuses_preview() -> Result<()> {
    let s = flat(7680, 4320, [42, 21, 90, 167]);
    let path = [
        (4224.5, 2160.5),
        (4228.5, 2160.5),
        (4250.25, 2122.75),
        (4180.5, 2170.125),
        (4224.5, 2160.5),
    ];
    let roi = PixelRect::from((3900, 1850, 640, 600));
    for (hardness, opacity) in [(1., 1.), (0.5, 0.63)] {
        let brush = Brush {
            diameter_px: 512.,
            hardness,
            opacity,
        };
        let mut d = EditDocument::new(&s);
        let id = d.current()?.id();
        d.set_locked(id, false)?;
        d.mark(id, erase(vec![path[0]], 0.5))?;
        d.mark(id, paint(vec![path[2]], BLUE, 43.))?;
        let mut draft = d.clone();
        let mut live = LiveStroke::new(d.dimensions(), brush);
        let color = [208, 4, 70, 175];
        let mut before = SparseMask::default();
        for (i, &p) in path.iter().enumerate() {
            let dirty = live.push(p);
            live.update_preview(&d, &mut draft, id, Some(color), &dirty)?;
            let mut count = 0;
            for span in live.spans() {
                assert_eq!(span.x0 / BLOCK, (span.x1 - 1) / BLOCK);
                for x in span.x0..span.x1 {
                    assert!(live.mask.coverage(x, span.y) > before.coverage(x, span.y));
                    count += 1;
                }
            }
            if hardness == 1. && i == 1 {
                assert_eq!((count, dirty.len()), (2843, 5));
            }
            before = live.mask.clone();
        }
        let mut expected = d.clone();
        let mut mask = SparseMask::default();
        // 对照窗口完整包住全部胶囊，并检查没有额外块或漏掉的尾部。
        let mut expected_count = 0;
        for y in roi.y..roi.y + roi.h {
            for x in roi.x..roi.x + roi.w {
                let v = legacy_mask(&path, brush, x, y);
                assert_eq!(live.mask.coverage(x, y), v, "({x},{y})");
                expected_count += usize::from(v != 0);
            }
        }
        let actual_count: usize = live
            .mask
            .non_empty_tiles()
            .map(|(k, _)| {
                live.mask
                    .tile(k)
                    .unwrap()
                    .iter()
                    .filter(|&&v| v != 0)
                    .count()
            })
            .sum();
        assert_eq!(actual_count, expected_count);
        assert!(live.push(*path.last().unwrap()).is_empty() && live.spans().is_empty());
        let keys = live.commit(&mut d, id, Some(color))?;
        assert!(
            d.layer(id)?
                .raster()
                .changed_tiles(draft.layer(id)?.raster())
                .is_empty()
        );
        expected.mark(
            id,
            Mark::Paint(PaintStroke {
                points: path.to_vec(),
                color,
                brush,
            }),
        )?;
        let reference = render_region(&expected, &s, roi, LayerSet::All, || true)?;
        same(
            &reference,
            &render_region(&d, &s, roi, LayerSet::All, || true)?,
        );
        d.rebuild_tiles(id, &keys)?;
        same(
            &reference,
            &render_region(&d, &s, roi, LayerSet::All, || true)?,
        );
        // 传统独立 sweep 不能跳过尚未盖印的起点。
        mask.sweep(d.dimensions(), path[0], path[1], brush);
        assert_eq!(
            mask.coverage(4000, 2160),
            legacy_mask(&path[..2], brush, 4000, 2160)
        );
    }
    Ok(())
}

#[test]
fn cache_shrinks_overwrites_replays_and_empty_strokes() -> Result<()> {
    let s = flat(1100, 34, [0; 4]);
    let mut d = EditDocument::new(&s);
    let id = d.add("笔", LayerKind::Paint);
    for p in [(1.5, 2.5), (3.5, 2.5), (256.5, 5.5), (1050.5, 27.5)] {
        d.mark(id, paint(vec![p], RED, 1.))?;
        d.layer_bounds(id).unwrap();
    }
    let old = d.clone();
    assert_eq!(d.layer_bounds(id), Some(Rect::new(1., 2., 1050., 26.)));
    assert_eq!(d.hit_test_layer((250., 5.5), 7.), Some(id));
    assert_eq!(d.hit_test_layer((555., 4.), 1.), None);
    assert_eq!(d.hit_test_layer((555., 4.), 1e8), Some(id));
    Selection::rectangle(Rect::new(0., 0., 3., 6.)).delete(&mut d)?;
    assert_eq!(d.layer_bounds(id), Some(Rect::new(3., 2., 1048., 26.)));
    let mut e = LiveErase::new(&d, Brush::round(1.), EraseTarget::CurrentLayer)?;
    e.push((1050.5, 27.5))?;
    let mut d = e.finish().unwrap();
    assert_eq!(d.layer_bounds(id), Some(Rect::new(3., 2., 254., 4.)));
    d.rebuild_tiles(id, &[(0, 0), (4, 0)])?;
    assert_eq!(d.layer_bounds(id), Some(Rect::new(3., 2., 254., 4.)));
    d.move_paint(id, (6., 1.))?;
    assert_eq!(d.layer_bounds(id), Some(Rect::new(9., 3., 254., 4.)));
    assert_eq!(old.layer_bounds(id), Some(Rect::new(1., 2., 1050., 26.)));
    let n = d.layer(id)?.raster().marks().len();
    for (p, color) in [
        ((-100., -20.), Some(RED)),
        ((20., 5.), Some([9, 8, 7, 0])),
        ((21., 4.), None),
    ] {
        let mut live = LiveStroke::new(d.dimensions(), Brush::round(8.));
        let mut draft = d.clone();
        let keys = live.push(p);
        live.update_preview(&d, &mut draft, id, color, &keys)?;
        assert!(live.commit(&mut d, id, color)?.is_empty());
    }
    assert_eq!(d.layer(id)?.raster().marks().len(), n);
    Ok(())
}

#[test]
fn grid_guard_layer_proxies_and_filter_dependencies() -> Result<()> {
    let s = EditSource::from(pattern(800, 80));
    let mut d = EditDocument::new(&s);
    let id = d.add("活动层", LayerKind::Paint);
    d.mark(id, paint(vec![(255.5, 8.5)], BLUE, 1.))?;
    d.set_opacity(id, 0.5)?;
    let top = d.add("上层", LayerKind::Paint);
    d.mark(top, paint(vec![(500., 18.)], RED, 20.))?;
    let grid = TileGrid::new(256, 2)?;
    assert!(TileGrid::new(0, 1).is_err() && TileGrid::new(1, u32::MAX).is_err());
    let changes = grid.dirty_regions(&d, [(1, Rect::new(255., 8., 1., 1.))], 1.)?;
    assert_eq!(changes, [(0, 0, 256, 80).into(), (256, 0, 256, 80).into()]);
    let roi = (255, 8, 1, 1).into();
    let ids = [id];
    let raw = |set| render_region(&d, &s, roi, set, || true).unwrap()[(0, 0)].0;
    assert_eq!(raw(LayerSet::Raw(id)), BLUE);
    assert_eq!(raw(LayerSet::Only(&ids)), [30, 10, 230, 128]);
    assert_eq!(raw(LayerSet::Above(id)), [0; 4]);
    assert_eq!(raw(LayerSet::Below(id)), raw(LayerSet::Exclude(&ids)));
    assert!(!has_upper_dependency(&d, id, roi.rect())?);
    let fx = d.add(
        "马赛克",
        LayerKind::Effect(Effect {
            filter: Filter::Mosaic { block_px: 10 },
            mask: EffectMask::Ellipse(Rect::new(256., 7., 4., 4.)),
        }),
    );
    assert!(has_upper_dependency(&d, id, roi.rect())?);
    assert!(!has_upper_dependency(&d, id, Rect::new(249., 8., 1., 1.))?);
    d.mark(fx, erase(vec![(258., 9.)], 1.))?;
    // 直径 5 的抗锯齿边缘并未完全擦掉椭圆四角。
    assert!(has_upper_dependency(&d, id, roi.rect())?);
    d.mark(
        fx,
        Mark::Erase(EraseStroke {
            points: vec![(258., 9.)],
            brush: Brush::round(8.),
        }),
    )?;
    assert!(!has_upper_dependency(&d, id, roi.rect())?);
    let adj = d.add(
        "调色",
        LayerKind::Adjustment(Adjustment {
            hue_deg: 45,
            ..Default::default()
        }),
    );
    assert!(has_upper_dependency(&d, id, roi.rect())?);
    d.set_visible(adj, false)?;
    assert!(!has_upper_dependency(&d, id, roi.rect())?);
    d.composition.straighten_deg = 6.;
    let size = compose::scaled_size(d.composition.transform(d.dimensions())?.output_size, 0.75)?;
    let reference = try_render_tile(&d, &s, PixelRect::full(size), 0.75, || true)?;
    for grid in [grid, TileGrid::new(384, 3)?, TileGrid::default()] {
        let mut result = RgbaImage::new(size.0, size.1);
        for x in 0..size.0.div_ceil(grid.side()) {
            let GridTile {
                content: c,
                sample: t,
            } = grid.tile(size, (x, 0)).unwrap();
            let img = render_layers_tile(&d, &s, t, 0.75, LayerSet::All, || true)?;
            let inner = imageops::crop_imm(&img, c.x - t.x, c.y - t.y, c.w, c.h);
            imageops::replace(&mut result, &*inner, c.x as i64, c.y as i64);
        }
        same(&reference, &result);
    }
    Ok(())
}

#[test]
fn rotated_flipped_text_uses_local_frame_and_scales_eraser() -> Result<()> {
    let s = flat(420, 330, [0; 4]);
    let mut d = EditDocument::new(&s);
    let t = TextObject {
        position: (100., 110.),
        size_px: 20.,
        rotation_deg: -37.,
        text: "字 A".into(),
        wrap_width: Some(92.),
        ..Default::default()
    };
    let id = d.add("字", LayerKind::Text(t.clone()));
    let layout = d.layer(id)?.text_layout()?;
    assert_eq!(
        layout.quad(),
        layout
            .local_frame()
            .corners()
            .map(|p| layout.local_to_doc.map(p))
    );
    let (cx, cy) = layout.local_to_doc.map(layout.local_frame().center());
    assert!(layout.contains_local(cx, cy));
    assert!(!layout.contains_local(layout.bounds.x, layout.bounds.y));
    let p = layout.local_to_doc.map((12., 8.));
    d.mark(id, erase(vec![p], 1.))?;
    let next = TextObject {
        position: (260., 120.),
        size_px: 40.,
        rotation_deg: 90.,
        flip_vertical: true,
        ..t
    };
    d.replace_object(id, LayerKind::Text(next))?;
    let layer = d.layer(id)?;
    let Mark::Erase(e) = layer.raster().marks().next().unwrap() else {
        panic!()
    };
    assert_eq!(e.brush.diameter_px, 10.);
    assert!((e.points[0].0 - 276.).abs() < 1e-9 && (e.points[0].1 - 144.).abs() < 1e-9);
    assert_eq!(layer.raster().keep(276, 144), 0);
    assert_eq!(layer.raster().keep(p.0 as u32, p.1 as u32), 255);
    Ok(())
}

#[test]
fn hue_and_zero_degree_legacy_formula() -> Result<()> {
    let mut pixels = pattern(64, 40);
    pixels[(0, 0)] = Rgba([255, 0, 0, 131]);
    pixels[(1, 0)] = Rgba([21, 22, 23, 0]);
    pixels[(2, 0)] = Rgba([84, 84, 84, 255]);
    let s = EditSource::from(pixels.clone());
    let apply = |a, opacity| -> Result<RgbaImage> {
        let mut d = EditDocument::new(&s);
        let id = d.add("调色", LayerKind::Adjustment(a));
        d.set_opacity(id, opacity)?;
        render_document(&d, &s)
    };
    for (deg, rgb) in [
        (120, [0, 255, 0]),
        (-120, [0, 0, 255]),
        (-180, [0, 255, 255]),
        (180, [0, 255, 255]),
        (270, [0, 255, 255]),
    ] {
        let a = Adjustment {
            hue_deg: deg,
            ..Default::default()
        };
        let out = apply(a, 1.)?;
        assert_eq!(&out[(0, 0)].0[..3], &rgb);
        assert_eq!(out[(0, 0)][3], 131);
        assert_eq!(out[(1, 0)], pixels[(1, 0)]);
        assert_eq!(out[(2, 0)], pixels[(2, 0)]);
        assert_eq!(apply(a, 0.5)?[(0, 0)][0], 128);
    }
    let a = Adjustment {
        brightness: -11,
        contrast: 38,
        saturation: 51,
        temperature: 77,
        ..Default::default()
    };
    assert_eq!(a.hue_deg, 0);
    let got = apply(a, 0.43)?;
    for p in pixels.pixels_mut().filter(|p| p[3] > 0) {
        let gray = 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32;
        for (i, t) in [0.77 * 64., 0., -0.77 * 64.].into_iter().enumerate() {
            let src = p[i] as f32;
            let v = ((gray + (src - gray) * 1.51 - 127.5) * (1. / (1. - 0.38 * 0.99)) + 127.5
                - 0.11 * 255.
                + t)
                .clamp(0., 255.);
            p[i] = (src + (v - src) * 0.43).round() as u8;
        }
    }
    same(&pixels, &got);
    Ok(())
}

#[test]
fn color_values_names_and_transparency() {
    let red = color_info([255, 0, 0, 128]);
    assert_eq!((&*red.hex, &*red.hex_alpha), ("#FF0000", "#FF000080"));
    assert_eq!((red.name, red.alpha, red.alpha_percent), ("正红", 128, 50));
    assert_eq!(red.hsl, (Some(0), 100, 50));
    assert_eq!(red.hsv, (Some(0), 100, 100));
    assert_eq!(red.cmyk, [0, 100, 100, 0]);
    let black = color_info([0, 0, 0, 255]);
    assert_eq!(black.hsl, (None, 0, 0));
    assert_eq!(black.hsv, (None, 0, 0));
    assert_eq!(black.cmyk, [0, 0, 0, 100]);
    assert!(black.formatted()[2].starts_with('—'));
    assert_eq!(color_info([255; 4]).cmyk, [0; 4]);
    assert_eq!(color_info([128, 128, 128, 255]).hsl, (None, 0, 50));
    assert_eq!(color_info([255, 0, 1, 255]).hsl.0, Some(0));
    for (value, key) in [
        (0, "纯黑"),
        (25, "炭黑"),
        (65, "深灰"),
        (128, "中灰"),
        (195, "浅灰"),
        (235, "银白"),
        (255, "纯白"),
    ] {
        assert_eq!(approximate_name([value, value, value, 255]), key);
    }
    assert_eq!(approximate_name([1, 2, 3, 0]), "透明");
    assert_eq!(approximate_name([134, 204, 234, 16]), "天蓝");
    assert!(ANCHORS.len() >= 80);
    for &(name, rgb) in ANCHORS {
        let [_, r, g, b] = rgb.to_be_bytes();
        assert_eq!(approximate_name([r, g, b, 255]), name);
    }
}

#[test]
fn roi_odd_even_edges_and_merged_filters() -> Result<()> {
    let s = EditSource::from(pattern(312, 41));
    let mut d = EditDocument::new(&s);
    d.add(
        "马赛克",
        LayerKind::Effect(Effect {
            filter: Filter::Mosaic { block_px: 7 },
            mask: EffectMask::Rectangle(Rect::canvas(d.size)),
        }),
    );
    for (x, y, side) in [(0, 0, 11), (311, 40, 32), (256, 20, 11)] {
        for merged in [true, false] {
            let r = sample_region(&d, &s, x, y, side, merged)?.unwrap();
            assert_eq!(r.get(side / 2, side / 2), Some(r.center));
            assert_eq!(r.get(side, side), None);
            for (i, j) in [(0, 0), (side - 1, side - 1), (side / 2, side / 2)] {
                let (u, v) = (r.origin.0 + i as i64, r.origin.1 + j as i64);
                assert_eq!(
                    r.get(i, j),
                    sample_pixel(&d, &s, u as u32, v as u32, merged)
                );
            }
        }
    }
    for (x, y) in [(-1, 0), (312, 10), (11, 41), (0, i64::MIN)] {
        assert!(sample_region(&d, &s, x, y, 11, true)?.is_none());
    }
    assert!(sample_region(&d, &s, 0, 0, 0, false).is_err());
    assert!(sample_region(&d, &s, 0, 0, u32::MAX, true).is_err());
    Ok(())
}

#[test]
fn object_a8_matches_stacked_alpha_and_old_erasure() -> Result<()> {
    let s = flat(512, 256, [0; 4]);
    let mut d = EditDocument::from_layers(&s, []);
    let mut shape = Shape::new(
        ShapeKind::Ellipse,
        (172., 4.),
        (384., 172.),
        [70, 90, 233, 187],
        25.,
    );
    shape.fill = Some([10, 20, 30, 123]);
    let id = d.add("双层透明", LayerKind::Shape(shape));
    let text = d.add(
        "字",
        LayerKind::Text(TextObject {
            position: (220., 66.),
            size_px: 53.,
            text: "A字".into(),
            rotation_deg: 17.,
            ..Default::default()
        }),
    );
    for id in [id, text] {
        d.set_opacity(id, 0.57)?;
        d.mark(id, erase(vec![(202., 38.), (330., 129.)], 0.58))?;
        for key in [(0, 0), (1, 0)] {
            let a = compose::object_alpha(d.layer(id)?, key)?;
            let img = render_region(
                &d,
                &s,
                (key.0 * BLOCK, 0, BLOCK, BLOCK).into(),
                LayerSet::Only(&[id]),
                || true,
            )?;
            assert!(a.iter().zip(img.pixels()).all(|(&v, p)| v == p[3]));
        }
    }
    Ok(())
}

#[test]
fn commit_with_unpreviewed_tail_or_replaced_public_mask() -> Result<()> {
    let s = flat(540, 32, [0; 4]);
    let mut d = EditDocument::new(&s);
    let id = d.add("绘制", LayerKind::Paint);
    let mut draft = d.clone();
    let mut live = LiveStroke::new(d.size, Brush::round(2.));
    let keys = live.push((15.5, 5.5));
    live.update_preview(&d, &mut draft, id, Some(RED), &keys)?;
    live.push((512.5, 5.5));
    live.commit(&mut d, id, Some(RED))?;
    assert_eq!(pixel(&d, &s, 512, 5), RED);
    let mut draft = d.clone();
    let mut live = LiveStroke::new(d.size, Brush::round(4.));
    let keys = live.push((77., 10.));
    live.update_preview(&d, &mut draft, id, Some(BLUE), &keys)?;
    live.mask = SparseMask::default();
    assert!(live.commit(&mut d, id, Some(BLUE))?.is_empty());
    assert_eq!(pixel(&d, &s, 77, 10), [0; 4]);
    Ok(())
}
