use super::*;
use std::collections::BTreeMap;

fn square_mask(x: u32, y: u32, w: u32, h: u32, size: Dimensions) -> Result<Arc<SparseMask>> {
    let (x, y, w, h) = (x as f64, y as f64, w as f64, h as f64);
    PixelSelection::polygon(size, &[(x, y), (x + w, y), (x + w, y + h), (x, y + h)])?.to_mask(size)
}

#[test]
fn polygon_global_parity_subpixels_and_offsets() -> Result<()> {
    let size = (780, 540);
    assert!(PixelSelection::polygon(size, &[(0., 0.), (1., 2.), (2., 4.)]).is_err());
    assert!(PixelSelection::polygon(size, &[(0., 0.), (1., 2.), (f64::NAN, 4.)]).is_err());
    let l = PixelSelection::polygon(
        size,
        &[
            (10.25, 20.),
            (700., 20.),
            (700., 110.),
            (261., 110.),
            (261., 480.),
            (10.25, 480.),
        ],
    )?;
    assert_eq!(l.coverage(10, 20), 191);
    assert_eq!(l.coverage(259, 400), 255);
    assert_eq!(l.coverage(265, 400), 0);
    for x in 11..700 {
        assert_eq!(l.coverage(x, 44), 255);
    }
    let bow = PixelSelection::polygon(size, &[(0., 0.), (512., 512.), (0., 512.), (512., 0.)])?;
    assert_eq!(bow.coverage(200, 200), 128);
    assert!(bow.contains(255.5, 220.5) && bow.contains(256.5, 294.5));
    assert!(!bow.contains(250.5, 256.5));
    let shifted = bow.translated(-250, -40)?;
    assert_eq!(shifted.coverage(5, 30), 255);
    assert_eq!(bow.bounds(), shifted.translated(250, 40)?.bounds());
    assert!(shifted.translated(i32::MIN, 0).is_err());
    assert_eq!(
        shifted.translated(250, 40)?.non_empty_tiles(size).count(),
        4
    );
    Ok(())
}

#[test]
fn mask_subtract_reclaims_blocks_and_contours_close_around_holes() -> Result<()> {
    let size = (810, 310);
    let original = square_mask(250, 250, 20, 20, size)?;
    let mut m = (*original).clone();
    let hole = square_mask(254, 254, 5, 5, size)?;
    let island = square_mask(785, 10, 4, 5, size)?;
    assert_eq!(m.merge(&hole, MaskOp::Subtract)?.len(), 4);
    assert_eq!(m.coverage(256, 256), 0);
    assert_eq!(original.coverage(256, 256), 255);
    assert_eq!(m.merge(&island, MaskOp::Add)?, vec![(3, 0)]);
    assert_eq!(m.bytes(), 5 * 65536);
    let region = PixelSelection::from(Arc::new(m.clone()));
    let seg = region.contour_segments(size)?;
    let mut degrees = BTreeMap::new();
    for &[(x, y), (u, v)] in &seg {
        *degrees.entry((x.to_bits(), y.to_bits())).or_insert(0) += 1;
        *degrees.entry((u.to_bits(), v.to_bits())).or_insert(0) += 1;
    }
    assert_eq!(seg.len(), 80 + 20 + 18);
    assert!(degrees.values().all(|&n| n == 2));
    let mut tiled = vec![];
    for k in region.non_empty_tiles(size) {
        tiled.extend(region.tile_contour_segments(size, k)?)
    }
    assert_eq!(seg, tiled);
    m.merge(&island, MaskOp::Subtract)?;
    assert_eq!(m.bounds(), original.bounds());
    assert_eq!(m.bytes(), 4 * 65536);
    m.merge(&original, MaskOp::Subtract)?;
    assert!(m.is_empty() && m.bounds().is_none() && m.bytes() == 0);
    assert!(m.merge_tile((0, 0), &[0; 15], MaskOp::Replace).is_err());
    let mut buf = vec![0; 65536];
    buf[3] = 199;
    assert!(m.merge_tile((u32::MAX, 1), &buf, MaskOp::Replace).is_err());
    m.merge_tile((2, 0), &buf, MaskOp::Replace)?;
    buf[3] = 73;
    assert!(!m.merge_tile((2, 0), &buf, MaskOp::Add)?);
    m.merge_tile((2, 0), &buf, MaskOp::Subtract)?;
    assert_eq!(m.coverage(515, 0), mul(199, 182));
    Ok(())
}

#[test]
fn live_selection_freezes_original_and_respects_max() -> Result<()> {
    let size = (550, 72);
    let before = square_mask(241, 10, 40, 20, size)?;
    let brush = Brush {
        opacity: 0.5,
        ..Brush::round(5.)
    };
    let mut e = SelectionBrush::new(size, before.clone(), brush, MaskOp::Subtract)?;
    for p in [(245.5, 20.5), (268.5, 20.5), (245.5, 20.5), (268.5, 20.5)] {
        e.push(p)?;
        assert_eq!(e.preview().coverage(245, 20), 127);
    }
    assert!(e.push((268.5, 20.5))?.is_empty());
    let mut add = SelectionBrush::new(size, e.finish(), brush, MaskOp::Add)?;
    add.push((245.5, 20.5))?;
    assert_eq!(add.preview().coverage(245, 20), 128);
    let mut clear = SelectionBrush::new(size, add.finish(), Brush::round(90.), MaskOp::Subtract)?;
    assert_eq!(clear.push((257., 20.))?, vec![(0, 0), (1, 0)]);
    assert!(clear.preview().is_empty());
    let mut new = SelectionBrush::new(size, before.clone(), brush, MaskOp::Replace)?;
    assert_eq!(new.push((527., 4.))?, vec![(0, 0), (1, 0), (2, 0)]);
    assert_eq!(new.preview().coverage(241, 10), 0);
    assert_eq!(before.coverage(241, 10), 255);
    Ok(())
}

#[test]
fn pixel_region_copy_float_fill_delete_crop_and_batch() -> Result<()> {
    let s = flat(530, 60, BLUE);
    let mut d = EditDocument::new(&s);
    let id = d.add("笔", LayerKind::Paint);
    let mut mask = (*square_mask(1, 0, 2, 2, d.size)?).clone();
    mask.merge(&*square_mask(500, 8, 3, 5, d.size)?, MaskOp::Add)?;
    let area = PixelSelection::from(Arc::new(mask)).translated(2, 2)?;
    area.fill(&mut d, RED, 1.)?;
    assert_eq!(d.layer(id)?.raster().tile_count(), 2);
    let current = area.copy(&d, &s, Sample::Current)?;
    let merged = area.copy(&d, &s, Sample::Merged)?;
    same(current.pixels(), merged.pixels());
    assert_eq!(current.offset, (3, 2));
    assert_eq!(current.pixels()[(10, 0)][3], 0);
    assert_eq!(current.pixels()[(0, 0)].0, RED);
    let mut f = area.float(&d, &s)?;
    let n = d.layer(id)?.raster().marks().len();
    f.commit(&mut d)?;
    assert_eq!(d.layer(id)?.raster().marks().len(), n);
    f.delta = (5, 5);
    let draft = f.preview(&d)?;
    assert_eq!(pixel(&draft, &s, 3, 2), BLUE);
    assert_eq!(pixel(&draft, &s, 8, 7), RED);
    f.commit(&mut d)?;
    let keys = d.layer(id)?.raster().tile_keys().collect::<Vec<_>>();
    d.rebuild_tiles(id, &keys)?;
    same(&render_document(&draft, &s)?, &render_document(&d, &s)?);
    let other = flat(265, 30, BLUE);
    let result = d.apply_to_target(&other, other.dimensions())?;
    assert_eq!(result.skipped[0].reason, SkipReason::LocalMove);
    // 缩至一半时，奇数起点的两列各覆盖 50%，不能借用打码的 max。
    let p = render_region(
        &result.document,
        &other,
        (1, 1, 2, 1).into(),
        LayerSet::Raw(id),
        || true,
    )?;
    assert_eq!((p[(0, 0)][3], p[(1, 0)][3]), (128, 128));
    let moved = f.pixel_area()?;
    moved.crop(&mut d)?;
    assert_eq!(d.composition.crop, moved.bounds());
    moved.delete(&mut d)?;
    assert_eq!(d.layer_bounds(id), None);
    let copy = moved.copy_to_layer(&mut d, &s, Sample::Merged, "合并")?;
    assert_ne!(copy, id);
    Ok(())
}

#[test]
fn local_cut_is_atomic_seamless_and_never_transfers_a_hole() -> Result<()> {
    let s = flat(60, 30, [83, 67, 124, 133]);
    let mut d = EditDocument::new(&s);
    let bg = d.current()?.id();
    let above = d.add(
        "调色",
        LayerKind::Adjustment(Adjustment {
            hue_deg: 120,
            ..Default::default()
        }),
    );
    d.select(bg)?;
    let region = PixelSelection::polygon(d.size, &[(2.5, 2.), (13., 2.), (13., 14.), (2.5, 14.)])?;
    assert!(region.cut_to_layer(&mut d, &s, "剪切").is_err());
    assert_eq!(d.layers().len(), 2);
    d.set_locked(bg, false)?;
    d.set_opacity(bg, 0.58)?;
    let before = render_document(&d, &s)?;
    let mut history = EditHistory::new(d);
    let id = history.transaction(|d| region.cut_to_layer(d, &s, "剪切"))?;
    let cut = history.document().clone();
    assert_eq!(
        cut.layers().iter().map(Layer::id).collect::<Vec<_>>(),
        [bg, id, above]
    );
    assert_eq!(cut.selected(), Some(id));
    assert_eq!(cut.current()?.opacity(), 0.58);
    assert_eq!(history.depth(), 1);
    same(&before, &render_document(&cut, &s)?);
    assert!(history.undo());
    assert_eq!(history.document().selected(), Some(bg));
    assert_eq!(history.document().layers().len(), 2);
    assert!(history.redo());
    let only = |doc: &EditDocument, id| {
        render_region(doc, &s, (2, 3, 2, 1).into(), LayerSet::Raw(id), || true)
    };
    assert_eq!(only(&cut, bg)?[(0, 0)][3], mul(133, 127));
    assert_eq!(only(&cut, bg)?[(1, 0)][3], 0);
    assert_eq!(only(&cut, id)?[(0, 0)][3], mul(133, 128));
    let mut moved = cut.clone();
    moved.move_bitmap(id, (24, 10))?;
    assert_eq!(pixel(&moved, &s, 3, 3)[3], 0);
    for dims in [(60, 30), (133, 73)] {
        let target = flat(dims.0, dims.1, BLUE);
        let out = cut.apply_to_target(&target, dims)?;
        assert_eq!(out.skipped.len(), 2);
        assert_eq!(out.skipped[0].reason, SkipReason::LocalCut);
        assert_eq!(out.skipped[1].reason, SkipReason::LocalBitmap);
        assert_eq!(out.document.layers().len(), 2);
        assert_eq!(out.document.layer(bg)?.raster().marks().len(), 0);
        let raw = render_region(
            &out.document,
            &target,
            PixelRect::full(dims),
            LayerSet::Raw(bg),
            || true,
        )?;
        assert!(raw.pixels().all(|p| p.0 == BLUE));
        let mut back = out.document.apply_to_target(&s, s.dimensions())?.document;
        back.restore_local_edits(&cut)?;
        same(&before, &render_document(&back, &s)?);
        assert_eq!(only(&back, bg)?[(1, 0)][3], 0);
        assert!(back.add("新增", LayerKind::Paint).0 > id.0);
    }
    moved.delete(id)?;
    assert_eq!(pixel(&moved, &s, 3, 3)[3], 0);
    let out = moved.apply_to_target(&s, s.dimensions())?;
    assert_eq!(out.skipped.len(), 1);
    same(&before, &render_document(&out.document, &s)?);
    Ok(())
}

#[test]
fn selection_copy_budget_rejects_sparse_giant_before_allocating() -> Result<()> {
    let s = flat(1, 1, BLUE);
    let mut d = EditDocument::new(&s);
    // 模拟金字塔的大画布；预算检查必须先于源读取和连续 Bitmap 分配。
    d.size = (90000, 90000);
    let mut mask = (*square_mask(0, 0, 1, 1, d.size)?).clone();
    mask.merge(&*square_mask(89999, 89999, 1, 1, d.size)?, MaskOp::Add)?;
    let r = PixelSelection::from(Arc::new(mask));
    assert!(
        r.copy(&d, &s, Sample::Merged)
            .unwrap_err()
            .to_string()
            .contains("上限")
    );
    Ok(())
}

#[test]
fn clipped_corner_is_not_an_island_and_selection_budget_is_checked() -> Result<()> {
    let mut buf = vec![0; 65536];
    buf[1] = 255;
    buf[20 * 256 + 80] = 255;
    let mut m = SparseMask::default();
    m.merge_tile((0, 0), &buf, MaskOp::Replace)?;
    let r = PixelSelection::from(Arc::new(m)).translated(-30, 0)?;
    let s = flat(100, 60, RED);
    let mut d = EditDocument::new(&s);
    r.crop(&mut d)?;
    assert_eq!(d.composition.crop, Some(Rect::new(50., 20., 1., 1.)));
    let mut brush = SelectionBrush::new(
        (90000, 90000),
        Arc::default(),
        Brush::round(65000.),
        MaskOp::Replace,
    )?;
    assert!(brush.push((45000., 45000.)).is_err());
    assert!(brush.preview().is_empty());
    Ok(())
}

#[test]
fn cut_on_paint_and_bitmap_survives_rebuild_but_never_crosses_sources() -> Result<()> {
    let s = flat(63, 30, BLUE);
    let area = Selection::ellipse(Rect::new(4., 3., 18., 21.));
    let mut d = EditDocument::new(&s);
    let paint = d.add("画笔层", LayerKind::Paint);
    Selection::rectangle(Rect::canvas(d.size)).fill(&mut d, [12, 54, 23, 145], 1.)?;
    let before = render_document(&d, &s)?;
    let paste = area.cut_to_layer(&mut d, &s, "局部")?;
    d.rebuild_tiles(paint, &[(0, 0)])?;
    same(&before, &render_document(&d, &s)?);
    let duplicate = d.duplicate(paste)?;
    d.reorder(duplicate, 1)?;
    let batch = d.apply_to_target(&s, d.size)?;
    assert_eq!(batch.document.layers().len(), 2);
    same(&before, &render_document(&batch.document, &s)?);
    d.select(paste)?;
    let second =
        Selection::rectangle(Rect::new(8., 6., 5., 5.)).cut_to_layer(&mut d, &s, "贴图剪切")?;
    assert_eq!(d.selected(), Some(second));
    let result = d.apply_to_target(&s, d.size)?;
    same(&before, &render_document(&result.document, &s)?);
    let mut restored = result.document;
    restored.restore_local_edits(&d)?;
    same(&render_document(&d, &s)?, &render_document(&restored, &s)?);
    Ok(())
}
