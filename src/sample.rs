//! Built-in pictures, drawn in code: the sample anyone can try without a photo
//! of their own, and the sphere on the start screen.

use image::{Rgb, RgbImage};

pub const NAME: &str = "sample.png";

type Color = [f32; 3];

fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
}

fn smooth(edge0: f32, edge1: f32, v: f32) -> f32 {
    let t = ((v - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Light on a unit sphere at `(x, y)` from its centre, lit from the upper
/// left: (diffuse, highlight, rim). `None` outside the sphere.
fn sphere(x: f32, y: f32) -> Option<(f32, f32, f32)> {
    let d2 = x * x + y * y;
    if d2 > 1.0 {
        return None;
    }
    let z = (1.0 - d2).sqrt();
    let light = [-0.52, -0.58, 0.627];
    let facing = x * light[0] + y * light[1] + z * light[2];
    // Reflection of the light towards the viewer.
    let shine = (2.0 * facing * z - light[2]).max(0.0).powf(28.0);
    Some((facing.max(0.0), shine, (1.0 - z).powi(3)))
}

/// Colour (0..=1, sRGB) of the sample picture at `u`, `v` in 0..=1. The
/// picture is 4:3.
pub fn scene(u: f32, v: f32) -> Color {
    let (x, y) = ((u - 0.5) * 4.0 / 3.0, v - 0.5);
    let horizon = 0.66;
    let mut color = if v < horizon {
        let sky = mix([0.10, 0.13, 0.36], [0.80, 0.36, 0.44], v / 0.46);
        let sky = mix(sky, [1.0, 0.76, 0.46], (v - 0.40) / 0.26);
        let far = 0.57 - 0.045 * (u * 9.0).sin() - 0.02 * (u * 23.0 + 1.0).sin();
        let near = 0.625 - 0.03 * (u * 7.0 + 2.2).sin() - 0.012 * (u * 31.0).sin();
        let sky = mix(sky, [0.47, 0.25, 0.45], smooth(far - 0.002, far + 0.002, v));
        mix(sky, [0.24, 0.13, 0.31], smooth(near - 0.002, near + 0.002, v))
    } else {
        let depth = (v - horizon) / (1.0 - horizon);
        let ground = mix([0.72, 0.42, 0.38], [0.13, 0.08, 0.18], depth.powf(0.6));
        // Ripples get wider towards the viewer.
        let ripple = ((1.0 / (depth + 0.06)) * 9.0 + (u * 14.0).sin()).sin();
        mix(ground, [1.0, 0.72, 0.5], 0.16 * ripple.max(0.0) * (1.0 - depth))
    };

    let radius = 0.31;
    // Soft shadow on the ground, falling away from the light.
    let shadow = ((x - 0.12) / 0.42).powi(2) + ((y - 0.325) / 0.06).powi(2);
    color = mix(color, [0.05, 0.03, 0.09], 0.8 * (1.0 - smooth(0.2, 1.1, shadow)));
    if let Some((diffuse, shine, rim)) = sphere(x / radius, y / radius) {
        let body = mix([0.07, 0.06, 0.17], [0.98, 0.50, 0.30], diffuse);
        let body = mix(body, [1.0, 0.88, 0.66], (diffuse - 0.62) * 1.5);
        let body = mix(body, [0.52, 0.38, 0.66], rim * 0.7);
        color = mix(body, [1.0, 1.0, 1.0], shine);
    }
    color
}

fn draw(w: u32, h: u32, color: impl Fn(f32, f32) -> Color) -> RgbImage {
    RgbImage::from_fn(w, h, |px, py| {
        // Four samples per pixel keep the outlines smooth.
        let mut sum = [0.0; 3];
        for (dx, dy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
            let c = color((px as f32 + dx) / w as f32, (py as f32 + dy) / h as f32);
            for k in 0..3 {
                sum[k] += c[k] * 0.25;
            }
        }
        Rgb(sum.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8))
    })
}

/// The sample picture.
pub fn picture() -> RgbImage {
    draw(1600, 1200, scene)
}

/// A grey sphere on a plain background of brightness `background`, square.
pub fn orb(side: u32, background: u8) -> RgbImage {
    let background = background as f32 / 255.0;
    draw(side, side, |u, v| {
        let (x, y) = ((u - 0.5) * 2.0 / 0.96, (v - 0.5) * 2.0 / 0.96);
        let value = sphere(x, y).map_or(background, |(diffuse, shine, rim)| {
            0.10 + 0.72 * diffuse + 0.35 * shine + 0.22 * rim
        });
        [value; 3]
    })
}
