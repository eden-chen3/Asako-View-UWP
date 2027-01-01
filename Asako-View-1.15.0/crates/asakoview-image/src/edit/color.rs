//! 编辑器读取的是未预乘 RGBA8。这里按 sRGB 解释颜色，CMYK 仅作数值参考，
//! 不套显示器 ICC，也不把透明度乘进颜色。
use std::sync::LazyLock;

fn sector([r, g, b]: [f32; 3], max: f32, c: f32) -> f32 {
    if max == r {
        (g - b) / c
    } else if max == g {
        2. + (b - r) / c
    } else {
        4. + (r - g) / c
    }
}

/// 直接保留明暗端点，在六个扇区间移动中间通道，避免两次量化。
pub(super) fn rotate(rgb: [f32; 3], delta: f32) -> [f32; 3] {
    let [r, g, b] = rgb;
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    let c = hi - lo;
    if c <= 1e-5 {
        return rgb;
    }
    let q = (sector(rgb, hi, c) + delta).rem_euclid(6.);
    let mid = lo + c * (1. - (q % 2. - 1.).abs());
    match q as u8 % 6 {
        0 => [hi, mid, lo],
        1 => [mid, hi, lo],
        2 => [lo, hi, mid],
        3 => [lo, mid, hi],
        4 => [mid, lo, hi],
        _ => [hi, lo, mid],
    }
}

/// 适合直接展示或复制的整数值；饱和度、明度、亮度和油墨量均为百分数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColorInfo {
    pub name: &'static str,
    pub hex: String,
    pub hex_alpha: String,
    pub rgb: [u8; 3],
    pub alpha: u8,
    pub alpha_percent: u8,
    pub hsl: (Option<u16>, u8, u8),
    pub hsv: (Option<u16>, u8, u8),
    pub cmyk: [u8; 4],
}
impl ColorInfo {
    /// 灰阶没有色相，用破折号而非 0°（红色）显示。
    pub fn formatted(&self) -> [String; 5] {
        let [r, g, b] = self.rgb;
        let [c, m, y, k] = self.cmyk;
        let hs = |(h, s, t): (Option<u16>, u8, u8)| {
            let h = h.map_or_else(|| "—".into(), |v| format!("{v}°"));
            format!("{h}, {s}%, {t}%")
        };
        [
            format!("{r}, {g}, {b}"),
            format!("{} ({}%)", self.alpha, self.alpha_percent),
            hs(self.hsl),
            hs(self.hsv),
            format!("{c}%, {m}%, {y}%, {k}%"),
        ]
    }
}
pub fn color_info(rgba: [u8; 4]) -> ColorInfo {
    let [r, g, b, alpha] = rgba;
    let rgb = [r, g, b];
    let v = rgb.map(f32::from);
    let max = r.max(g).max(b) as f32;
    let min = r.min(g).min(b) as f32;
    let c = max - min;
    let h = (c > 0.).then(|| ((sector(v, max, c).rem_euclid(6.) * 60.).round() as u16) % 360);
    let pct = |x: f32| (x.clamp(0., 1.) * 100.).round() as u8;
    let sum = max + min;
    let sl = if c == 0. {
        0
    } else {
        pct(c / sum.min(510. - sum))
    };
    let ink = |value: f32| {
        if max == 0. {
            0
        } else {
            pct((max - value) / max)
        }
    };
    let hex = format!("#{r:02X}{g:02X}{b:02X}");
    ColorInfo {
        name: approximate_name(rgba),
        hex_alpha: format!("{hex}{alpha:02X}"),
        hex,
        rgb,
        alpha,
        alpha_percent: pct(alpha as f32 / 255.),
        hsl: (h, sl, pct(sum / 510.)),
        hsv: (h, ink(min), pct(max / 255.)),
        cmyk: [ink(v[0]), ink(v[1]), ink(v[2]), pct((255. - max) / 255.)],
    }
}

// 线性 sRGB → LMS → OKLab；锚点只转换一次，最近邻比较平方距离。
pub fn oklab(rgb: [u8; 3]) -> [f64; 3] {
    let [r, g, b] = rgb.map(|i| {
        let x = i as f64 / 255.;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    });
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [
        0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
    ]
}

/// 中文 key 与 sRGB 锚点，供界面生成翻译表；无彩色另按 OKLab 明度分级。
pub const ANCHORS: &[(&str, u32)] = &[
    ("正红", 0xff0000),
    ("绯红", 0xdc143c),
    ("朱红", 0xff3b1f),
    ("砖红", 0xb34232),
    ("酒红", 0x800020),
    ("枣红", 0x681c24),
    ("暗红", 0x990000),
    ("樱桃红", 0xc81139),
    ("玫红", 0xf72585),
    ("珊瑚红", 0xff6f61),
    ("西瓜红", 0xff4757),
    ("胭脂红", 0xb52952),
    ("粉红", 0xffa6c9),
    ("浅粉", 0xffd6e2),
    ("桃粉", 0xff85a2),
    ("藕粉", 0xe4c5c8),
    ("橙红", 0xff4500),
    ("橘橙", 0xff8c00),
    ("橙黄", 0xffa500),
    ("杏色", 0xffd1a4),
    ("琥珀黄", 0xffbf00),
    ("金黄", 0xffd700),
    ("明黄", 0xffff00),
    ("柠檬黄", 0xfff44f),
    ("米黄", 0xffefc1),
    ("奶油黄", 0xfffacd),
    ("鹅黄", 0xffe566),
    ("土黄", 0xc99436),
    ("黄绿", 0xaddc23),
    ("草绿", 0x65ab32),
    ("嫩绿", 0x9cf27a),
    ("翠绿", 0x00c878),
    ("鲜绿", 0x00ff00),
    ("深绿", 0x006400),
    ("森林绿", 0x228b22),
    ("薄荷绿", 0x98ffcb),
    ("墨绿", 0x004b38),
    ("橄榄绿", 0x808000),
    ("苔绿", 0x758e4f),
    ("松绿", 0x28755c),
    ("青绿", 0x00bc8c),
    ("青色", 0x00ffff),
    ("碧绿", 0x32dfa8),
    ("青蓝", 0x00bcd4),
    ("水绿", 0x80e0cd),
    ("孔雀绿", 0x008080),
    ("湖蓝", 0x19a7ce),
    ("天蓝", 0x87ceeb),
    ("蔚蓝", 0x0080ff),
    ("宝蓝", 0x4169e1),
    ("钴蓝", 0x0047ab),
    ("靛蓝", 0x283593),
    ("藏青", 0x152448),
    ("雾霾蓝", 0x8097ad),
    ("正蓝", 0x0000ff),
    ("海军蓝", 0x000080),
    ("冰蓝", 0xcdf4ff),
    ("深海蓝", 0x004565),
    ("钢蓝", 0x4682b4),
    ("浅蓝", 0xadd8e6),
    ("蓝紫", 0x6246f5),
    ("淡紫", 0xd6b4fc),
    ("薰衣草紫", 0xb497da),
    ("紫罗兰", 0x8a2be2),
    ("深紫", 0x480066),
    ("紫色", 0x800080),
    ("丁香紫", 0xc8a2c8),
    ("葡萄紫", 0x692887),
    ("品红", 0xff00ff),
    ("兰花紫", 0xda70d6),
    ("梅紫", 0x993366),
    ("紫红", 0xc71585),
    ("卡其", 0xc3b091),
    ("驼色", 0xc19a6b),
    ("浅棕", 0xb77a50),
    ("棕色", 0x8b4513),
    ("咖啡", 0x5a3825),
    ("栗棕", 0x803525),
    ("巧克力", 0x412519),
    ("焦糖", 0xc56a24),
    ("赭石", 0xa0522d),
    ("沙色", 0xe1c699),
    ("米色", 0xf5f5dc),
    ("象牙白", 0xfff8e7),
    ("浅珊瑚", 0xf08080),
    ("鲑鱼粉", 0xfa9980),
    ("烟粉", 0xc48d96),
    ("孔雀蓝", 0x006b82),
    ("藏蓝", 0x1e3766),
    ("灰绿", 0x91a999),
    ("鼠尾草绿", 0xb2be8f),
    ("雾紫", 0xa697b0),
];

pub fn approximate_name([r, g, b, a]: [u8; 4]) -> &'static str {
    if a == 0 {
        return "透明";
    }
    let [l, u, v] = oklab([r, g, b]);
    if u * u + v * v < 0.018 * 0.018 {
        return if l < 0.1 {
            "纯黑"
        } else if l < 0.28 {
            "炭黑"
        } else if l < 0.47 {
            "深灰"
        } else if l < 0.7 {
            "中灰"
        } else if l < 0.86 {
            "浅灰"
        } else if l < 0.98 {
            "银白"
        } else {
            "纯白"
        };
    }
    static LAB: LazyLock<Vec<[f64; 3]>> = LazyLock::new(|| {
        ANCHORS
            .iter()
            .map(|&(_, rgb)| {
                let [_, r, g, b] = rgb.to_be_bytes();
                oklab([r, g, b])
            })
            .collect()
    });
    let mut nearest = (f64::INFINITY, "");
    for (&[x, y, z], &(name, _)) in LAB.iter().zip(ANCHORS) {
        let d = (l - x).powi(2) + (u - y).powi(2) + (v - z).powi(2);
        if d < nearest.0 {
            nearest = (d, name);
        }
    }
    nearest.1
}
