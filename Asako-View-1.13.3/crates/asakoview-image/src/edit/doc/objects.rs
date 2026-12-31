//! 选择工具的坐标约定与笔迹相同：均为原图像素，不含视口缩放和构图旋转。
//! 选中框反映可编辑几何，不把描边留白、滤镜采样外沿和 256px 缓存块当作对象尺寸。
use super::{Area, EditDocument, EffectMask, Filter, Layer, LayerId, LayerKind, Shape};
use crate::edit::{
    compose,
    geometry::Point,
    raster::{alpha, mul},
    typography::TextLayout,
};
use anyhow::{Context, Result, ensure};
use std::sync::Arc;

impl Filter {
    pub(crate) fn validate(self) -> Result<()> {
        match self {
            Filter::Mosaic { block_px } => ensure!(block_px > 0, "马赛克块大小必须为正"),
            Filter::Gaussian { sigma_px } => ensure!(
                sigma_px.is_finite() && (0. ..=crate::MAX_EDGE as f32).contains(&sigma_px),
                "模糊半径无效"
            ),
        }
        Ok(())
    }
}

impl Shape {
    pub(crate) fn frame(&self) -> Area {
        let mut r = Area::between(self.start, self.end);
        // 水平线、垂直线和点也需要正面积的手柄框。仅在退化的轴上补一条线宽，
        // 不使用为绘制箭头而大幅扩张过的 Shape::bounds。
        let thickness = self.width_px.max(1.) as f64;
        if r.w == 0. {
            r.w = thickness;
            r.x -= thickness * 0.5;
        }
        if r.h == 0. {
            r.h = thickness;
            r.y -= thickness * 0.5;
        }
        r
    }

    fn reshape(&mut self, r: Area) {
        let old = self.frame();
        // 保留用户从右往左、从下往上画的箭头方向。退化轴只平移时仍落在中心线上。
        let axis = |a: f64, b: f64, len: f64, start: f64, new_len: f64| {
            if a == b && new_len == len {
                let center = start + new_len * 0.5;
                (center, center)
            } else if a > b {
                (start + new_len, start)
            } else {
                (start, start + new_len)
            }
        };
        (self.start.0, self.end.0) = axis(self.start.0, self.end.0, old.w, r.x, r.w);
        (self.start.1, self.end.1) = axis(self.start.1, self.end.1, old.h, r.y, r.h);
    }
}

impl Layer {
    fn hit(&self, p: Point, tolerance: f64) -> bool {
        if !self.visible || self.locked || alpha(self.opacity) == 0 {
            return false;
        }
        let (x, y) = (p.0 as u32, p.1 as u32);
        match &self.kind {
            LayerKind::Background | LayerKind::Adjustment(_) => false,
            LayerKind::Paint => self.raster.ink_hit(p, tolerance),
            LayerKind::Bitmap(b) => self.raster.pixel_alpha(x, y, b.pixel(x, y)) != 0,
            LayerKind::Effect(e) => mul(e.mask.coverage(x, y), self.raster.keep(x, y)) != 0,
            LayerKind::Shape(s) => {
                self.raster.keep(x, y) != 0 && compose::object_hit(self, s, p, tolerance)
            }
            LayerKind::Text(t) => {
                !t.text.is_empty()
                    && mul(t.color[3], alpha(t.opacity)) != 0
                    && self.raster.keep(x, y) != 0
                    && self.text_layout().is_ok_and(|layout| {
                        let local = layout.local_to_doc.inverse().map(p);
                        layout.local_bounds.expand(tolerance).contains(local)
                    })
            }
        }
    }
}

fn text_frame(layout: &TextLayout) -> Area {
    layout.local_to_doc.bounds(layout.local_bounds)
}

impl EditDocument {
    /// 逆 Z 序命中可交互对象。容差是原图像素；图像、效果和擦除洞严格看该像素，
    /// 不用宽松的方框截走下层对象的点击。文字按旋转前的排版框命中，空格也可定位。
    pub fn hit_test_layer(&self, point: Point, tolerance_px: f64) -> Option<LayerId> {
        if !Area::canvas(self.size).contains(point) || !tolerance_px.is_finite() {
            return None;
        }
        self.layers
            .iter()
            .rev()
            .find(|l| l.hit(point, tolerance_px.max(0.)))
            .map(Layer::id)
    }

    /// 用于 Rect::handles 的逻辑框。文字剔除光栅化留白；部分擦除不改变对象的几何，
    /// 避免继续拖动时手柄跳动。空笔迹、无效 ID、背景和调色没有可调的框。
    pub fn layer_bounds(&self, id: LayerId) -> Option<Area> {
        let l = self.layer(id).ok()?;
        match &l.kind {
            LayerKind::Shape(s) => Some(s.frame()),
            LayerKind::Text(_) => Some(text_frame(l.text_layout().ok()?)),
            LayerKind::Effect(e) => e.mask.bounds(),
            LayerKind::Bitmap(b) => Some(b.bounds()),
            LayerKind::Paint => l.raster.ink_bounds(),
            LayerKind::Background | LayerKind::Adjustment(_) => None,
        }
        .filter(|r| r.valid())
    }

    /// 同时支持平移和手柄改框。贴图和普通画笔只定位，不重采样原像素/笔迹；
    /// 改框后可再读 layer_bounds 取得文本重排或像素取整后的实际尺寸。
    pub fn resize_layer(&mut self, id: LayerId, new_rect: Area) -> Result<()> {
        let r = new_rect;
        ensure!(r.valid(), "对象框尺寸无效");
        let l = self.layer(id)?;
        ensure!(!l.locked, "图层已锁定");
        let old = self.layer_bounds(id).context("此图层没有可调整的对象框")?;
        if r == old {
            return Ok(());
        }
        let kind = match l.kind.clone() {
            LayerKind::Shape(mut s) => {
                s.reshape(r);
                LayerKind::Shape(s)
            }
            LayerKind::Effect(mut e) => {
                match &mut e.mask {
                    EffectMask::Rectangle(b) | EffectMask::Ellipse(b) => *b = r,
                    EffectMask::Brush(m) => {
                        let (sx, sy) = (r.w / old.w, r.h / old.h);
                        let delta = (r.x - old.x * sx, r.y - old.y * sy);
                        let next = m.remap(sx, sy, delta, self.size);
                        ensure!(next.bounds().is_some(), "调整后画笔蒙版为空");
                        *m = Arc::new(next);
                    }
                }
                LayerKind::Effect(e)
            }
            LayerKind::Text(mut t) => {
                // 仅拉段落侧边只改换行宽度。普通文字按高度等比缩放，单独拉宽则按宽度。
                // 旋转文字的 position 并非外接框左上角，需以重排后的真实外框反算锚点。
                let mut frame = old;
                if (r.w, r.h) != (old.w, old.h) {
                    let (sx, sy) = (r.w / old.w, r.h / old.h);
                    if let Some(w) = &mut t.wrap_width {
                        *w *= sx;
                        t.size_px *= sy as f32;
                    } else {
                        t.size_px *= if r.h == old.h { sx } else { sy } as f32;
                    }
                    frame = text_frame(&TextLayout::new(&t)?);
                }
                t.position = (
                    t.position.0 + (r.x - frame.x),
                    t.position.1 + (r.y - frame.y),
                );
                LayerKind::Text(t)
            }
            LayerKind::Bitmap(_) => {
                let coord = |x: f64| -> Result<i32> {
                    ensure!(
                        (i32::MIN as f64..=i32::MAX as f64).contains(&x.round()),
                        "贴图位置超界"
                    );
                    Ok(x.round() as i32)
                };
                return self.move_bitmap(id, (coord(r.x)?, coord(r.y)?));
            }
            LayerKind::Paint => return self.move_paint(id, (r.x - old.x, r.y - old.y)),
            _ => anyhow::bail!("此图层无法改框"),
        };
        self.replace_object(id, kind)
    }

    /// 只替换滤镜参数。笔刷 A8、擦除轨迹、图层不透明度及图层 ID 都保持不变。
    pub fn set_effect_filter(&mut self, id: LayerId, filter: Filter) -> Result<()> {
        filter.validate()?;
        let LayerKind::Effect(mut effect) = self.layer(id)?.kind.clone() else {
            anyhow::bail!("请选择效果层")
        };
        effect.filter = filter;
        self.replace_object(id, LayerKind::Effect(effect))
    }
}
