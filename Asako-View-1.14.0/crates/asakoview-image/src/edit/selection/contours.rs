//! 50% 等值线。像素中心是采样格点，画布外补零；块边缘仍查全局邻点。
//! 每个方格只由第一个内点所属的块输出一次，拼接不会重线、断线。
use super::*;

impl PixelSelection {
    pub fn contour_segments(&self, size: Dimensions) -> Result<Vec<[Point; 2]>> {
        let mut result = vec![];
        for key in self.non_empty_tiles(size) {
            self.trace(size, key, &mut result)?;
        }
        Ok(result)
    }

    pub fn tile_contour_segments(&self, size: Dimensions, key: TileKey) -> Result<Vec<[Point; 2]>> {
        let mut result = vec![];
        self.trace(size, key, &mut result)?;
        Ok(result)
    }

    fn trace(&self, size: Dimensions, key: TileKey, out: &mut Vec<[Point; 2]>) -> Result<()> {
        if key.0 >= size.0.div_ceil(BLOCK) || key.1 >= size.1.div_ceil(BLOCK) {
            return Ok(());
        }
        let tile = block_rect(key);
        let Some(area) = self
            .bounds()
            .and_then(|b| b.intersect(tile))
            .and_then(|r| PixelRect::clipped(r, size))
        else {
            return Ok(());
        };
        let sample = |x: i64, y: i64| {
            if x < 0 || y < 0 || x >= size.0 as i64 || y >= size.1 as i64 {
                0
            } else {
                self.coverage(x as u32, y as u32)
            }
        };
        // 两行滚动采样；即使整片都被选中也只占 516 个 A8。
        let mut rows = [[0u8; BLOCK as usize + 2]; 2];
        let left = area.x as i64 - 1;
        let top = area.y as i64 - 1;
        for y in top..(area.y + area.h) as i64 {
            let prev = (y - top) as usize % 2;
            let next = 1 - prev;
            for i in 0..area.w as usize + 2 {
                let x = left + i as i64;
                if y == top {
                    rows[prev][i] = sample(x, y)
                }
                rows[next][i] = sample(x, y + 1);
            }
            for i in 0..=area.w as usize {
                let x = left + i as i64;
                let v = [
                    rows[prev][i],
                    rows[prev][i + 1],
                    rows[next][i + 1],
                    rows[next][i],
                ];
                let Some(owner) = v.iter().position(|&v| v >= 128) else {
                    continue;
                };
                if v.iter().all(|&v| v >= 128) {
                    continue;
                }
                let (a, b) = (x as f64 + 0.5, y as f64 + 0.5);
                let p = [(a, b), (a + 1., b), (a + 1., b + 1.), (a, b + 1.)];
                if !tile.contains(p[owner]) {
                    continue;
                }
                let mut cross = [(0., 0.); 4];
                let mut n = 0;
                // 相邻格沿同一方向插值，共享端点逐位一致。
                for (j, k) in [(0, 1), (1, 2), (3, 2), (0, 3)] {
                    if (v[j] >= 128) == (v[k] >= 128) {
                        continue;
                    }
                    let t = (127.5 - v[j] as f64) / (v[k] as f64 - v[j] as f64);
                    cross[n] = (
                        p[j].0 + (p[k].0 - p[j].0) * t,
                        p[j].1 + (p[k].1 - p[j].1) * t,
                    );
                    n += 1;
                }
                // 鞍点保持对角内点为两个独立小岛。
                if n == 4 && v[0] >= 128 {
                    cross.rotate_right(1);
                }
                ensure!(
                    out.len() + n / 2 <= crate::MAX_BYTES as usize / size_of::<[Point; 2]>(),
                    "轮廓过大，请分块提取"
                );
                for pair in cross[..n].as_chunks::<2>().0 {
                    out.push([pair[0], pair[1]])
                }
            }
        }
        Ok(())
    }
}
