//! 独立对照：整幅一次请求、常规 768 输出、跨网格小窗必须逐像素相同。
//! 所有断言使用公开编辑入口，避免只验证内部缓存而漏掉最终编码/投影。
use super::{
    batch_recipe::SkipReason,
    compose::{PixelRect, dirty_tiles},
    doc::*,
    geometry::*,
    raster::*,
    selection::*,
    typography::*,
    *,
};
use std::{sync::Arc, time::Instant};

mod engine;
mod interactive;
mod regions;

const RED: [u8; 4] = [230, 10, 30, 255];
const BLUE: [u8; 4] = [30, 10, 230, 255];
fn flat(w: u32, h: u32, c: [u8; 4]) -> EditSource {
    RgbaImage::from_pixel(w, h, Rgba(c)).into()
}
fn pattern(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        Rgba([x as u8, (x * y) as u8, (x + y) as u8, (x ^ y) as u8])
    })
}
fn paint(points: Vec<Point>, color: [u8; 4], diameter: f32) -> Mark {
    Mark::Paint(PaintStroke {
        points,
        color,
        brush: Brush::round(diameter),
    })
}
fn erase(points: Vec<Point>, opacity: f32) -> Mark {
    Mark::Erase(EraseStroke {
        points,
        brush: Brush {
            opacity,
            ..Brush::round(5.)
        },
    })
}
fn pixel(d: &EditDocument, s: &EditSource, x: u32, y: u32) -> [u8; 4] {
    sample_pixel(d, s, x, y, true).unwrap()
}
fn same(a: &RgbaImage, b: &RgbaImage) {
    assert_eq!(a.dimensions(), b.dimensions());
    if let Some((x, y, p)) = a.enumerate_pixels().find(|(x, y, p)| **p != b[(*x, *y)]) {
        panic!("首个像素差异 ({x},{y}): {p:?} != {:?}", b[(x, y)]);
    }
}

#[test]
fn sparse_4k_five_layers_and_history() -> Result<()> {
    let source = flat(3840, 2160, [10, 10, 10, 255]);
    let mut doc = EditDocument::new(&source);
    let ids = [0, 1, 2, 3].map(|i| doc.add(i.to_string(), LayerKind::Paint));
    assert_eq!(doc.pixel_bytes(), 0);
    let start = Instant::now();
    let mut keys = vec![];
    for (i, id) in ids.iter().enumerate() {
        keys = doc.mark(
            *id,
            paint(
                vec![(50., 90.), (189., 180.)],
                if i == 3 { BLUE } else { RED },
                12.,
            ),
        )?;
    }
    let draw = start.elapsed();
    assert_eq!(doc.pixel_bytes(), 4 * 256 * 256 * 4);
    let dirty = dirty_tiles(&doc, ids[3], &keys, 1.)?;
    assert_eq!(dirty.len(), 1);
    let mut times = vec![];
    for _ in 0..7 {
        let start = Instant::now();
        let img = try_render_tile(&doc, &source, dirty[0], 1., || true)?;
        times.push(start.elapsed());
        assert_eq!(img[(50, 90)].0, BLUE);
    }
    times.sort();
    println!(
        "4K 原图 + 4 绘制层：缓存 {} B；4 笔 {draw:?}，脏块 {}，768px 中位数 {:?}（7 次）",
        doc.pixel_bytes(),
        dirty.len(),
        times[3]
    );
    doc.set_visible(ids[3], false)?;
    assert_eq!(pixel(&doc, &source, 50, 90), RED);
    doc.set_visible(ids[3], true)?;
    doc.set_opacity(ids[3], 0.5)?;
    let c = pixel(&doc, &source, 50, 90);
    assert!((129..=131).contains(&c[0]) && (129..=131).contains(&c[2]));
    doc.reorder(ids[3], 1)?;
    assert_eq!(pixel(&doc, &source, 50, 90), RED);
    let mut history = EditHistory::new(doc);
    let id = history.transaction(|d| {
        let id = d.duplicate(ids[2])?;
        d.rename(id, "副本")?;
        d.set_locked(id, true)?;
        Ok(id)
    })?;
    assert!(history.is_dirty());
    history.mark_saved();
    assert!(
        history
            .transaction(|d| {
                d.set_visible(id, false)?;
                d.delete(id)
            })
            .is_err()
    );
    assert!(history.document().layer(id)?.visible());
    assert!(history.undo());
    assert!(history.document().layer(id).is_err());
    assert!(history.redo());
    assert!(!history.is_dirty());
    assert!(history.undo());
    history.transaction(|d| d.delete(ids[1]))?;
    assert!(!history.can_redo() && history.is_dirty());
    Ok(())
}

#[test]
fn eraser_destination_out_repaint_rebuild_and_hit() -> Result<()> {
    let s = flat(560, 100, [0; 4]);
    let mut d = EditDocument::new(&s);
    let id = d.add("墨迹", LayerKind::Paint);
    let p = (255.5, 45.5);
    let keys = d.mark(id, paint(vec![(12., 45.5), (540., 45.5)], RED, 14.))?;
    assert_eq!(keys.len(), 3);
    let mut live = LiveStroke::new(
        d.dimensions(),
        Brush {
            opacity: 0.5,
            ..Brush::round(5.)
        },
    );
    let mut draft = d.clone();
    let dirty = live.push(p);
    assert_eq!(dirty.len(), 2);
    live.update_preview(&d, &mut draft, id, None, &dirty)?;
    let dirty = live.push((260.5, 45.5));
    live.update_preview(&d, &mut draft, id, None, &dirty)?;
    assert_eq!(pixel(&draft, &s, 255, 45), [230, 10, 30, 127]);
    assert_eq!(pixel(&d, &s, 255, 45), RED);
    assert!(live.push(p).is_empty());
    let dirty = live.commit(&mut d, id, None)?;
    same(&render_document(&draft, &s)?, &render_document(&d, &s)?);
    assert_eq!(pixel(&d, &s, 255, 45), [230, 10, 30, 127]);
    assert_eq!(pixel(&d, &s, 11, 45), RED);
    d.mark(id, erase(vec![p], 1.))?;
    assert_eq!(pixel(&d, &s, 255, 45)[3], 0);
    d.mark(id, paint(vec![p], BLUE, 3.))?;
    d.rebuild_tiles(id, &dirty)?;
    assert_eq!(pixel(&d, &s, 255, 45), BLUE);
    let mut history = EditHistory::new(d);
    assert!(history.transaction(|d| d.delete_stroke_at(p, 0.))?);
    assert_eq!(pixel(history.document(), &s, 255, 45)[3], 0);
    assert!(history.undo());
    assert_eq!(pixel(history.document(), &s, 255, 45), BLUE);
    let mut mask = SparseMask::default();
    mask.sweep(
        (40, 40),
        (10.5, 10.5),
        (20.5, 10.5),
        Brush {
            diameter_px: 10.,
            hardness: 0.,
            opacity: 1.,
        },
    );
    assert!(mask.coverage(15, 10) > mask.coverage(15, 13) && mask.coverage(15, 13) > 0);
    Ok(())
}

#[test]
fn background_masks_bitmap_and_selection_transactions() -> Result<()> {
    let s = flat(80, 60, RED);
    let mut d = EditDocument::new(&s);
    let bg = d.current()?.id();
    let sel = Selection::rectangle(Rect::new(4., 6., 8., 10.));
    assert!(sel.delete(&mut d).is_err());
    d.set_locked(bg, false)?;
    d.mark(bg, erase(vec![(5.5, 6.5)], 0.5))?;
    assert_eq!(d.pixel_bytes(), 256 * 256);
    assert_eq!(pixel(&d, &s, 5, 6), [230, 10, 30, 127]);
    assert_eq!(sample_pixel(&d, &s, 5, 6, false), Some(RED));
    let layer = d.add("笔", LayerKind::Paint);
    sel.fill(&mut d, BLUE, 1.)?;
    let mut f = sel.float(&d, &s)?;
    f.delta = (22, 8);
    let preview = f.preview(&d)?;
    assert_eq!(pixel(&preview, &s, 9, 8), RED);
    assert_eq!(pixel(&preview, &s, 31, 16), BLUE);
    assert_eq!(pixel(&d, &s, 9, 8), BLUE);
    f.commit(&mut d)?;
    assert_eq!(pixel(&d, &s, 31, 16), BLUE);
    let area = f.area().translated(-2., -2.);
    let spot = area.copy(&d, &s, Sample::Current)?;
    assert_eq!(spot.bounds(), Rect::new(26., 14., 6., 8.));
    assert_eq!(area.copy(&d, &s, Sample::Merged)?.bounds(), area.rect);
    let copy = f
        .area()
        .copy_to_layer(&mut d, &s, Sample::Current, "框选")?;
    d.set_visible(layer, false)?;
    d.mark(copy, erase(vec![(30.5, 19.5)], 1.))?;
    d.move_bitmap(copy, (-100, -100))?;
    d.move_bitmap(copy, (12, 12))?;
    assert_eq!(pixel(&d, &s, 16, 17), RED);
    assert_eq!(pixel(&d, &s, 12, 12), BLUE);
    d.select(bg)?;
    let oval = Selection::ellipse(Rect::new(38., 12., 20., 24.));
    oval.delete(&mut d)?;
    assert_eq!(pixel(&d, &s, 48, 24)[3], 0);
    assert_eq!(pixel(&d, &s, 38, 12), RED);
    oval.fill(&mut d, BLUE, 0.5)?;
    assert_eq!(pixel(&d, &s, 48, 24), [30, 10, 230, 128]);
    let mut floating = oval.float(&d, &s)?;
    floating.delta = (20, 0);
    floating.commit(&mut d)?;
    assert_eq!(pixel(&d, &s, 48, 24)[3], 0);
    let bitmap = floating
        .area()
        .copy_to_layer(&mut d, &s, Sample::Current, "椭圆")?;
    assert!(matches!(d.layer(bitmap)?.kind(), LayerKind::Bitmap(_)));
    d.composition.rotation_deg = 90.;
    oval.crop(&mut d)?;
    assert_eq!(render_document(&d, &s)?.dimensions(), (24, 20));
    d.composition.crop = None;
    assert_eq!(render_document(&d, &s)?.dimensions(), (60, 80));
    Ok(())
}

#[test]
fn inscribed_corners_and_right_angles() -> Result<()> {
    for size in [(641, 380), (38, 200), (15, 15)] {
        for deg in 0..=360 {
            for ratio in [
                CropAspect::Free,
                CropAspect::Square,
                CropAspect::SixteenNine,
                CropAspect::Custom(7., 9.),
            ] {
                let mut c = Composition {
                    rotation_deg: deg as f64,
                    auto_inscribe: true,
                    aspect: ratio,
                    flip_horizontal: deg % 3 == 0,
                    ..Default::default()
                };
                let (m, expanded) = c.expanded(size)?;
                if deg % 2 == 1 {
                    let (x, y) = m.map((size.0 as f64 * 0.26, size.1 as f64 * 0.67));
                    c.crop = Some(Rect::new(x - 50., y - 20., 100., 40.));
                }
                let t = c.transform(size)?;
                assert_eq!(t.expanded_size, expanded);
                if let Some(r) = ratio.ratio() {
                    assert!((t.crop.w / t.crop.h - r).abs() < 1e-8);
                }
                for p in t.crop.corners() {
                    let (x, y) = t.expanded.inverse().map(p);
                    assert!(
                        x >= -1e-8
                            && y >= -1e-8
                            && x <= size.0 as f64 + 1e-8
                            && y <= size.1 as f64 + 1e-8
                    );
                }
                let p = (15., 10.);
                let q = t.inverse.map(t.forward.map(p));
                assert!((p.0 - q.0).abs() + (p.1 - q.1).abs() < 1e-8);
            }
        }
    }
    let s = flat(87, 45, RED);
    let mut d = EditDocument::new(&s);
    for angle in [-45., -37., -0.1, 0., 29., 44.99, 45.] {
        d.composition = Composition {
            rotation_deg: 270.,
            straighten_deg: angle,
            auto_inscribe: true,
            sampling: Sampling::Bicubic,
            ..Default::default()
        };
        assert!(render_document(&d, &s)?.pixels().all(|p| p.0 == RED));
    }
    let original = pattern(41, 28);
    let s = EditSource::from(original.clone());
    for turn in 0..4 {
        for flip in [true, false] {
            let mut d = EditDocument::new(&s);
            d.composition.rotation_deg = turn as f64 * 90.;
            d.composition.flip_vertical = flip;
            let expected = crate::rotate(
                if flip {
                    imageops::flip_vertical(&original)
                } else {
                    original.clone()
                },
                turn,
            );
            same(&render_document(&d, &s)?, &expected);
        }
    }
    Ok(())
}

#[test]
fn handles_grid_and_crop_constraints() {
    let r = Rect::new(20., 30., 100., 60.);
    for (i, handle) in [
        Handle::TopLeft,
        Handle::Top,
        Handle::TopRight,
        Handle::Right,
        Handle::BottomRight,
        Handle::Bottom,
        Handle::BottomLeft,
        Handle::Left,
    ]
    .into_iter()
    .enumerate()
    {
        let (x, y) = r.handles()[i];
        let a = drag_handle(r, handle, (x + 4., y + 3.), CropAspect::FourThree, false);
        let fixed = (i + 4) % 8;
        assert_eq!(r.handles()[fixed], a.handles()[fixed]);
        assert!((a.w / a.h - 4. / 3.).abs() < 1e-9);
        let b = drag_handle(r, handle, (x - 9., y + 16.), CropAspect::Free, true);
        assert!((b.w / b.h - r.w / r.h).abs() < 1e-9);
    }
    assert_eq!(r.thirds()[2][0], (20., 50.));
}

#[cfg(windows)]
#[test]
fn typography_utf8_weight_fallback_caret_wrap_and_raster() -> Result<()> {
    let mut t = TextObject {
        text: "朝子 Asako & <★>\n字体\tA\ne\u{301}\n\n".into(),
        family: "Arial".into(),
        position: (24., 5.),
        size_px: 24.,
        rotation_deg: 9.,
        ..Default::default()
    };
    let layout = TextLayout::new(&t)?;
    assert_eq!(layout.lines.len(), 5);
    let line = &layout.lines[0];
    assert!(line.baseline > 0.);
    assert_eq!(line.clusters[0].bytes, 0..3);
    let font = line.clusters[3].font;
    assert_ne!(font, line.clusters[0].font);
    for l in &layout.lines {
        for c in &l.clusters {
            assert!(t.text.is_char_boundary(c.bytes.start) && t.text.is_char_boundary(c.bytes.end));
            let (x, y) = layout
                .local_to_doc
                .map((c.rect.x + c.rect.w * 0.25, c.rect.center().1));
            assert_eq!(layout.hit_test(x, y), c.bytes.start);
        }
    }
    assert_eq!(
        layout.selection_rects(3..t.text.find('体').unwrap()).len(),
        2
    );
    assert_eq!(layout.caret_rect(t.text.len()).y, 120.);
    assert_eq!(layout.lines[2].clusters.len(), 1);
    let mut image = RgbaImage::new(600, 300);
    layout.rasterize(&mut image, (0., 0.), 2.)?;
    assert!(image.pixels().filter(|p| p[3] > 0).count() > 300);
    t.weight = 700;
    t.wrap_width = Some(83.);
    t.align = Alignment::Right;
    let bold = TextLayout::new(&t)?;
    assert!(bold.lines.len() > layout.lines.len());
    assert_ne!(bold.lines[0].clusters[3].font, font);
    let white = TextLayout::new(&TextObject {
        text: "   ".into(),
        ..Default::default()
    })?;
    assert_eq!(white.lines[0].clusters.len(), 3);
    Ok(())
}

#[test]
fn tiled_composition_with_stacked_effects_and_rotation() -> Result<()> {
    let s = EditSource::from(pattern(902, 95));
    let mut d = EditDocument::new(&s);
    let id = d.add("笔", LayerKind::Paint);
    let keys = d.mark(id, paint(vec![(748., 5.), (765., 82.)], BLUE, 4.))?;
    d.add(
        "箭头",
        LayerKind::Shape(Shape::new(
            ShapeKind::Arrow,
            (675., 65.),
            (838., 28.),
            RED,
            4.75,
        )),
    );
    d.add(
        "马赛克",
        LayerKind::Effect(Effect {
            mask: EffectMask::Rectangle(Rect::new(500.3, 4., 399., 84.)),
            filter: Filter::Mosaic { block_px: 17 },
        }),
    );
    d.add(
        "模糊",
        LayerKind::Effect(Effect {
            mask: EffectMask::Ellipse(Rect::new(685., 3., 170., 90.)),
            filter: Filter::Gaussian { sigma_px: 3.2 },
        }),
    );
    let mut mask = SparseMask::default();
    mask.sweep(d.dimensions(), (510., 43.), (840., 51.), Brush::round(44.));
    d.add(
        "笔刷模糊",
        LayerKind::Effect(Effect {
            mask: EffectMask::Brush(Arc::new(mask)),
            filter: Filter::Gaussian { sigma_px: 11. },
        }),
    );
    #[cfg(windows)]
    d.add(
        "文字",
        LayerKind::Text(TextObject {
            text: "全分辨率 Asako".into(),
            size_px: 22.,
            position: (704., 12.),
            color: [255; 4],
            ..Default::default()
        }),
    );
    assert_eq!(dirty_tiles(&d, id, &keys, 1.)?.len(), 2);
    for angle in [0., 8.25] {
        d.composition.rotation_deg = angle;
        d.composition.sampling = Sampling::Bicubic;
        let size = d.composition.transform(d.dimensions())?.output_size;
        let reference = try_render_tile(&d, &s, PixelRect::full(size), 1., || true)?;
        same(&reference, &render_document(&d, &s)?);
        for (x, y, w, h) in [
            (725, 27, 97, 53),
            (767, 41, 3, 4),
            (529, 17, 112, 28),
            (899, 41, 3, 8),
        ] {
            let tile = try_render_tile(&d, &s, (x, y, w, h), 1., || true)?;
            same(
                &tile,
                &imageops::crop_imm(&reference, x, y, w, h).to_image(),
            );
        }
    }
    d.composition.rotation_deg = 0.;
    for x in [510, 567, 746, 767, 768, 779] {
        assert_eq!(
            pixel(&d, &s, x, 36),
            render_tile(&d, &s, (450, 0, 400, 95), 1., || true)[(x - 450, 36)].0
        );
    }
    assert!(try_render_tile(&d, &s, (0, 0, 10, 10), 1., || false).is_err());
    Ok(())
}

#[test]
fn effect_reads_lower_layers_and_adjustment_preserves_alpha() -> Result<()> {
    let s = flat(64, 40, [0, 0, 0, 255]);
    let mut d = EditDocument::new(&s);
    let id = d.add(
        "遮挡",
        LayerKind::Shape(Shape::new(
            ShapeKind::Cover,
            (12., 12.),
            (16., 16.),
            [255; 4],
            1.,
        )),
    );
    d.add(
        "效果",
        LayerKind::Effect(Effect {
            filter: Filter::Mosaic { block_px: 8 },
            mask: EffectMask::Rectangle(Rect::new(0., 0., 64., 40.)),
        }),
    );
    assert_eq!(pixel(&d, &s, 14, 14), [63, 63, 63, 255]);
    d.reorder(id, 2)?;
    assert_eq!(pixel(&d, &s, 14, 14), [255; 4]);
    assert!(d.delete_stroke_at((14., 14.), 0.)?);
    assert_eq!(pixel(&d, &s, 14, 14), [0, 0, 0, 255]);
    let s = flat(8, 7, [80, 90, 200, 160]);
    let apply = |a| {
        let mut d = EditDocument::new(&s);
        d.add("调色", LayerKind::Adjustment(a));
        pixel(&d, &s, 1, 1)
    };
    assert_eq!(
        apply(Adjustment {
            brightness: 100,
            ..Default::default()
        }),
        [255, 255, 255, 160]
    );
    assert_eq!(
        apply(Adjustment {
            contrast: -100,
            ..Default::default()
        }),
        [128, 128, 128, 160]
    );
    let gray = apply(Adjustment {
        saturation: -100,
        ..Default::default()
    });
    assert!(gray[0] == gray[1] && gray[1] == gray[2] && gray[3] == 160);
    assert_eq!(
        apply(Adjustment {
            temperature: 100,
            ..Default::default()
        }),
        [144, 90, 136, 160]
    );
    Ok(())
}

#[test]
fn objects_border_and_zoom_preserve_straight_color() -> Result<()> {
    let s = flat(800, 400, [18, 28, 42, 255]);
    let mut d = EditDocument::new(&s);
    let mut border = Shape::new(
        ShapeKind::InnerBorder,
        (0., 0.),
        (800., 400.),
        [95, 210, 220, 255],
        3.,
    );
    border.inset_px = 11.;
    d.add("边框", LayerKind::Shape(border));
    for (kind, start, end) in [
        (ShapeKind::Rectangle, (40., 50.), (365., 310.)),
        (ShapeKind::Ellipse, (82., 72.), (342., 248.)),
        (ShapeKind::Line, (54., 290.), (298., 272.)),
        (ShapeKind::Arrow, (315., 274.), (511., 160.)),
    ] {
        let mut shape = Shape::new(kind, start, end, [252, 168, 95, 255], 5.5);
        if kind == ShapeKind::Ellipse {
            shape.fill = Some([42, 145, 170, 165]);
        }
        d.add("形状", LayerKind::Shape(shape));
    }
    #[cfg(windows)]
    d.add(
        "标题",
        LayerKind::Text(TextObject {
            text: "朝子 Asako\n原位编辑 · 1:1".into(),
            family: "Arial".into(),
            size_px: 30.5,
            weight: 700,
            position: (536., 131.),
            color: [250, 255, 255, 255],
            ..Default::default()
        }),
    );
    let image = render_document(&d, &s)?;
    assert_eq!(image[(700, 12)].0, [95, 210, 220, 255]);
    assert_eq!(image[(700, 32)].0, [18, 28, 42, 255]);
    assert_ne!(image[(195, 152)].0, [18, 28, 42, 255]);
    assert!(!d.delete_stroke_at((180., 339.), 0.)?);
    let tiny = flat(3, 5, RED);
    let size = compose::scaled_size(tiny.dimensions(), 0.4)?;
    let small = try_render_tile(
        &EditDocument::new(&tiny),
        &tiny,
        PixelRect::full(size),
        0.4,
        || true,
    )?;
    assert!(small.pixels().all(|p| p.0 == RED));
    let mut i = RgbaImage::from_pixel(2, 1, Rgba([0, 255, 0, 0]));
    i[(0, 0)] = Rgba(RED);
    let s = EditSource::from(i);
    let d = EditDocument::new(&s);
    let p = render_tile(&d, &s, (0, 0, 4, 2), 2., || true);
    assert_eq!(&p[(2, 0)].0[..3], &RED[..3]);
    assert!((1..255).contains(&p[(2, 0)][3]));
    Ok(())
}

#[test]
fn legacy_upgrade_and_batch_geometry() -> Result<()> {
    let s = EditSource::from(pattern(93, 61));
    let ops = [
        Op::Crop([(0.2, 0.1), (0.8, 0.7)]),
        Op::Clockwise,
        Op::FlipHorizontal,
        Op::Crop([(0., 0.4), (0.7, 0.8)]),
        Op::CounterClockwise,
        Op::FlipVertical,
    ];
    let d = EditDocument::from_ops(&s, &ops)?;
    same(&render(pattern(93, 61), &ops)?, &render_document(&d, &s)?);
    let s = flat(100, 50, BLUE);
    let mut d = EditDocument::from_ops(
        &s,
        &[
            Op::Stroke(vec![(0.25, 0.5)], 0xff0000, 0.1),
            Op::Rectangle([(0.1, 0.1), (0.6, 0.6)], 0x0000ff, 0.06),
            Op::Text((0.3, 0.2), "字".into(), 0, 0.2),
        ],
    )?;
    let text = d.current()?.id();
    d.set_visible(text, false)?;
    d.select(d.layers()[1].id())?;
    let selection = Selection::rectangle(Rect::new(20., 20., 10., 10.));
    let mut f = selection.float(&d, &s)?;
    f.delta = (20, 0);
    f.commit(&mut d)?;
    selection.copy_to_layer(&mut d, &s, Sample::Merged, "局部")?;
    d.composition.crop = Some(Rect::new(10., 10., 60., 30.));
    let target = flat(300, 100, RED);
    let batch = d.apply_to_target(&target, (300, 100))?;
    assert_eq!(batch.skipped.len(), 2);
    assert_eq!(batch.skipped[0].reason, SkipReason::LocalMove);
    assert_eq!(batch.skipped[1].reason, SkipReason::LocalBitmap);
    let out = batch.document;
    assert_eq!(out.layers().len(), 4);
    assert_eq!(out.composition.crop, Some(Rect::new(30., 20., 180., 60.)));
    assert!(matches!(&out.layers()[3].kind(),LayerKind::Text(t) if t.size_px==20.));
    assert!(!out.layer(text)?.visible());
    assert_eq!(pixel(&out, &target, 75, 50), [255, 0, 0, 255]);
    assert_eq!(pixel(&out, &target, 1, 1), RED);
    d.composition.aspect = CropAspect::ThreeTwo;
    d.composition.rotation_deg = 90.;
    d.composition.straighten_deg = 17.;
    let mapped = d
        .to_batch_recipe()
        .apply_to_target(&target, (300, 100))?
        .document;
    let crop = mapped.composition.transform(mapped.dimensions())?.crop;
    assert!((crop.w / crop.h - 1.5).abs() < 1e-8);
    assert_eq!(mapped.composition.straighten_deg, 17.);
    assert!(d.apply_to_target(&target, (1, 1)).is_err());
    Ok(())
}

#[test]
fn full_proof_export_and_allocation_guards() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let s = EditSource::from(pattern(3239, 57));
    let mut d = EditDocument::new(&s);
    let id = d.add("绘制", LayerKind::Paint);
    d.mark(id, paint(vec![(2501., 14.), (3000., 38.)], RED, 7.))?;
    for (format, quality) in [
        (Format::Png, None),
        (Format::Jpeg, Some(75)),
        (Format::WebP, Some(80)),
    ] {
        let enc = Encoding { format, quality };
        let (proof, len) = proof_document_full(&d, &s, enc)?;
        let path = export_document(&d, &s, &tmp.path().join(format.extension()), enc)?;
        assert_eq!(len, path.metadata()?.len());
        assert_eq!(proof.dimensions(), (3239, 57));
        same(&proof, &image::open(&path)?.into_rgba8());
        if format == Format::Png {
            same(&proof, &render_document(&d, &s)?);
            let stamp = SourceStamp::read(&path)?;
            let reopened = EditSource::open(&path, stamp)?;
            assert_eq!(reopened.dimensions(), proof.dimensions());
            pattern(3, 3).save(&path)?;
            assert!(EditSource::open(&path, stamp).is_err());
        }
        assert!(export_document(&d, &s, &path, enc).is_err());
    }
    d.composition.crop = Some(Rect::new(0., 0., 20000., 1.));
    assert!(
        proof_document_full(
            &d,
            &s,
            Encoding {
                format: Format::WebP,
                quality: None
            }
        )
        .is_err()
    );
    d.composition.crop = Some(Rect::new(0., 0., 65536., 65536.));
    assert!(render_document(&d, &s).is_err());
    Ok(())
}

#[test]
fn pyramid_reads_original_level_even_with_spill() -> Result<()> {
    let original = pattern(2531, 57);
    let mut info = crate::DisplaySource::default();
    info.budget.pyramid_bytes = 0;
    let overview = crate::Pyramid::build(
        &mut info,
        original.dimensions(),
        image::metadata::Orientation::NoTransforms,
        &|| true,
        |top, strip| {
            let from = (top * original.width() * 4) as usize;
            let n = strip.as_raw().len();
            strip
                .as_mut()
                .copy_from_slice(&original.as_raw()[from..from + n]);
            Ok(())
        },
    )?;
    let s = EditSource::from(info.pyramid.unwrap());
    assert!(overview.width() < s.dimensions().0);
    let d = EditDocument::new(&s);
    same(&original, &render_document(&d, &s)?);
    Ok(())
}
