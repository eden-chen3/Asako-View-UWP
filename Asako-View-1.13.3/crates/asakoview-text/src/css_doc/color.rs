//! CSS Color 4 的绝对色。先还原线性光，再统一投影到 D65 sRGB；
//! 只在最后一次做色域裁切与 8 位量化，不把依赖上下文的表达式当作黑色。
use super::Rgba;
use cssparser::{Parser, Token};

type Triple = [f64; 3];
fn mul(m: [Triple; 3], [x, y, z]: Triple) -> Triple {
    m.map(|[a, b, c]| a * x + b * y + c * z)
}
fn linear(x: f64) -> f64 {
    if x.abs() <= 0.04045 {
        x / 12.92
    } else {
        x.signum() * ((x.abs() + 0.055) / 1.055).powf(2.4)
    }
}
fn gamma(x: f64) -> f64 {
    if x.abs() <= 0.0031308 {
        12.92 * x
    } else {
        x.signum() * (1.055 * x.abs().powf(1. / 2.4) - 0.055)
    }
}
fn rgb(xyz: Triple) -> Triple {
    mul(
        [
            [3.24096994, -1.53738318, -0.49861076],
            [-0.96924364, 1.8759675, 0.04155506],
            [0.05563008, -0.20397696, 1.05697151],
        ],
        xyz,
    )
    .map(gamma)
}
fn adapt(d50: Triple) -> Triple {
    mul(
        [
            [0.95547345, -0.02309854, 0.06325931],
            [-0.02836971, 1.00999546, 0.0210414],
            [0.01231401, -0.02050765, 1.33036593],
        ],
        d50,
    )
}
fn profile(name: &str, v: Triple) -> Option<Triple> {
    // 各 RGB 色域拥有独立的传递曲线和原色；ProPhoto 与 Lab 先做 Bradford 白点适配。
    Some(match name {
        "srgb" => v,
        "srgb-linear" => v.map(gamma),
        "xyz" | "xyz-d65" => rgb(v),
        "xyz-d50" => rgb(adapt(v)),
        "display-p3" | "display-p3-linear" => rgb(mul(
            [
                [0.48657095, 0.26566769, 0.19821729],
                [0.22897456, 0.69173852, 0.07928691],
                [0., 0.04511338, 1.04394437],
            ],
            if name.ends_with("linear") {
                v
            } else {
                v.map(linear)
            },
        )),
        "a98-rgb" => rgb(mul(
            [
                [0.576669, 0.185558, 0.188229],
                [0.297345, 0.627364, 0.075291],
                [0.027031, 0.070689, 0.991338],
            ],
            v.map(|x| x.signum() * x.abs().powf(563. / 256.)),
        )),
        "prophoto-rgb" => rgb(adapt(mul(
            [
                [0.79776664, 0.13518130, 0.03134773],
                [0.28807483, 0.71183523, 0.00008994],
                [0., 0., 0.8251046],
            ],
            v.map(|x| {
                if x.abs() < 1. / 32. {
                    x / 16.
                } else {
                    x.signum() * x.abs().powf(1.8)
                }
            }),
        ))),
        "rec2020" => rgb(mul(
            [
                [0.636958, 0.144617, 0.168881],
                [0.2627, 0.677998, 0.059302],
                [0., 0.028073, 1.060985],
            ],
            v.map(|x| {
                if x.abs() < 0.08124286 {
                    x / 4.5
                } else {
                    x.signum() * ((x.abs() + 0.09929683) / 1.09929683).powf(1. / 0.45)
                }
            }),
        )),
        _ => return None,
    })
}
fn lab([l, a, b]: Triple, ok: bool) -> Triple {
    if ok {
        let lms = mul(
            [
                [1., 0.39633778, 0.21580376],
                [1., -0.10556135, -0.06385417],
                [1., -0.08948418, -1.29148555],
            ],
            [l.clamp(0., 1.), a, b],
        )
        .map(|v| v * v * v);
        mul(
            [
                [4.07674166, -3.30771159, 0.23096993],
                [-1.268438, 2.6097574, -0.3413194],
                [-0.00419609, -0.70341861, 1.7076147],
            ],
            lms,
        )
        .map(gamma)
    } else {
        let y = (l.clamp(0., 100.) + 16.) / 116.;
        let [x, y, z] = [y + a / 500., y, y - b / 200.].map(|v| {
            if v > 6. / 29. {
                v.powi(3)
            } else {
                (116. * v - 16.) * 27. / 24389.
            }
        });
        rgb(adapt([x * 0.96429568, y, z * 0.8251046]))
    }
}
fn hsl(h: f64, s: f64, l: f64) -> Triple {
    let l = l.clamp(0., 1.);
    let a = s.clamp(0., 1.) * l.min(1. - l);
    [0., 8., 4.].map(|n| {
        let k = (n + h / 30.).rem_euclid(12.);
        l - a * (k - 3.).min(9. - k).clamp(-1., 1.)
    })
}
pub(super) fn byte(x: f64) -> u8 {
    (x.clamp(0., 1.) * 255.).round() as u8
}
/// 百分比参考值由所在通道决定；角度独立接受 turn、rad、grad。
fn number(p: &mut Parser, scale: f64, angle: bool) -> Option<f64> {
    match p.next().ok()? {
        Token::Number { value, .. } => Some(*value as f64),
        Token::Percentage { unit_value, .. } if !angle => Some(*unit_value as f64 * scale),
        Token::Dimension { value, unit, .. } if angle => Some(
            *value as f64
                * match unit.to_ascii_lowercase().as_str() {
                    "turn" => 360.,
                    "grad" => 0.9,
                    "deg" => 1.,
                    "rad" => 180. / std::f64::consts::PI,
                    _ => return None,
                },
        ),
        Token::Ident(name) if name.eq_ignore_ascii_case("none") => Some(0.),
        _ => None,
    }
}
pub(super) fn function(name: &str, p: &mut Parser) -> Option<Rgba> {
    let profile_name = if name == "color" {
        p.expect_ident().ok()?.to_ascii_lowercase()
    } else {
        String::new()
    };
    let ok = name.starts_with("ok");
    let polar = name.ends_with("lch");
    let hue = matches!(name, "hsl" | "hsla" | "hwb");
    let scale = match name {
        "rgb" | "rgba" => [255.; 3],
        "lab" => [100., 125., 125.],
        "lch" => [100., 150., 1.],
        "oklab" | "oklch" => [1., 0.4, 0.4],
        "hsl" | "hsla" | "hwb" | "color" => [1.; 3],
        _ => return None,
    };
    let x = number(p, scale[0], hue)?;
    let comma = matches!(name, "rgb" | "rgba" | "hsl" | "hsla")
        && p.try_parse(|p| p.expect_comma()).is_ok();
    let y = number(p, scale[1], false)?;
    if comma {
        p.expect_comma().ok()?;
    }
    let z = number(p, scale[2], polar)?;
    let alpha = if p.is_exhausted() {
        1.
    } else {
        if comma {
            p.expect_comma().ok()?;
        } else {
            p.expect_delim('/').ok()?;
        }
        number(p, 1., false)?
    };
    p.expect_exhausted().ok()?;
    let v = match name {
        "rgb" | "rgba" => [x, y, z].map(|n| n / 255.),
        "hsl" | "hsla" => hsl(x, y, z),
        "hwb" => {
            let (w, b) = (y.clamp(0., 1.), z.clamp(0., 1.));
            if w + b >= 1. {
                [w / (w + b); 3]
            } else {
                hsl(x, 1., 0.5).map(|c| c * (1. - w - b) + w)
            }
        }
        "color" => profile(&profile_name, [x, y, z])?,
        _ if polar => {
            let (s, c) = z.to_radians().sin_cos();
            lab([x, c * y.max(0.), s * y.max(0.)], ok)
        }
        _ => lab([x, y, z], ok),
    };
    Some([byte(v[0]), byte(v[1]), byte(v[2]), byte(alpha)])
}
