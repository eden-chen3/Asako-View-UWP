//! 以像素、真实排版和历史栈为准，不用“已有一条轨迹”替代对最终画面的检查。
use super::*;

fn stripes(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        Rgba([(x % 2 * 240) as u8, (y % 2 * 220) as u8, 40, 255])
    })
}
fn cover(d: &mut EditDocument, start: Point, end: Point) -> LayerId {
    d.add(
        "实色",
        LayerKind::Shape(Shape::new(ShapeKind::Cover, start, end, RED, 1.)),
    )
}
fn only(d: &EditDocument, s: &EditSource, id: LayerId) -> Result<RgbaImage> {
    compose::read_document(d, s, PixelRect::full(d.dimensions()), Some(id), &|| true)
}
fn brush_mask(d: &EditDocument, id: LayerId) -> &SparseMask {
    let LayerKind::Effect(Effect {
        mask: EffectMask::Brush(mask),
        ..
    }) = d.layer(id).unwrap().kind()
    else {
        panic!("应为 A8 画笔效果层")
    };
    mask
}

#[test]
fn erase_all_layers_preview_restore_and_single_undo() -> Result<()> {
    let pixels = stripes(540, 100);
    let s = EditSource::from(pixels.clone());
    let mut d = EditDocument::new(&s);
    let bg = d.current()?.id();
    d.set_locked(bg, false)?;
    let ink = d.add("墨迹", LayerKind::Paint);
    let shape = cover(&mut d, (10., 5.), (160., 95.));
    let text = d.add(
        "标题",
        LayerKind::Text(TextObject {
            text: "HHH".into(),
            position: (30., 10.),
            size_px: 48.,
            color: [255; 4],
            ..Default::default()
        }),
    );
    let stamp = d.add(
        "贴图",
        LayerKind::Bitmap(
            Bitmap::new(RgbaImage::from_pixel(40, 100, Rgba(BLUE)), (180, 0)).unwrap(),
        ),
    );
    let fx = d.add(
        "马赛克",
        LayerKind::Effect(Effect {
            filter: Filter::Mosaic { block_px: 8 },
            mask: EffectMask::Rectangle(Rect::canvas(d.dimensions())),
        }),
    );
    assert_eq!(
        d.layer(text)?.pixel_bytes() + d.layer(shape)?.pixel_bytes() + d.layer(fx)?.pixel_bytes(),
        0
    );

    // 不依赖系统字体的具体字形，在真实字干内找一个不透明像素，再让下面的墨迹穿过它。
    let glyphs = only(&d, &s, text)?;
    let (gx, gy, _) = glyphs
        .enumerate_pixels()
        .find(|(_, _, p)| p[3] == 255)
        .unwrap();
    let y = gy as f64 + 0.5;
    d.mark(ink, paint(vec![(5., y), (300., y)], BLUE, 15.))?;
    d.select(bg)?;
    let before = render_document(&d, &s)?;
    assert_eq!(before[(450, gy)].0, [120, 110, 40, 255]);
    let mut h = EditHistory::new(d);
    let mut live = LiveErase::new(h.document(), Brush::round(7.), EraseTarget::default())?;
    assert_eq!(live.push((5.5, y))?, vec![(0, 0)]);
    let first = live.preview().clone();
    assert_eq!(live.push((530.5, y))?, vec![(0, 0), (1, 0), (2, 0)]);
    assert_eq!(live.dirty_tiles(1.)?, vec![PixelRect::full((540, 100))]);
    assert_eq!(pixel(&first, &s, 450, gy), before[(450, gy)].0);
    let preview = render_document(live.preview(), &s)?;
    for x in 5..=530 {
        assert_eq!(preview[(x, gy)], pixels[(x, gy)], "未擦净 x={x}");
    }
    for x in 0..540 {
        assert_eq!(preview[(x, 95)], before[(x, 95)]);
    }
    for (id, x) in [(ink, gx), (shape, gx), (text, gx), (stamp, 193)] {
        assert_eq!(only(h.document(), &s, id)?[(x, gy)][3], 255);
        assert_eq!(only(live.preview(), &s, id)?[(x, gy)][3], 0);
    }
    assert!(live.commit(&mut h)?);
    assert_eq!(h.depth(), 1);
    assert_eq!(h.document().selected(), Some(bg));
    assert_eq!(h.document().layer(bg)?.pixel_bytes(), 0);
    for id in [text, shape, fx, stamp, ink] {
        assert!(matches!(
            h.document().layer(id)?.raster().marks().next_back(),
            Some(Mark::Erase(_))
        ));
    }
    assert_eq!(h.document().layer(shape)?.pixel_bytes(), 256 * 256);
    assert_eq!(h.document().layer(fx)?.pixel_bytes(), 3 * 256 * 256);
    same(&preview, &render_document(h.document(), &s)?);
    assert!(h.undo());
    assert!(!h.can_undo());
    same(&before, &render_document(h.document(), &s)?);
    assert!(h.redo());
    same(&preview, &render_document(h.document(), &s)?);
    Ok(())
}

#[test]
fn click_erase_target_gates_empty_and_stale_gestures() -> Result<()> {
    let s = flat(100, 100, BLUE);
    let mut d = EditDocument::new(&s);
    let bg = d.current()?.id();
    let current = EraseTarget::CurrentLayer;
    let brush = Brush::round(7.);
    let center = (50.5, 50.5);
    assert!(LiveErase::new(&d, brush, current).is_err());
    d.set_locked(bg, false)?;
    let mut h = EditHistory::new(d);
    let mut e = LiveErase::new(h.document(), brush, current)?;
    assert_eq!(e.push(center)?, vec![(0, 0)]);
    assert_eq!(e.dirty_tiles(1.)?.len(), 1);
    assert_eq!(pixel(e.preview(), &s, 50, 50)[3], 0);
    assert_eq!(pixel(e.preview(), &s, 53, 50)[3], 0);
    assert_eq!(pixel(e.preview(), &s, 53, 53), BLUE);
    assert!(e.commit(&mut h)?);
    assert_eq!(pixel(h.document(), &s, 50, 50)[3], 0);
    assert!(h.undo());

    let mut d = h.document().clone();
    let id = cover(&mut d, (20., 20.), (80., 80.));
    let hidden = d.duplicate(id)?;
    d.set_visible(hidden, false)?;
    let locked = d.duplicate(id)?;
    d.set_locked(locked, true)?;
    let invisible = d.duplicate(id)?;
    d.set_opacity(invisible, 0.)?;
    let hollow = d.add(
        "空心",
        LayerKind::Shape(Shape::new(
            ShapeKind::Ellipse,
            (10., 10.),
            (90., 90.),
            RED,
            2.,
        )),
    );
    let adjustment = d.add("调色", LayerKind::Adjustment(Adjustment::default()));
    let mut h = EditHistory::new(d);
    let mut e = LiveErase::new(h.document(), brush, EraseTarget::Annotations)?;
    assert!(!e.push(center)?.is_empty());
    assert!(e.push(center)?.is_empty());
    for skip in [hidden, locked, invisible, hollow, bg, adjustment] {
        assert_eq!(e.preview().layer(skip)?.pixel_bytes(), 0);
    }
    assert_eq!(e.preview().layer(id)?.pixel_bytes(), 256 * 256);
    assert!(e.commit(&mut h)?);
    let mut miss = LiveErase::new(h.document(), brush, EraseTarget::Annotations)?;
    assert!(miss.push((3., 3.))?.is_empty());
    assert!(!miss.commit(&mut h)?);
    assert_eq!(h.depth(), 1);
    let mut stale = LiveErase::new(h.document(), brush, EraseTarget::Annotations)?;
    stale.push((30., 30.))?;
    h.transaction(|d| d.set_visible(locked, false))?;
    assert!(stale.commit(&mut h).is_err());
    assert_eq!(pixel(h.document(), &s, 50, 50), BLUE);
    assert_eq!(pixel(h.document(), &s, 30, 30), RED);
    Ok(())
}

#[test]
fn soft_current_layer_matches_legacy_stroke_and_tile_replay() -> Result<()> {
    let s = flat(520, 40, BLUE);
    let mut d = EditDocument::new(&s);
    let lower = cover(&mut d, (0., 0.), (520., 40.));
    let top = cover(&mut d, (100., 5.), (420., 35.));
    let brush = Brush {
        diameter_px: 21.,
        hardness: 0.35,
        opacity: 0.5,
    };
    let mut live = LiveErase::new(&d, brush, EraseTarget::CurrentLayer)?;
    let mut old = LiveStroke::new(d.dimensions(), brush);
    for p in [(230.5, 15.5), (260.5, 15.5), (255.5, 18.5), (230.5, 15.5)] {
        live.push(p)?;
        old.push(p);
    }
    let mut got = live.finish().unwrap();
    assert_eq!(got.layer(lower)?.pixel_bytes(), 0);
    let image = only(&got, &s, top)?;
    assert_eq!(image[(238, 15)][3], 127);
    assert!((128..255).contains(&image[(238, 23)][3]));
    let keys = old.commit(&mut d, top, None)?;
    assert_eq!(keys.len(), 2);
    same(&image, &only(&d, &s, top)?);
    got.rebuild_tiles(top, &keys)?;
    same(&image, &only(&got, &s, top)?);
    assert!(got.mark(top, paint(vec![(15., 10.)], RED, 5.)).is_err());
    Ok(())
}

#[test]
fn effect_brush_recompute_opacity_erase_and_undo() -> Result<()> {
    let mut src = RgbaImage::from_pixel(72, 40, Rgba([0, 0, 0, 255]));
    src[(32, 16)] = Rgba([255; 4]);
    src[(36, 16)] = Rgba([255; 4]);
    let s = EditSource::from(src.clone());
    for (first, second) in [
        (
            Filter::Mosaic { block_px: 4 },
            Filter::Mosaic { block_px: 8 },
        ),
        (
            Filter::Gaussian { sigma_px: 1. },
            Filter::Gaussian { sigma_px: 2. },
        ),
    ] {
        let mut h = EditHistory::new(EditDocument::new(&s));
        let mut live = LiveEffectStroke::new(h.document(), first, Brush::round(7.))?;
        let fx = live.layer_id();
        assert_eq!(brush_mask(live.preview(), fx).bytes(), 0);
        assert_eq!(live.preview().layer_bounds(fx), None);
        assert_eq!(live.push((24.5, 16.5))?, vec![(0, 0)]);
        let first_frame = live.preview().clone();
        assert_eq!(live.push((48.5, 16.5))?, vec![(0, 0)]);
        assert!(
            !first_frame
                .layer(fx)?
                .same_pixels(live.preview().layer(fx)?)
        );
        assert_eq!(brush_mask(&first_frame, fx).coverage(32, 16), 0);
        let mask = brush_mask(live.preview(), fx);
        assert_eq!(mask.bounds(), Some(Rect::new(21., 13., 31., 7.)));
        assert_eq!((mask.coverage(32, 16), mask.coverage(32, 20)), (255, 0));
        let a = pixel(live.preview(), &s, 32, 16)[0];
        match first {
            Filter::Mosaic { .. } => assert_eq!(a, 255 / 16),
            Filter::Gaussian { .. } => assert!((38..=43).contains(&a)),
        }
        assert_eq!(pixel(live.preview(), &s, 32, 20), src[(32, 20)].0);
        assert!(live.commit(&mut h)?);
        assert_eq!(pixel(h.document(), &s, 32, 16)[0], a);
        h.transaction(|d| d.set_effect_filter(fx, second))?;
        let b = pixel(h.document(), &s, 32, 16)[0];
        match second {
            Filter::Mosaic { .. } => assert_eq!(b, (510 / 64) as u8),
            Filter::Gaussian { .. } => assert!((10..=13).contains(&b)),
        }
        assert!(b < a);
        h.transaction(|d| d.set_opacity(fx, 0.5))?;
        let c = pixel(h.document(), &s, 32, 16)[0];
        assert_eq!(c, mul(b, 128) + 127);
        let mut erase = LiveErase::new(h.document(), Brush::round(3.), EraseTarget::Annotations)?;
        erase.push((32.5, 16.5))?;
        assert!(erase.commit(&mut h)?);
        assert_eq!(pixel(h.document(), &s, 32, 16), src[(32, 16)].0);
        assert_ne!(pixel(h.document(), &s, 36, 16), src[(36, 16)].0);
        assert_eq!(h.document().hit_test_layer((32.5, 16.5), 0.), None);
        assert_eq!(brush_mask(h.document(), fx).coverage(32, 16), 255);
        assert!(h.undo());
        assert_eq!(pixel(h.document(), &s, 32, 16)[0], c);
        assert!(h.undo() && h.undo() && h.undo());
        same(&render_document(h.document(), &s)?, &src);
    }
    Ok(())
}

#[test]
fn dirty_tracks_changed_pixels_not_entire_brush_tiles() -> Result<()> {
    let s = flat(1600, 64, RED);
    let d = EditDocument::new(&s);
    for (filter, count) in [
        (Filter::Mosaic { block_px: 16 }, 1), // 末端恰为 768，不跨界
        (Filter::Mosaic { block_px: 10 }, 2), // [760, 770) 横跨两块
        (Filter::Gaussian { sigma_px: 1.5 }, 2),
    ] {
        let mut live = LiveEffectStroke::new(&d, filter, Brush::round(1.))?;
        let keys = live.push((767.5, 32.5))?;
        assert_eq!(keys, [(2, 0), (3, 0)][..count]);
        let tiles = live.dirty_tiles(1.)?;
        assert_eq!(tiles.len(), count);
        assert_eq!(tiles[0], (0, 0, 768, 64).into());
        if count == 2 {
            assert_eq!(tiles[1], (768, 0, 768, 64).into());
        }
        assert!(live.push((767.5, 32.5))?.is_empty());
        assert!(live.dirty_tiles(1.)?.is_empty());
        assert_eq!(live.push((740.5, 32.5))?[0], (2, 0));
    }
    // 下层擦除仍须把上方锁定滤镜的采样依赖传播到相邻视口块。
    let mut d = d;
    cover(&mut d, (750., 5.), (767., 45.));
    let fx = d.add(
        "锁定模糊",
        LayerKind::Effect(Effect {
            mask: EffectMask::Rectangle(Rect::new(768., 0., 32., 64.)),
            filter: Filter::Gaussian { sigma_px: 2. },
        }),
    );
    d.set_locked(fx, true)?;
    let mut erase = LiveErase::new(&d, Brush::round(1.), EraseTarget::default())?;
    assert_eq!(erase.push((766.5, 20.5))?, vec![(2, 0)]);
    assert_eq!(erase.dirty_tiles(1.)?.len(), 2);
    Ok(())
}

#[test]
fn z_order_shape_edges_wings_text_and_pixels() -> Result<()> {
    let s = flat(320, 240, BLUE);
    let mut d = EditDocument::new(&s);
    let bg = d.current()?.id();
    d.set_locked(bg, false)?;
    assert_eq!(d.hit_test_layer((30., 30.), 10.), None);
    let under = cover(&mut d, (0., 0.), (320., 240.));
    let p = (60.5, 50.5);
    for kind in [ShapeKind::Rectangle, ShapeKind::Ellipse] {
        let mut shape = Shape::new(kind, (20.5, 20.5), (100.5, 80.5), BLUE, 4.);
        let id = d.add("轮廓", LayerKind::Shape(shape.clone()));
        assert_eq!(d.hit_test_layer(p, 0.), Some(under));
        assert_eq!(d.hit_test_layer((60.5, 20.5), 0.), Some(id));
        assert_eq!(d.hit_test_layer((60.5, 16.5), 3.), Some(id));
        shape.fill = Some(RED);
        d.replace_object(id, LayerKind::Shape(shape))?;
        assert_eq!(d.hit_test_layer(p, 0.), Some(id));
        if kind == ShapeKind::Ellipse {
            assert_eq!(d.hit_test_layer((23., 23.), 0.), Some(under));
        }
        d.delete(id)?;
    }

    let arrow = d.add(
        "箭头",
        LayerKind::Shape(Shape::new(
            ShapeKind::Arrow,
            (20.5, 50.5),
            (100.5, 50.5),
            BLUE,
            4.,
        )),
    );
    assert_eq!(d.hit_test_layer(p, 0.), Some(arrow));
    assert_eq!(d.hit_test_layer((80.5, 61.5), 0.), Some(arrow));
    assert_eq!(d.hit_test_layer((60.5, 54.51), 2.), Some(under));
    assert_eq!(d.hit_test_layer((60.5, 54.5), 2.), Some(arrow));
    let paint_id = d.add("笔", LayerKind::Paint);
    d.mark(paint_id, paint(vec![p], BLUE, 1.))?;
    assert_eq!(d.layer_bounds(paint_id), Some(Area::new(60., 50., 1., 1.)));
    assert_eq!(d.hit_test_layer((62.5, 50.5), 2.), Some(paint_id));
    assert_eq!(d.hit_test_layer((62.5, 50.5), 0.), Some(arrow));

    let mut live = LiveEffectStroke::new(&d, Filter::Mosaic { block_px: 8 }, Brush::round(7.))?;
    live.push(p)?;
    let fx = live.layer_id();
    d = live.finish().unwrap();
    assert_eq!(d.hit_test_layer(p, 0.), Some(fx));
    // 同处包围盒的角落，半透明边缘命中效果，而覆盖率为 0 则穿透到箭头或底层。
    assert!((1..255).contains(&brush_mask(&d, fx).coverage(57, 48)));
    assert_eq!(d.hit_test_layer((57.5, 48.5), 0.), Some(fx));
    assert_eq!(brush_mask(&d, fx).coverage(57, 47), 0);
    assert_eq!(d.hit_test_layer((57.5, 47.5), 0.), Some(under));
    assert_eq!(d.hit_test_layer((56.5, 50.5), 0.), Some(arrow));
    let mut photo = RgbaImage::from_pixel(5, 5, Rgba(RED));
    photo[(2, 2)] = Rgba([0; 4]);
    let stamp = d.add(
        "透明孔",
        LayerKind::Bitmap(Bitmap::new(photo, (58, 48)).unwrap()),
    );
    assert_eq!(d.hit_test_layer(p, 0.), Some(fx));
    assert_eq!(d.hit_test_layer((59.5, 50.5), 0.), Some(stamp));
    d.mark(stamp, erase(vec![(59.5, 50.5)], 1.))?;
    assert_eq!(d.hit_test_layer((59.5, 50.5), 0.), Some(fx));
    d.set_locked(fx, true)?;
    assert_eq!(d.hit_test_layer(p, 0.), Some(paint_id));
    d.mark(paint_id, erase(vec![p], 1.))?;
    assert_eq!(d.layer_bounds(paint_id), None);
    assert_eq!(d.hit_test_layer(p, 0.), Some(arrow));

    let text = d.add(
        "旋转文字",
        LayerKind::Text(TextObject {
            position: (60.5, 40.),
            text: "Test".into(),
            size_px: 18.,
            wrap_width: Some(76.),
            rotation_deg: 45.,
            ..Default::default()
        }),
    );
    let inside = d.layer(text)?.text_layout()?.local_to_doc.map((8., 8.));
    let frame = d.layer_bounds(text).unwrap();
    let outside = (frame.x + 1., frame.bottom() - 1.);
    d.add("调色", LayerKind::Adjustment(Adjustment::default()));
    assert_eq!(d.hit_test_layer(inside, 0.), Some(text));
    assert_eq!(d.hit_test_layer(outside, 0.), Some(under));
    d.set_locked(text, true)?;
    assert_eq!(d.hit_test_layer(inside, 0.), Some(arrow));
    d.set_visible(arrow, false)?;
    assert_eq!(d.hit_test_layer(inside, 0.), Some(under));
    assert_eq!(d.hit_test_layer((-0.1, 1.), 5.), None);
    Ok(())
}

#[test]
fn handles_resize_preserve_direction_masks_and_anchors() -> Result<()> {
    let s = flat(400, 320, BLUE);
    let mut d = EditDocument::new(&s);
    let arrow = d.add(
        "反向",
        LayerKind::Shape(Shape::new(
            ShapeKind::Arrow,
            (100., 40.),
            (25., 100.),
            RED,
            2.,
        )),
    );
    assert_eq!(d.layer_bounds(arrow), Some(Area::new(25., 40., 75., 60.)));
    let r = Area::new(20., 40., 180., 120.);
    d.resize_layer(arrow, r)?;
    assert_eq!(d.layer_bounds(arrow), Some(r));
    assert!(
        matches!(d.layer(arrow)?.kind(), LayerKind::Shape(a) if a.start == (200., 40.) && a.end == (20., 160.))
    );
    d.set_locked(arrow, true)?;
    assert!(d.resize_layer(arrow, r.translate(1., 1.)).is_err());
    assert!(d.resize_layer(arrow, Area::default()).is_err());
    assert_eq!(d.layer_bounds(arrow), Some(r));

    let shape = cover(&mut d, (10., 10.), (90., 90.));
    d.mark(shape, erase(vec![(30.5, 30.5)], 1.))?;
    d.resize_layer(shape, Area::new(120., 40., 160., 160.))?;
    assert_eq!(d.hit_test_layer((161., 81.), 0.), None);
    assert_eq!(d.hit_test_layer((180., 81.), 0.), Some(shape));
    for mask in [EffectMask::Rectangle(r), EffectMask::Ellipse(r)] {
        let ellipse = matches!(mask, EffectMask::Ellipse(_));
        let id = d.add(
            "区域",
            LayerKind::Effect(Effect {
                mask,
                filter: Filter::Gaussian { sigma_px: 2. },
            }),
        );
        let next = Area::new(220., 200., 60., 90.);
        d.resize_layer(id, next)?;
        assert_eq!(d.layer_bounds(id), Some(next));
        assert_eq!(d.hit_test_layer(next.center(), 0.), Some(id));
        assert_eq!(d.hit_test_layer((221., 201.), 0.), (!ellipse).then_some(id));
        d.delete(id)?;
    }
    let id = d.add(
        "文字",
        LayerKind::Text(TextObject {
            text: "ABC".into(),
            size_px: 20.,
            position: (20., 30.),
            rotation_deg: 27.,
            ..Default::default()
        }),
    );
    let old = d.layer_bounds(id).unwrap();
    d.resize_layer(id, Area::new(80., 100., old.w * 2., old.h * 2.))?;
    let next = d.layer_bounds(id).unwrap();
    assert!((next.x - 80.).abs() < 1e-6 && (next.y - 100.).abs() < 1e-6);
    assert!(matches!(d.layer(id)?.kind(), LayerKind::Text(t) if t.size_px == 40.));
    let para = d.add(
        "段落",
        LayerKind::Text(TextObject {
            wrap_width: Some(140.),
            text: "ABCDE".into(),
            size_px: 18.,
            ..Default::default()
        }),
    );
    let old = d.layer_bounds(para).unwrap();
    d.resize_layer(para, Area::new(10., 10., 70., old.h))?;
    assert!(
        matches!(d.layer(para)?.kind(), LayerKind::Text(t) if t.size_px == 18. && t.wrap_width == Some(70.))
    );
    let stamp = d.add(
        "贴图",
        LayerKind::Bitmap(Bitmap::new(RgbaImage::from_pixel(20, 10, Rgba(RED)), (15, 35)).unwrap()),
    );
    d.mark(stamp, erase(vec![(16.5, 37.5)], 1.))?;
    d.resize_layer(stamp, Area::new(300., 210., 40., 40.))?;
    assert_eq!(d.layer_bounds(stamp), Some(Area::new(300., 210., 20., 10.)));
    assert_eq!(d.hit_test_layer((301.5, 212.5), 0.), None);
    assert_eq!(d.hit_test_layer((310.5, 212.5), 0.), Some(stamp));
    Ok(())
}

#[test]
fn batch_replays_brush_and_object_erasures_across_sizes() -> Result<()> {
    let s = EditSource::from(stripes(160, 80));
    let mut d = EditDocument::new(&s);
    let ink = d.add("绘制", LayerKind::Paint);
    d.mark(ink, paint(vec![(10., 30.5), (140., 30.5)], RED, 9.))?;
    let shape = cover(&mut d, (10., 10.), (60., 60.));
    let mut live = LiveEffectStroke::new(&d, Filter::Mosaic { block_px: 4 }, Brush::round(15.))?;
    let fx = live.layer_id();
    live.push((30.5, 30.5))?;
    live.push((130.5, 30.5))?;
    d = live.finish().unwrap();
    let mut erase = LiveErase::new(&d, Brush::round(7.), EraseTarget::Annotations)?;
    erase.push((30.5, 30.5))?;
    erase.push((90.5, 30.5))?;
    let original = erase.finish().unwrap();
    let recipe = original.to_batch_recipe();
    assert!(recipe.skipped.is_empty());
    let same_size = recipe.apply_to_target(&s, s.dimensions())?.document;
    same(
        &render_document(&same_size, &s)?,
        &render_document(&original, &s)?,
    );
    let pixels = stripes(320, 160);
    let target = EditSource::from(pixels.clone());
    let mut mapped = recipe
        .apply_to_target(&target, target.dimensions())?
        .document;
    for id in [ink, shape, fx] {
        assert!(matches!(
            mapped.layer(id)?.raster().marks().next_back(),
            Some(Mark::Erase(_))
        ));
    }
    assert!(matches!(
        mapped.layer(fx)?.kind(),
        LayerKind::Effect(Effect {
            filter: Filter::Mosaic { block_px: 8 },
            ..
        })
    ));
    assert_eq!(
        mapped.layer_bounds(fx),
        Some(Area::new(46., 46., 230., 30.))
    );
    assert_eq!(pixel(&mapped, &target, 61, 61), pixels[(61, 61)].0);
    assert_eq!(pixel(&mapped, &target, 165, 61), pixels[(165, 61)].0);
    assert_ne!(pixel(&mapped, &target, 261, 61), pixels[(261, 61)].0);
    let b = mapped.layer_bounds(fx).unwrap().translate(10., 40.);
    mapped.resize_layer(fx, b)?;
    assert_eq!(mapped.layer_bounds(fx), Some(b));
    assert_eq!(mapped.hit_test_layer((175., 101.), 0.), None);
    assert_eq!(mapped.hit_test_layer((271., 101.), 0.), Some(fx));
    Ok(())
}

#[test]
fn tiny_soft_masks_survive_shrinking_and_each_stroke_has_one_undo() -> Result<()> {
    let s = EditSource::from(stripes(80, 80));
    let mut h = EditHistory::new(EditDocument::new(&s));
    let filter = Filter::Mosaic { block_px: 8 };
    let brush = Brush {
        opacity: 0.5,
        ..Brush::round(1.)
    };
    let mut first = LiveEffectStroke::new(h.document(), filter, brush)?;
    let fx = first.layer_id();
    first.push((12.5, 12.5))?;
    assert_eq!(brush_mask(first.preview(), fx).coverage(12, 12), 128);
    assert_eq!(pixel(first.preview(), &s, 12, 12), [60, 55, 40, 255]);
    assert!(first.commit(&mut h)?);
    let small = EditSource::from(stripes(20, 20));
    let d = h
        .document()
        .apply_to_target(&small, small.dimensions())?
        .document;
    assert_eq!(d.layer_bounds(fx), Some(Area::new(3., 3., 1., 1.)));
    assert_eq!(brush_mask(&d, fx).coverage(3, 3), 128);

    let mut next = LiveEffectStroke::new(
        h.document(),
        Filter::Gaussian { sigma_px: 2. },
        Brush {
            hardness: 0.,
            opacity: 0.6,
            diameter_px: 10.,
        },
    )?;
    let second = next.layer_id();
    next.push((40.5, 40.5))?;
    let mask = brush_mask(next.preview(), second);
    assert_eq!(mask.coverage(40, 40), 153);
    assert!((1..153).contains(&mask.coverage(43, 40)));
    assert!(next.commit(&mut h)?);
    assert_eq!(h.depth(), 2);
    assert!(h.undo());
    assert!(h.document().layer(second).is_err());
    assert_eq!(pixel(h.document(), &s, 12, 12), [60, 55, 40, 255]);
    let mut empty = LiveEffectStroke::new(h.document(), filter, brush)?;
    assert!(empty.push((-10., -10.))?.is_empty());
    assert!(!empty.commit(&mut h)?);
    assert!(h.can_redo());
    assert!(h.undo());
    assert_eq!(h.document().pixel_bytes(), 0);
    Ok(())
}
